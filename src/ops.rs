//! Jobs of the Cut and Tracks workspaces: a list of FFmpeg runs that work in
//! a private folder next to the output, and only at the very end move the
//! finished files to their names. A stopped or failed job leaves nothing
//! behind, and a file that already existed is replaced only when the person
//! said so, and only once the new one is complete.

use crate::engine::{ffmpeg_path, hidden_command};
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// One FFmpeg run.
#[derive(Clone, Debug, Default)]
pub struct Step {
    pub label: String,
    /// Arguments after `ffmpeg`. `{work}` in any argument is replaced with the job's work folder.
    pub args: Vec<String>,
    /// Arguments to try instead when the first ones fail (graphics card → processor).
    pub fallback: Option<Vec<String>>,
    /// Length of media this step writes, for the progress bar.
    pub duration: f64,
    /// Text files to write into the work folder first (lists, chapters).
    pub files: Vec<(String, String)>,
    /// The step counts as done when this file (in the work folder) exists,
    /// whatever FFmpeg's exit code (attachment saving ends with an error).
    pub ok_if_made: Option<String>,
}

/// What to do with the files a job made.
#[derive(Clone, Debug, PartialEq)]
pub enum Finish {
    /// work-folder file name → final path.
    Files(Vec<(String, PathBuf)>),
    /// Numbered parts: every work file `part###.<ext>` becomes `<dir>/<stem> - part ###.<ext>`.
    Parts { dir: PathBuf, stem: String, ext: String },
}

#[derive(Clone, Debug)]
pub struct Op {
    pub title: String,
    pub steps: Vec<Step>,
    pub finish: Finish,
    /// Folder the work folder is made in (the output folder: same drive, so
    /// the finished files are moved, not copied).
    pub out_dir: PathBuf,
    /// Files that already exist may be replaced.
    pub replace: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum OpStatus {
    Waiting,
    Running,
    Done,
    Failed,
    Cancelled,
}

#[derive(Clone, Debug)]
pub struct OpState {
    pub status: OpStatus,
    pub progress: f32,
    pub step: usize,
    pub steps: usize,
    pub step_label: String,
    pub log: Vec<String>,
    pub error: String,
    /// Final files that were written.
    pub outputs: Vec<PathBuf>,
    pub engine_fallback: bool,
}

impl Default for OpState {
    fn default() -> Self {
        OpState { status: OpStatus::Waiting, progress: 0.0, step: 0, steps: 0, step_label: String::new(), log: vec![], error: String::new(), outputs: vec![], engine_fallback: false }
    }
}

pub struct OpEntry {
    pub id: u64,
    pub op: Op,
    pub state: Arc<Mutex<OpState>>,
    cancel: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl OpEntry {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        if let Some(c) = self.child.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
        let mut st = self.state.lock().unwrap();
        if st.status == OpStatus::Waiting {
            st.status = OpStatus::Cancelled;
        }
    }
    pub fn snapshot(&self) -> OpState {
        self.state.lock().unwrap().clone()
    }
}

/// Jobs run one after another, in the order they were added.
#[derive(Default)]
pub struct OpQueue {
    pub entries: Vec<OpEntry>,
    next: u64,
    running: Option<u64>,
    waiting: VecDeque<u64>,
}

impl OpQueue {
    pub fn push(&mut self, op: Op) -> u64 {
        self.next += 1;
        let state = OpState { steps: op.steps.len(), ..Default::default() };
        self.entries.push(OpEntry { id: self.next, op, state: Arc::new(Mutex::new(state)), cancel: Arc::new(AtomicBool::new(false)), child: Arc::new(Mutex::new(None)) });
        self.waiting.push_back(self.next);
        self.next
    }

    pub fn busy(&self) -> bool {
        self.running.is_some() || !self.waiting.is_empty()
    }

    /// Every final path a waiting or running job will write (so two jobs never share one).
    pub fn planned_outputs(&self) -> Vec<PathBuf> {
        self.entries
            .iter()
            .filter(|e| matches!(e.snapshot().status, OpStatus::Waiting | OpStatus::Running))
            .flat_map(|e| match &e.op.finish {
                Finish::Files(f) => f.iter().map(|(_, p)| p.clone()).collect::<Vec<_>>(),
                Finish::Parts { dir, stem, ext } => (1..=100).map(|n| part_name(dir, stem, ext, n)).collect(),
            })
            .collect()
    }

    /// Starts the next job when none is running. `wake` is called on progress.
    pub fn pump(&mut self, wake: impl Fn() + Send + Clone + 'static) {
        if let Some(id) = self.running {
            let done = self.entries.iter().find(|e| e.id == id).map(|e| !matches!(e.snapshot().status, OpStatus::Running | OpStatus::Waiting)).unwrap_or(true);
            if !done {
                return;
            }
            self.running = None;
        }
        while let Some(id) = self.waiting.pop_front() {
            let Some(e) = self.entries.iter().find(|e| e.id == id) else { continue };
            if e.snapshot().status != OpStatus::Waiting {
                continue;
            }
            e.state.lock().unwrap().status = OpStatus::Running;
            let (op, state, cancel, child) = (e.op.clone(), e.state.clone(), e.cancel.clone(), e.child.clone());
            let wake = wake.clone();
            std::thread::spawn(move || {
                run(&op, &state, &cancel, &child, &wake);
                wake();
            });
            self.running = Some(id);
            break;
        }
    }

    pub fn clear_finished(&mut self) {
        self.entries.retain(|e| matches!(e.snapshot().status, OpStatus::Waiting | OpStatus::Running));
    }

    pub fn cancel_all(&self) {
        for e in &self.entries {
            e.cancel();
        }
    }
}

static WORK_NO: AtomicU64 = AtomicU64::new(0);

/// Same file, ignoring upper/lower case and `\` vs `/`.
pub fn same_file(a: &Path, b: &Path) -> bool {
    let n = |p: &Path| p.to_string_lossy().replace('\\', "/").to_lowercase();
    n(a) == n(b)
}

/// Final paths of numbered parts (`<stem> - part 001.ext` …).
pub fn part_name(dir: &Path, stem: &str, ext: &str, n: usize) -> PathBuf {
    dir.join(format!("{} - part {:03}.{}", stem, n, ext))
}

fn fill(args: &[String], work: &Path) -> Vec<String> {
    let w = work.to_string_lossy();
    // `{work%}` in names FFmpeg numbers itself (`part%03d`): a `%` of the folder is doubled.
    args.iter().map(|a| a.replace("{work}", &w).replace("{work%}", &w.replace('%', "%%"))).collect()
}

/// Runs FFmpeg once; true when it succeeded.
#[allow(clippy::too_many_arguments)]
fn run_ffmpeg(
    args: &[String],
    duration: f64,
    base: f32,
    weight: f32,
    state: &Arc<Mutex<OpState>>,
    cancel: &Arc<AtomicBool>,
    child_slot: &Arc<Mutex<Option<Child>>>,
    wake: &(impl Fn() + Send + Clone + 'static),
) -> bool {
    let Some(ff) = ffmpeg_path() else {
        state.lock().unwrap().error = "FFmpeg was not found. Put ffmpeg.exe next to ReelForge.exe or install it.".into();
        return false;
    };
    let mut full: Vec<String> = vec!["-hide_banner".into(), "-nostdin".into(), "-loglevel".into(), "error".into(), "-progress".into(), "pipe:1".into(), "-nostats".into()];
    full.extend(args.iter().cloned());
    {
        let mut st = state.lock().unwrap();
        st.log.push(format!("ffmpeg {}", full.iter().map(|a| if a.contains(' ') || a.is_empty() { format!("\"{}\"", a) } else { a.clone() }).collect::<Vec<_>>().join(" ")));
    }
    let spawned = hidden_command(&ff).args(&full).stdout(Stdio::piped()).stderr(Stdio::piped()).stdin(Stdio::null()).spawn();
    let mut child = match spawned {
        Ok(c) => c,
        Err(e) => {
            state.lock().unwrap().error = format!("Could not start FFmpeg: {}", e);
            return false;
        }
    };
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    *child_slot.lock().unwrap() = Some(child);
    if cancel.load(Ordering::SeqCst) {
        if let Some(c) = child_slot.lock().unwrap().as_mut() {
            let _ = c.kill();
        }
    }
    let st2 = state.clone();
    let errs = std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut e) = stderr {
            let mut buf = Vec::new();
            let _ = e.read_to_end(&mut buf);
            text = String::from_utf8_lossy(&buf).to_string();
        }
        let mut st = st2.lock().unwrap();
        for l in text.lines().filter(|l| !l.trim().is_empty()) {
            st.log.push(l.to_string());
        }
        let n = st.log.len();
        if n > 500 {
            st.log.drain(0..n - 500);
        }
        text
    });
    if let Some(out) = stdout {
        for line in BufReader::new(out).lines().map_while(Result::ok) {
            if let Some(v) = line.strip_prefix("out_time_us=").or_else(|| line.strip_prefix("out_time_ms=")) {
                if let Ok(us) = v.trim().parse::<f64>() {
                    if duration > 0.0 {
                        let p = (us / 1e6 / duration).clamp(0.0, 1.0) as f32;
                        state.lock().unwrap().progress = base + weight * p;
                        wake();
                    }
                }
            }
        }
    }
    let err_text = errs.join().unwrap_or_default();
    let status = child_slot.lock().unwrap().as_mut().and_then(|c| c.wait().ok());
    *child_slot.lock().unwrap() = None;
    let ok = status.map(|s| s.success()).unwrap_or(false);
    if !ok && !cancel.load(Ordering::SeqCst) {
        let last: Vec<&str> = err_text.lines().filter(|l| !l.trim().is_empty()).rev().take(2).collect();
        let msg = last.into_iter().rev().collect::<Vec<_>>().join(" · ");
        state.lock().unwrap().error = if msg.is_empty() { "FFmpeg stopped with an error".into() } else { msg };
    }
    ok
}

/// Runs a whole job (in the calling thread).
pub fn run(op: &Op, state: &Arc<Mutex<OpState>>, cancel: &Arc<AtomicBool>, child: &Arc<Mutex<Option<Child>>>, wake: &(impl Fn() + Send + Clone + 'static)) {
    let work = op.out_dir.join(work_name());
    let result = run_in(op, &work, state, cancel, child, wake);
    let _ = std::fs::remove_dir_all(&work);
    let mut st = state.lock().unwrap();
    match result {
        Ok(outputs) => {
            st.status = OpStatus::Done;
            st.progress = 1.0;
            st.outputs = outputs;
        }
        Err(e) => {
            if cancel.load(Ordering::SeqCst) {
                st.status = OpStatus::Cancelled;
                st.error.clear();
            } else {
                st.status = OpStatus::Failed;
                if st.error.is_empty() {
                    st.error = e;
                }
            }
        }
    }
}

fn run_in(op: &Op, work: &Path, state: &Arc<Mutex<OpState>>, cancel: &Arc<AtomicBool>, child: &Arc<Mutex<Option<Child>>>, wake: &(impl Fn() + Send + Clone + 'static)) -> Result<Vec<PathBuf>, String> {
    std::fs::create_dir_all(work).map_err(|e| format!("Cannot write to {}: {}", op.out_dir.display(), e))?;
    hide_folder(work);
    let total: f64 = op.steps.iter().map(|s| s.duration.max(0.05)).sum::<f64>().max(0.001);
    let mut base = 0f32;
    for (i, step) in op.steps.iter().enumerate() {
        if cancel.load(Ordering::SeqCst) {
            return Err("Stopped".into());
        }
        {
            let mut st = state.lock().unwrap();
            st.step = i + 1;
            st.step_label = step.label.clone();
            st.progress = base;
        }
        wake();
        for (name, body) in &step.files {
            // Whole paths in FFmpeg's file lists: names relative to the list go
            // wrong in folders with a `#` or `?` in their name.
            let dir = work.to_string_lossy().replace('\\', "/").replace('\'', "'\\''");
            std::fs::write(work.join(name), body.replace("{work}", &dir)).map_err(|e| e.to_string())?;
        }
        let weight = (step.duration.max(0.05) / total) as f32;
        let made = |n: &str| work.join(n).is_file();
        let mut ok = run_ffmpeg(&fill(&step.args, work), step.duration, base, weight, state, cancel, child, wake);
        if let Some(n) = &step.ok_if_made {
            ok = made(n);
            if ok {
                // FFmpeg complains when it has nothing left to do; the file is there.
                state.lock().unwrap().error.clear();
            }
        }
        if !ok && !cancel.load(Ordering::SeqCst) {
            if let Some(fb) = &step.fallback {
                {
                    let mut st = state.lock().unwrap();
                    st.log.push("— the graphics card refused this part; trying again on the processor —".into());
                    st.error.clear();
                    st.engine_fallback = true;
                }
                ok = run_ffmpeg(&fill(fb, work), step.duration, base, weight, state, cancel, child, wake);
            }
        }
        if !ok {
            return Err(if cancel.load(Ordering::SeqCst) { "Stopped".into() } else { format!("{} failed", step.label) });
        }
        base += weight;
    }
    if cancel.load(Ordering::SeqCst) {
        return Err("Stopped".into());
    }
    // Everything worked: move the finished files to their names.
    let moves: Vec<(PathBuf, PathBuf)> = match &op.finish {
        Finish::Files(list) => list.iter().map(|(n, p)| (work.join(n), p.clone())).collect(),
        Finish::Parts { dir, stem, ext } => {
            let mut parts: Vec<PathBuf> = std::fs::read_dir(work)
                .map_err(|e| e.to_string())?
                .filter_map(|e| e.ok().map(|e| e.path()))
                .filter(|p| p.file_name().map(|n| n.to_string_lossy().starts_with("part")).unwrap_or(false))
                .collect();
            parts.sort();
            parts.into_iter().enumerate().map(|(i, p)| (p, part_name(dir, stem, ext, i + 1))).collect()
        }
    };
    if moves.is_empty() {
        return Err("FFmpeg made no file".into());
    }
    for (from, to) in &moves {
        if !from.is_file() {
            return Err(format!("{} was not made", to.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()));
        }
        if to.exists() && !op.replace {
            return Err(format!("{} already exists", to.display()));
        }
    }
    let mut done = Vec::new();
    for (from, to) in moves {
        if let Some(d) = to.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        put_in_place(&from, &to).map_err(|e| format!("Cannot write {}: {}", to.display(), e))?;
        done.push(to);
    }
    Ok(done)
}

/// Hides one of our own work folders.
pub fn hide_folder(p: &Path) {
    #[cfg(windows)]
    hide(p);
    #[cfg(not(windows))]
    let _ = p;
}

/// Puts a finished file in its place. An older file of that name is replaced
/// in one step, so it is never gone before the new one is there.
pub fn put_in_place(from: &Path, to: &Path) -> std::io::Result<()> {
    if std::fs::rename(from, to).is_ok() {
        return Ok(());
    }
    // Another drive: copy next to the target first.
    let near = to.with_file_name(format!(".reelforge-{}-{}", std::process::id(), WORK_NO.fetch_add(1, Ordering::SeqCst)));
    let r = std::fs::copy(from, &near).and_then(|_| std::fs::rename(&near, to));
    if r.is_err() {
        let _ = std::fs::remove_file(&near);
    }
    r
}

/// A new name for a work folder.
pub fn work_name() -> String {
    format!(".reelforge-work-{}-{}", std::process::id(), WORK_NO.fetch_add(1, Ordering::SeqCst))
}

#[cfg(windows)]
fn hide(p: &Path) {
    use std::os::windows::ffi::OsStrExt;
    let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // FILE_ATTRIBUTE_HIDDEN on our own work folder only.
    unsafe {
        let _ = windows::Win32::Storage::FileSystem::SetFileAttributesW(windows::core::PCWSTR(wide.as_ptr()), windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN);
    }
}

/// Runs a job right here and waits (tests and the self-test).
#[cfg(test)]
pub fn run_now(op: &Op) -> OpState {
    let state = Arc::new(Mutex::new(OpState { steps: op.steps.len(), status: OpStatus::Running, ..Default::default() }));
    run(op, &state, &Arc::new(AtomicBool::new(false)), &Arc::new(Mutex::new(None)), &|| {});
    let s = state.lock().unwrap().clone();
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = crate::cut::test_dir(name);
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_failed_job_leaves_nothing_and_never_replaces() {
        if ffmpeg_path().is_none() {
            return;
        }
        let d = dir("ops-fail");
        let keep = d.join("keep.mkv");
        std::fs::write(&keep, b"mine").unwrap();
        // A step that writes a file and then one that fails.
        let ok_step = Step { label: "make".into(), args: vec!["-f".into(), "lavfi".into(), "-i".into(), "testsrc2=d=0.2".into(), "{work}/a.mkv".into()], duration: 0.2, ..Default::default() };
        let bad_step = Step { label: "broken".into(), args: vec!["-i".into(), "{work}/missing.mkv".into(), "{work}/b.mkv".into()], ..Default::default() };
        let op = Op { title: "t".into(), steps: vec![ok_step.clone(), bad_step], finish: Finish::Files(vec![("a.mkv".into(), keep.clone())]), out_dir: d.clone(), replace: true };
        let st = run_now(&op);
        assert_eq!(st.status, OpStatus::Failed);
        assert!(!st.error.is_empty());
        assert_eq!(std::fs::read(&keep).unwrap(), b"mine", "the old file is untouched");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no work folder or half file is left");

        // Without permission an existing file is never replaced.
        let op = Op { title: "t".into(), steps: vec![ok_step.clone()], finish: Finish::Files(vec![("a.mkv".into(), keep.clone())]), out_dir: d.clone(), replace: false };
        assert_eq!(run_now(&op).status, OpStatus::Failed);
        assert_eq!(std::fs::read(&keep).unwrap(), b"mine");

        // With permission it is, once the new one is complete.
        let op = Op { replace: true, ..op };
        let st = run_now(&op);
        assert_eq!(st.status, OpStatus::Done, "{:?}", st.log);
        assert!(std::fs::metadata(&keep).unwrap().len() > 100);
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1);
    }

    #[test]
    fn jobs_run_one_after_another_and_can_be_cancelled() {
        if ffmpeg_path().is_none() {
            return;
        }
        let d = dir("ops-queue");
        let mk = |name: &str, secs: f64| Op {
            title: name.into(),
            steps: vec![Step {
                label: "make".into(),
                args: vec!["-f".into(), "lavfi".into(), "-i".into(), format!("testsrc2=d={}", secs), "{work}/x.mkv".into()],
                duration: secs,
                ..Default::default()
            }],
            finish: Finish::Files(vec![("x.mkv".into(), d.join(format!("{}.mkv", name)))]),
            out_dir: d.clone(),
            replace: false,
        };
        let mut q = OpQueue::default();
        let a = q.push(mk("a", 0.3));
        let b = q.push(mk("b", 0.3));
        let c = q.push(mk("c", 0.3));
        assert_eq!(q.planned_outputs().len(), 3);
        q.entries.iter().find(|e| e.id == c).unwrap().cancel();
        for _ in 0..600 {
            q.pump(|| {});
            if !q.busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let status = |id: u64| q.entries.iter().find(|e| e.id == id).unwrap().snapshot().status;
        assert_eq!((status(a), status(b), status(c)), (OpStatus::Done, OpStatus::Done, OpStatus::Cancelled));
        assert!(d.join("a.mkv").is_file() && d.join("b.mkv").is_file() && !d.join("c.mkv").exists());
        q.clear_finished();
        assert!(q.entries.is_empty());
    }
}
