//! The Tracks workspace's logic: keep, drop, reorder and label tracks, add
//! tracks, attachments and chapters from other files, change the container,
//! save single tracks (demux), split a file into parts and join files.

use crate::media::{self, Chapter, Container, Details, Fit, Kind, PacketIndex, Stream};
use crate::ops::{Finish, Op, Step};
use std::path::{Path, PathBuf};

/// A file the output takes tracks from (the first one is the main file).
#[derive(Clone, Debug)]
pub struct Input {
    pub path: PathBuf,
    pub details: Details,
    /// Seconds the tracks of this file are moved later (negative: earlier).
    pub delay: f64,
}

/// One track of the output, with the person's edits.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    pub input: usize,
    pub stream: Stream,
    pub keep: bool,
    pub lang: String,
    pub title: String,
    pub default: bool,
    pub forced: bool,
}

impl Track {
    pub fn from_stream(input: usize, s: &Stream) -> Track {
        Track { input, stream: s.clone(), keep: s.kind != Kind::Data, lang: s.lang.clone(), title: s.title.clone(), default: s.default, forced: s.forced }
    }
    pub fn edited(&self) -> bool {
        self.lang != self.stream.lang || self.title != self.stream.title || self.default != self.stream.default || self.forced != self.stream.forced
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Chapters {
    /// The main file's chapters.
    Keep,
    Remove,
    /// From a chapter file (already read).
    Replace(Vec<Chapter>),
}

#[derive(Clone, Debug)]
pub struct MuxJob {
    pub inputs: Vec<Input>,
    /// In output order.
    pub tracks: Vec<Track>,
    /// Files to attach (fonts, pictures); MKV only.
    pub attach: Vec<PathBuf>,
    pub chapters: Chapters,
    pub container: Container,
    pub output: PathBuf,
}

/// Every track of a file, as it stands.
pub fn tracks_of(input: usize, d: &Details) -> Vec<Track> {
    d.streams.iter().map(|s| Track::from_stream(input, s)).collect()
}

/// Problems that stop the job (first) and warnings (second).
pub fn check(job: &MuxJob) -> (Vec<String>, Vec<String>) {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();
    let kept: Vec<&Track> = job.tracks.iter().filter(|t| t.keep).collect();
    if !kept.iter().any(|t| matches!(t.stream.kind, Kind::Video | Kind::Audio | Kind::Subtitle)) {
        errors.push("Keep at least one video, audio or subtitle track".to_string());
    }
    for t in &kept {
        match media::fit(job.container, &t.stream) {
            Fit::No(why) => errors.push(format!("{} {} ({}): {}", t.stream.kind.label(), track_ref(job, t), t.stream.codec_name(), why)),
            Fit::Convert { note, .. } => warnings.push(format!("{} {}: {}", t.stream.kind.label(), track_ref(job, t), note)),
            Fit::Copy => {}
        }
    }
    if !job.attach.is_empty() && job.container != Container::Mkv {
        errors.push("Attached files need MKV".into());
    }
    if job.container != Container::Mkv {
        for k in [Kind::Audio, Kind::Subtitle] {
            if kept.iter().filter(|t| t.stream.kind == k && t.forced).count() > 0 && job.container == Container::Webm {
                warnings.push(format!("WebM does not keep the forced flag of {} tracks", k.label().to_lowercase()));
            }
        }
    }
    for k in [Kind::Video, Kind::Audio, Kind::Subtitle] {
        if kept.iter().filter(|t| t.stream.kind == k && t.default).count() > 1 {
            warnings.push(format!("More than one {} track is marked default; players use the first", k.label().to_lowercase()));
        }
    }
    if job.inputs.iter().any(|i| ops_same(&i.path, &job.output)) {
        errors.push("The output cannot be one of the files it is made from".into());
    }
    if matches!(job.chapters, Chapters::Replace(_)) && !job.container.chapters() {
        warnings.push("WebM cannot hold chapters; they are left out".into());
    }
    (errors, warnings)
}

fn ops_same(a: &Path, b: &Path) -> bool {
    crate::ops::same_file(a, b)
}

/// "#3" for tracks of the main file, "#1 of subs.srt" for added files.
pub fn track_ref(job: &MuxJob, t: &Track) -> String {
    if t.input == 0 {
        format!("#{}", t.stream.index)
    } else {
        let name = job.inputs.get(t.input).and_then(|i| i.path.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        format!("#{} of {}", t.stream.index, name)
    }
}

fn is_text_sub_file(p: &Path) -> bool {
    matches!(p.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref(), Some("srt" | "ass" | "ssa" | "vtt"))
}

/// The FFmpeg arguments that write the job to `{work}/<name>`, and the text
/// files they need in the work folder.
pub fn mux_args(job: &MuxJob, name: &str) -> (Vec<String>, Vec<(String, String)>) {
    let mut a: Vec<String> = Vec::new();
    let mut files = Vec::new();
    for (i, inp) in job.inputs.iter().enumerate() {
        // FFmpeg moves every file to its first time stamp. A track saved on its
        // own that begins 1 s late must stay 1 s late when it is added again.
        let own = inp.path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        let late = if i > 0 && !is_text_sub_file(&inp.path) && media::keeps_start(&own) { inp.details.start.max(0.0) } else { 0.0 };
        let delay = inp.delay + late;
        if delay.abs() > 0.0005 {
            a.extend(["-itsoffset".into(), format!("{:.3}", delay)]);
        }
        if is_text_sub_file(&inp.path) {
            if let Some(enc) = crate::engine::subtitle_charenc(&inp.path) {
                a.extend(["-sub_charenc".into(), enc.into()]);
            }
        }
        a.extend(["-i".into(), inp.path.to_string_lossy().to_string()]);
    }
    let chapters_in = job.inputs.len();
    let mut chapter_map = "0".to_string();
    match (&job.chapters, job.container.chapters()) {
        (Chapters::Replace(list), true) => {
            files.push(("chapters.txt".to_string(), media::ffmetadata(list)));
            a.extend(["-f".into(), "ffmetadata".into(), "-i".into(), "{work}/chapters.txt".into()]);
            chapter_map = chapters_in.to_string();
        }
        (Chapters::Keep, true) => {}
        _ => chapter_map = "-1".into(),
    }
    let mut out_i = 0usize;
    let mut attachments = 0usize;
    for t in job.tracks.iter().filter(|t| t.keep) {
        let enc = match media::fit(job.container, &t.stream) {
            Fit::No(_) => continue,
            Fit::Convert { encoder, .. } => encoder.to_string(),
            Fit::Copy => {
                // A text subtitle file in an old code page is turned into UTF-8.
                let p = &job.inputs[t.input].path;
                if t.input > 0 && t.stream.kind == Kind::Subtitle && is_text_sub_file(p) && crate::engine::subtitle_charenc(p).is_some() {
                    match t.stream.codec.as_str() {
                        "ass" | "ssa" => "ass".into(),
                        "webvtt" => "webvtt".into(),
                        _ => "srt".into(),
                    }
                } else {
                    "copy".into()
                }
            }
        };
        a.extend(["-map".into(), format!("{}:{}", t.input, t.stream.index)]);
        if t.stream.kind == Kind::Attachment {
            attachments += 1;
            out_i += 1;
            continue;
        }
        a.extend([format!("-c:{}", out_i), enc]);
        let lang = if t.lang.is_empty() { "und".to_string() } else { t.lang.clone() };
        a.extend([format!("-metadata:s:{}", out_i), format!("language={}", lang)]);
        a.extend([format!("-metadata:s:{}", out_i), format!("title={}", t.title)]);
        if matches!(job.container, Container::Mp4 | Container::Mov) {
            a.extend([format!("-metadata:s:{}", out_i), format!("handler_name={}", t.title)]);
        }
        let mut disp: Vec<&str> = Vec::new();
        if t.default {
            disp.push("default");
        }
        if t.forced {
            disp.push("forced");
        }
        if t.stream.cover {
            disp.push("attached_pic");
        }
        a.extend([format!("-disposition:{}", out_i), if disp.is_empty() { "0".to_string() } else { disp.join("+") }]);
        out_i += 1;
    }
    for f in &job.attach {
        a.extend(["-attach".into(), f.to_string_lossy().to_string()]);
        a.extend([format!("-metadata:s:t:{}", attachments), format!("mimetype={}", media::mimetype_for(f))]);
        let fname = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        a.extend([format!("-metadata:s:t:{}", attachments), format!("filename={}", fname)]);
        attachments += 1;
    }
    a.extend(["-map_metadata".into(), "0".into(), "-map_chapters".into(), chapter_map]);
    if matches!(job.container, Container::Mp4 | Container::Mov) {
        a.extend(["-movflags".into(), "+faststart".into()]);
    }
    a.push(format!("{{work}}/{}", name));
    (a, files)
}

pub fn plan_mux(job: &MuxJob, replace: bool) -> Result<Op, String> {
    let (errors, _) = check(job);
    if let Some(e) = errors.first() {
        return Err(e.clone());
    }
    let name = format!("out.{}", job.container.ext());
    let (args, files) = mux_args(job, &name);
    let dur = job.inputs.first().map(|i| i.details.duration).unwrap_or(0.0);
    let out_dir = job.output.parent().map(|p| p.to_path_buf()).unwrap_or_default();
    Ok(Op {
        title: format!("Write {}", job.output.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
        steps: vec![Step { label: "Writing tracks".into(), args, duration: dur, files, ..Default::default() }],
        finish: Finish::Files(vec![(name, job.output.clone())]),
        out_dir,
        replace,
    })
}

// ---------------------------------------------------------------- extract

/// Where a saved track goes: "<stem> - track 2 [eng] Commentary.m4a".
pub fn extract_name(dir: &Path, stem: &str, s: &Stream) -> PathBuf {
    if s.kind == Kind::Attachment && !s.filename.is_empty() {
        return dir.join(format!("{} - {}", stem, crate::cut::safe_name(&s.filename)));
    }
    let ext = if s.cover {
        if s.codec == "png" {
            "png"
        } else {
            "jpg"
        }
    } else {
        media::extract_format(s).0
    };
    let mut n = format!("{} - track {}", stem, s.index);
    if !s.lang.is_empty() {
        n.push_str(&format!(" [{}]", s.lang));
    }
    if !s.title.is_empty() {
        n.push_str(&format!(" {}", crate::cut::safe_name(&s.title)));
    }
    if s.kind == Kind::Audio && s.starts_at >= 0.05 && !media::keeps_start(ext) {
        n.push_str(&format!(" (starts {:.2} s late)", s.starts_at));
    }
    dir.join(format!("{}.{}", n, ext))
}

/// Saves tracks of a file each to its own file; `chapters` also saves the chapter list.
pub fn plan_extract(path: &Path, d: &Details, streams: &[usize], chapters: bool, out_dir: &Path, replace: bool) -> Result<Op, String> {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let src = path.to_string_lossy().to_string();
    let mut steps = Vec::new();
    let mut finals = Vec::new();
    for s in d.streams.iter().filter(|s| streams.contains(&s.index)) {
        let mut final_path = extract_name(out_dir, &stem, s);
        // Two attachments may have the same name: keep both.
        let mut n = 2;
        while finals.iter().any(|(_, p): &(String, PathBuf)| ops_same(p, &final_path)) {
            let first = extract_name(out_dir, &stem, s);
            let name = first.file_stem().map(|x| x.to_string_lossy().to_string()).unwrap_or_default();
            let ext = first.extension().map(|x| format!(".{}", x.to_string_lossy())).unwrap_or_default();
            final_path = first.with_file_name(format!("{} ({}){}", name, n, ext));
            n += 1;
        }
        let ext = final_path.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
        let work = format!("t{:03}.{}", s.index, ext);
        let label = format!("Saving {} track {}", s.kind.label().to_lowercase(), s.index);
        let step = if s.kind == Kind::Attachment {
            Step {
                label,
                args: vec![format!("-dump_attachment:{}", s.index), format!("{{work}}/{}", work), "-i".into(), src.clone(), "-f".into(), "null".into(), "-".into()],
                ok_if_made: Some(work.clone()),
                ..Default::default()
            }
        } else if s.cover {
            Step {
                label,
                args: vec![
                    "-i".into(),
                    src.clone(),
                    "-map".into(),
                    format!("0:{}", s.index),
                    "-c".into(),
                    "copy".into(),
                    "-frames:v".into(),
                    "1".into(),
                    "-f".into(),
                    "image2".into(),
                    format!("{{work}}/{}", work),
                ],
                ..Default::default()
            }
        } else {
            let (_, conv) = media::extract_format(s);
            // Times count from the start of the whole file, not of this track.
            let mut a = vec![
                "-copyts".to_string(),
                "-itsoffset".into(),
                format!("{:.6}", -d.start),
                "-i".into(),
                src.clone(),
                "-map".into(),
                format!("0:{}", s.index),
                "-c".into(),
                conv.unwrap_or("copy").to_string(),
                "-map_chapters".into(),
                "-1".into(),
            ];
            if ext == "m4a" || ext == "mp4" {
                a.extend(["-movflags".into(), "+faststart".into()]);
            }
            if ext == "sup" {
                a.extend(["-f".into(), "sup".into()]);
            }
            a.push(format!("{{work}}/{}", work));
            Step { label, args: a, duration: d.duration, ..Default::default() }
        };
        steps.push(step);
        finals.push((work, final_path));
    }
    if chapters && !d.chapters.is_empty() {
        steps.push(Step { label: "Saving the chapters".into(), args: vec!["-i".into(), src.clone(), "-f".into(), "ffmetadata".into(), "{work}/chapters.txt".into()], ..Default::default() });
        finals.push(("chapters.txt".into(), out_dir.join(format!("{} - chapters.txt", stem))));
    }
    if steps.is_empty() {
        return Err("Tick the tracks to save first".into());
    }
    Ok(Op { title: format!("Save {} track(s) of {}", finals.len(), stem), steps, finish: Finish::Files(finals), out_dir: out_dir.to_path_buf(), replace })
}

// ---------------------------------------------------------------- split

#[derive(Clone, Debug, PartialEq)]
pub enum SplitBy {
    /// Parts of at most this many bytes.
    Size(u64),
    /// Parts of this many seconds.
    Duration(f64),
    /// This many parts of equal length.
    Parts(u32),
    /// At every chapter.
    Chapters,
    /// At these times.
    Times(Vec<f64>),
}

/// The times where new parts start (the split lands on the next keyframe).
pub fn split_times(by: &SplitBy, d: &Details, idx: &PacketIndex) -> Vec<f64> {
    let dur = d.duration;
    let mut t: Vec<f64> = match by {
        SplitBy::Duration(s) if *s > 0.5 => {
            let n = (dur / s).ceil() as usize;
            (1..n).map(|i| i as f64 * s).collect()
        }
        SplitBy::Parts(n) if *n > 1 => (1..*n).map(|i| dur * i as f64 / *n as f64).collect(),
        SplitBy::Chapters => d.chapters.iter().map(|c| c.start).collect(),
        SplitBy::Times(v) => v.clone(),
        SplitBy::Size(limit) if *limit > 0 => {
            // About 2% of each part, and some for its headers, goes to the container itself.
            let room = (*limit as f64 * 0.98 - (*limit as f64 * 0.02).min(20_000.0)) as u64;
            let mut out = Vec::new();
            let mut part_start = 0u64;
            let mut last_fit: Option<(f64, u64)> = None;
            for (k, b) in idx.keyframes.iter().zip(&idx.bytes_before_key) {
                if *k <= 0.0 {
                    continue;
                }
                if b - part_start > room {
                    if let Some((lk, lb)) = last_fit.take() {
                        out.push(lk);
                        part_start = lb;
                        if b - part_start <= room {
                            last_fit = Some((*k, *b));
                        }
                        continue;
                    }
                }
                if b - part_start <= room {
                    last_fit = Some((*k, *b));
                }
            }
            if idx.total_bytes - part_start > room {
                if let Some((lk, _)) = last_fit {
                    if out.last() != Some(&lk) {
                        out.push(lk);
                    }
                }
            }
            out
        }
        _ => vec![],
    };
    if matches!(by, SplitBy::Size(_)) {
        // Already keyframes; leaving one out would make a part too big.
        return t;
    }
    t.retain(|x| *x > 0.5 && *x < dur - 0.5);
    t.sort_by(f64::total_cmp);
    t.dedup_by(|a, b| (*a - *b).abs() < 0.5);
    t
}

/// The keyframes on which parts asked for at `times` really start (the next one
/// after each time). Two times before the same keyframe make one part.
pub fn land_on_keyframes(times: &[f64], keys: &[f64]) -> Vec<f64> {
    if keys.is_empty() {
        return times.to_vec();
    }
    let mut out: Vec<f64> = times.iter().filter_map(|t| keys.iter().copied().find(|k| *k >= *t - 0.001)).collect();
    out.dedup();
    out
}

/// Splits a file into numbered parts, without re-encoding. `keys` are its keyframes.
pub fn plan_split(path: &Path, d: &Details, times: &[f64], keys: &[f64], container: Container, out_dir: &Path, replace: bool) -> Result<(Op, Vec<String>), String> {
    let times = land_on_keyframes(times, keys);
    if times.is_empty() {
        return Err("Nothing to split: the file is shorter than one part".into());
    }
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let mut notes = Vec::new();
    let mut a: Vec<String> = vec!["-i".into(), path.to_string_lossy().to_string()];
    let mut out_i = 0;
    for s in &d.streams {
        if !matches!(s.kind, Kind::Video | Kind::Audio | Kind::Subtitle) || s.cover {
            if s.kind != Kind::Data {
                notes.push(format!("{} {} is not copied into the parts", s.kind.label(), s.index));
            }
            continue;
        }
        match media::fit(container, s) {
            Fit::No(why) => {
                notes.push(format!("{} track {} is left out: {}", s.kind.label(), s.index, why));
                continue;
            }
            Fit::Convert { encoder, note } => {
                a.extend(["-map".into(), format!("0:{}", s.index), format!("-c:{}", out_i), encoder.into()]);
                notes.push(format!("{} track {}: {}", s.kind.label(), s.index, note));
            }
            Fit::Copy => a.extend(["-map".into(), format!("0:{}", s.index), format!("-c:{}", out_i), "copy".into()]),
        }
        if matches!(container, Container::Mp4 | Container::Mov) && !s.title.is_empty() {
            a.extend([format!("-metadata:s:{}", out_i), format!("handler_name={}", s.title)]);
        }
        out_i += 1;
    }
    if out_i == 0 {
        return Err("No track of this file can go into that container".into());
    }
    let fmt = match container {
        Container::Mkv => "matroska",
        Container::Mp4 => "mp4",
        Container::Mov => "mov",
        Container::Webm => "webm",
    };
    // FFmpeg starts a part on the first keyframe at or after the time it is
    // given, but its clock is a little off in some formats: ask well before.
    let list: Vec<String> = times
        .iter()
        .map(|t| {
            let gap = media::key_before(keys, *t).map(|k| (t - k) * 0.5).unwrap_or(0.002);
            format!("{:.3}", (t - gap.min(0.3)).max(0.001))
        })
        .collect();
    a.extend(["-map_metadata".into(), "0".into(), "-map_chapters".into(), "-1".into(), "-f".into(), "segment".into(), "-segment_format".into(), fmt.into(), "-segment_times".into(), list.join(",")]);
    a.extend(["-reset_timestamps".into(), "1".into(), "-segment_start_number".into(), "1".into()]);
    a.push(format!("{{work%}}/part%03d.{}", container.ext()));
    let op = Op {
        title: format!("Split {} into {} parts", stem, times.len() + 1),
        steps: vec![Step { label: "Splitting".into(), args: a, duration: d.duration, ..Default::default() }],
        finish: Finish::Parts { dir: out_dir.to_path_buf(), stem: stem.clone(), ext: container.ext().into() },
        out_dir: out_dir.to_path_buf(),
        replace,
    };
    Ok((op, notes))
}

/// The names a split will most likely write.
#[cfg(test)]
pub fn split_outputs(path: &Path, parts: usize, container: Container, out_dir: &Path) -> Vec<PathBuf> {
    let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    (1..=parts).map(|n| crate::ops::part_name(out_dir, &stem, container.ext(), n)).collect()
}

// ---------------------------------------------------------------- join

/// Why these files cannot be joined without re-encoding (empty: they can).
pub fn join_problems(files: &[(PathBuf, Details)]) -> Vec<String> {
    let mut out = Vec::new();
    let Some((first_path, first)) = files.first() else { return out };
    let sig = |d: &Details| -> Vec<(Kind, String)> { d.streams.iter().filter(|s| matches!(s.kind, Kind::Video | Kind::Audio) && !s.cover).map(|s| (s.kind, s.codec.clone())).collect() };
    // FFmpeg pairs the tracks by their number.
    let order = |d: &Details| -> Vec<(usize, Kind)> { d.streams.iter().filter(|s| matches!(s.kind, Kind::Video | Kind::Audio) && !s.cover).map(|s| (s.index, s.kind)).collect() };
    let base = sig(first);
    let fname = |p: &Path| p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    for (p, d) in files.iter().skip(1) {
        let s = sig(d);
        if s != base {
            let show = |v: &[(Kind, String)]| v.iter().map(|(k, c)| format!("{} {}", k.label().to_lowercase(), c)).collect::<Vec<_>>().join(", ");
            out.push(format!("{} has other tracks ({}) than {} ({})", fname(p), show(&s), fname(first_path), show(&base)));
            continue;
        }
        let clash = d.streams.iter().any(|s| s.kind == Kind::Subtitle && first.streams.iter().any(|t| t.index == s.index && (t.kind != s.kind || t.codec != s.codec)));
        if order(d) != order(first) || clash {
            out.push(format!("{} has its tracks in another order than {} (give them the same order in “Tracks” first)", fname(p), fname(first_path)));
            continue;
        }
        // These codecs keep their settings only in the file's header, which a
        // joined file has just once.
        if let Some((s, _)) = d
            .streams
            .iter()
            .filter_map(|s| first.streams.iter().find(|t| t.index == s.index).map(|t| (s, t)))
            .find(|(s, t)| matches!(s.codec.as_str(), "vorbis" | "theora" | "mpeg4" | "vc1" | "wmv3") && s.setup != t.setup)
        {
            out.push(format!("{} was made with other {} settings than {}", fname(p), s.codec, fname(first_path)));
        }
        if let (Some(a), Some(b)) = (first.video(), d.video()) {
            if a.rotation.rem_euclid(360) != b.rotation.rem_euclid(360) {
                out.push(format!("{} is turned another way than {}", fname(p), fname(first_path)));
            }
            if (a.width, a.height) != (b.width, b.height) {
                out.push(format!("{} is {}×{}, {} is {}×{}", fname(p), b.width, b.height, fname(first_path), a.width, a.height));
            }
            if !a.pix_fmt.is_empty() && !b.pix_fmt.is_empty() && a.pix_fmt != b.pix_fmt {
                out.push(format!("{} uses {} colour, {} uses {}", fname(p), b.pix_fmt, fname(first_path), a.pix_fmt));
            }
            if a.fps > 0.0 && b.fps > 0.0 && (a.fps - b.fps).abs() > 0.01 {
                out.push(format!("{} has {:.3} fps, {} has {:.3}", fname(p), b.fps, fname(first_path), a.fps));
            }
        }
        let auds = |d: &Details| -> Vec<(u32, u32, String)> { d.streams.iter().filter(|s| s.kind == Kind::Audio).map(|s| (s.sample_rate, s.channels, s.profile.clone())).collect() };
        if auds(first) != auds(d) {
            out.push(format!("{} has other sound settings (sample rate, channels or profile) than {}", fname(p), fname(first_path)));
        }
    }
    out
}

fn concat_line(p: &Path) -> String {
    format!("file '{}'\n", p.to_string_lossy().replace('\\', "/").replace('\'', "'\\''"))
}

/// Joins files end to end without re-encoding (they must match; see [`join_problems`]).
pub fn plan_join(files: &[(PathBuf, Details)], container: Container, output: &Path, replace: bool) -> Result<(Op, Vec<String>), String> {
    if files.len() < 2 {
        return Err("Add at least two files to join".into());
    }
    if files.iter().any(|(p, _)| ops_same(p, output)) {
        return Err("The output cannot be one of the files it is made from".into());
    }
    // HEVC made with different settings: each file's settings go in front of its
    // keyframes first, or every file after the first would decode to garbage.
    let hevc = |d: &Details| d.video().filter(|v| v.codec == "hevc").map(|v| v.setup.clone());
    let own_settings = hevc(&files[0].1).is_some() && files.iter().any(|(_, d)| hevc(d) != hevc(&files[0].1));
    let joins = |s: &Stream| matches!(s.kind, Kind::Video | Kind::Audio | Kind::Subtitle) && !s.cover;
    let mut steps: Vec<Step> = Vec::new();
    if own_settings {
        for (i, (p, d)) in files.iter().enumerate() {
            let mut args: Vec<String> = vec!["-copyts".into(), "-i".into(), p.to_string_lossy().to_string(), "-c".into(), "copy".into(), "-bsf:v".into(), crate::cut::in_band("hevc")];
            for (n, s) in d.streams.iter().filter(|s| joins(s)).enumerate() {
                args.extend(["-map".into(), format!("0:{}", s.index)]);
                if s.codec == "mov_text" {
                    args.extend([format!("-c:{}", n), "srt".into()]);
                }
            }
            args.push(format!("{{work}}/in{:03}.mkv", i));
            steps.push(Step { label: format!("Preparing {}", i + 1), args, duration: d.duration, ..Default::default() });
        }
    }
    // Each file lasts until the next one's picture follows its last picture
    // exactly (FFmpeg places a file by its earliest stream, which is not
    // always the picture).
    let list: String = files
        .iter()
        .enumerate()
        .map(|(i, (p, d))| {
            let mut l = if own_settings { format!("file 'in{:03}.mkv'\n", i) } else { concat_line(p) };
            if let Some((_, next)) = files.get(i + 1) {
                if d.length > 0.0 && next.length > 0.0 {
                    let end = d.video_start + d.length;
                    let lead = next.video_start.max(0.0);
                    l.push_str(&format!("duration {:.6}\n", (end - lead).max(0.04)));
                }
            }
            l
        })
        .collect();
    let first = &files[0].1;
    let mut notes = Vec::new();
    let mut a: Vec<String> = vec!["-f".into(), "concat".into(), "-safe".into(), "0".into(), "-i".into(), "{work}/list.txt".into()];
    let mut out_i = 0;
    for (n, s) in first.streams.iter().filter(|s| joins(s)).enumerate() {
        // The prepared files hold only these tracks.
        let from = if own_settings { n } else { s.index };
        match media::fit(container, s) {
            Fit::No(why) => {
                notes.push(format!("{} track {} is left out: {}", s.kind.label(), s.index, why));
                continue;
            }
            Fit::Convert { encoder, note } => {
                a.extend(["-map".into(), format!("0:{}", from), format!("-c:{}", out_i), encoder.into()]);
                notes.push(format!("{} track {}: {}", s.kind.label(), s.index, note));
            }
            Fit::Copy => {
                let c = if own_settings && s.codec == "mov_text" { "mov_text" } else { "copy" };
                a.extend(["-map".into(), format!("0:{}", from), format!("-c:{}", out_i), c.into()]);
            }
        }
        if matches!(container, Container::Mp4 | Container::Mov) && !s.title.is_empty() {
            a.extend([format!("-metadata:s:{}", out_i), format!("handler_name={}", s.title)]);
        }
        out_i += 1;
    }
    a.extend(["-map_metadata".into(), "0".into()]);
    if matches!(container, Container::Mp4 | Container::Mov) {
        a.extend(["-movflags".into(), "+faststart".into()]);
    }
    let name = format!("joined.{}", container.ext());
    a.push(format!("{{work}}/{}", name));
    let total: f64 = files.iter().map(|(_, d)| d.duration).sum();
    steps.push(Step { label: "Joining".into(), args: a, duration: total, files: vec![("list.txt".into(), list)], ..Default::default() });
    let op = Op {
        title: format!("Join {} files", files.len()),
        steps,
        finish: Finish::Files(vec![(name, output.to_path_buf())]),
        out_dir: output.parent().map(|p| p.to_path_buf()).unwrap_or_default(),
        replace,
    };
    Ok((op, notes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cut::test_dir;
    use crate::cut::tests::{decodes_cleanly, measure, sample};
    use crate::ops::{run_now, OpStatus};

    fn fresh(name: &str) -> Option<(PathBuf, PathBuf)> {
        let base = test_dir("mux");
        let src = sample(&base, "sample.mkv")?;
        let out = base.join(name);
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).ok()?;
        Some((src, out))
    }

    fn job(src: &Path, out: &Path, c: Container) -> MuxJob {
        let d = media::inspect(src);
        MuxJob { tracks: tracks_of(0, &d), inputs: vec![Input { path: src.to_path_buf(), details: d, delay: 0.0 }], attach: vec![], chapters: Chapters::Keep, container: c, output: out.to_path_buf() }
    }

    #[test]
    fn mux_command_sets_languages_titles_and_flags() {
        let d = Details {
            ok: true,
            duration: 10.0,
            streams: vec![
                Stream { index: 0, kind: Kind::Video, codec: "h264".into(), ..Default::default() },
                Stream { index: 1, kind: Kind::Audio, codec: "aac".into(), lang: "eng".into(), ..Default::default() },
                Stream { index: 2, kind: Kind::Subtitle, codec: "subrip".into(), ..Default::default() },
            ],
            ..Default::default()
        };
        let mut j = MuxJob {
            tracks: tracks_of(0, &d),
            inputs: vec![Input { path: "C:/v/a.mkv".into(), details: d, delay: 0.0 }],
            attach: vec![],
            chapters: Chapters::Remove,
            container: Container::Mp4,
            output: "C:/v/b.mp4".into(),
        };
        j.tracks[2].lang = "kur".into();
        j.tracks[2].title = "Kurdî".into();
        j.tracks[2].forced = true;
        j.tracks[2].default = true;
        j.tracks.swap(1, 2);
        let (a, _) = mux_args(&j, "out.mp4");
        let s = a.join(" ");
        assert!(s.contains("-map 0:0 -c:0 copy"), "{s}");
        assert!(s.contains("-map 0:2 -c:1 mov_text -metadata:s:1 language=kur -metadata:s:1 title=Kurdî -metadata:s:1 handler_name=Kurdî -disposition:1 default+forced"), "{s}");
        assert!(s.contains("-map 0:1 -c:2 copy -metadata:s:2 language=eng -metadata:s:2 title= -metadata:s:2 handler_name= -disposition:2 0"), "{s}");
        assert!(s.contains("-map_chapters -1"), "{s}");
        let (errors, warnings) = check(&j);
        assert!(errors.is_empty(), "{errors:?}");
        assert!(warnings.iter().any(|w| w.contains("MP4 text")), "{warnings:?}");
        j.attach.push("C:/f/font.ttf".into());
        assert!(!check(&j).0.is_empty(), "attachments need MKV");
        j.output = "C:/v/A.MKV".into();
        j.inputs[0].path = "c:\\v\\a.mkv".into();
        assert!(check(&j).0.iter().any(|e| e.contains("cannot be one of the files")));
    }

    #[test]
    fn tracks_are_edited_added_and_saved_back() {
        let Some((src, out)) = fresh("mux") else { return };
        // An extra subtitle file in an old Arabic code page, a font and new chapters.
        let srt = out.join("extra.srt");
        let mut body = b"1\n00:00:02,000 --> 00:00:04,000\n".to_vec();
        body.extend([0xD3, 0xE1, 0xC7, 0xE3, b'\n']); // "سلام" in Windows-1256
        std::fs::write(&srt, body).unwrap();
        let font = out.join("font.ttf");
        std::fs::write(&font, b"not really a font").unwrap();
        let mut j = job(&src, &out.join("edited.mkv"), Container::Mkv);
        let sd = media::inspect(&srt);
        j.tracks.extend(tracks_of(1, &sd));
        j.inputs.push(Input { path: srt.clone(), details: sd, delay: 1.0 });
        j.tracks[1].keep = false; // drop the English audio
        j.tracks[2].lang = "ckb".into();
        j.tracks[2].default = true;
        j.tracks[4].lang = "ara".into();
        j.tracks[4].title = "Arabic".into();
        j.tracks[4].forced = true;
        j.tracks.swap(2, 3); // subtitles before the remaining audio
        j.attach.push(font.clone());
        j.chapters = Chapters::Replace(vec![Chapter { start: 0.0, end: 5.0, title: "One".into() }, Chapter { start: 5.0, end: 10.0, title: "Two".into() }]);
        let op = plan_mux(&j, false).unwrap();
        let st = run_now(&op);
        assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
        let d = media::inspect(&out.join("edited.mkv"));
        let kinds: Vec<Kind> = d.streams.iter().map(|s| s.kind).collect();
        assert_eq!(kinds, vec![Kind::Video, Kind::Subtitle, Kind::Audio, Kind::Subtitle, Kind::Attachment]);
        assert_eq!((d.streams[2].lang.as_str(), d.streams[2].title.as_str(), d.streams[2].default), ("ckb", "Commentary", true));
        assert_eq!((d.streams[3].lang.as_str(), d.streams[3].title.as_str(), d.streams[3].forced), ("ara", "Arabic", true));
        assert_eq!(d.streams[4].filename, "font.ttf");
        assert_eq!(d.streams[4].mimetype, "font/ttf");
        assert_eq!(d.chapters.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), vec!["One", "Two"]);

        // The added subtitle was turned into UTF-8 and moved 1 s later.
        let ex = plan_extract(&out.join("edited.mkv"), &d, &[3, 4], true, &out, false).unwrap();
        let st = run_now(&ex);
        assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
        assert_eq!(st.outputs.len(), 3);
        let text = std::fs::read_to_string(&st.outputs[0]).unwrap();
        assert!(text.contains("سلام") && text.contains("00:00:03,000"), "{text}");
        assert_eq!(std::fs::read(&st.outputs[1]).unwrap(), b"not really a font");
        assert!(std::fs::read_to_string(&st.outputs[2]).unwrap().contains("title=Two"));
        assert!(st.outputs[0].file_name().unwrap().to_string_lossy().starts_with("edited - track 3 [ara] Arabic"));

        // Saving the same tracks again does not replace them without permission.
        let again = run_now(&ex);
        assert_eq!(again.status, OpStatus::Failed);
    }

    #[test]
    fn every_track_can_be_saved_alone_and_put_back() {
        let Some((src, out)) = fresh("demux") else { return };
        let d = media::inspect(&src);
        let all: Vec<usize> = d.streams.iter().map(|s| s.index).collect();
        let st = run_now(&plan_extract(&src, &d, &all, false, &out, false).unwrap());
        assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
        let exts: Vec<String> = st.outputs.iter().map(|p| p.extension().unwrap().to_string_lossy().to_string()).collect();
        assert_eq!(exts, vec!["mp4", "m4a", "m4a", "srt"]);
        // Put the separate files back together into an MP4.
        let mut inputs = Vec::new();
        let mut tracks = Vec::new();
        for (i, p) in st.outputs.iter().enumerate() {
            let d = media::inspect(p);
            tracks.extend(tracks_of(i, &d));
            inputs.push(Input { path: p.clone(), details: d, delay: 0.0 });
        }
        let j = MuxJob { inputs, tracks, attach: vec![], chapters: Chapters::Remove, container: Container::Mp4, output: out.join("rebuilt.mp4") };
        let st = run_now(&plan_mux(&j, false).unwrap());
        assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
        let (len, frames) = measure(&out.join("rebuilt.mp4"));
        assert!((len - 10.0).abs() < 0.1, "{len}");
        assert_eq!(frames, 250);
        let r = media::inspect(&out.join("rebuilt.mp4"));
        assert_eq!(r.count(Kind::Audio), 2);
        assert_eq!(r.streams.iter().find(|s| s.kind == Kind::Subtitle).map(|s| s.codec.as_str()), Some("mov_text"));
        assert!(decodes_cleanly(&out.join("rebuilt.mp4")));
    }

    #[test]
    fn split_points_follow_size_time_parts_and_chapters() {
        let d = Details { duration: 100.0, chapters: vec![Chapter { start: 0.0, end: 30.0, title: "a".into() }, Chapter { start: 30.0, end: 100.0, title: "b".into() }], ..Default::default() };
        let idx = PacketIndex {
            ends: vec![],
            open_gop: false,
            keyframes: (0..10).map(|i| i as f64 * 10.0).collect(),
            bytes_before_key: (0..10).map(|i| i * 1000).collect(),
            total_bytes: 10_000,
            frames: vec![],
        };
        assert_eq!(split_times(&SplitBy::Duration(30.0), &d, &idx), vec![30.0, 60.0, 90.0]);
        assert_eq!(split_times(&SplitBy::Parts(4), &d, &idx), vec![25.0, 50.0, 75.0]);
        assert_eq!(split_times(&SplitBy::Chapters, &d, &idx), vec![30.0]);
        assert_eq!(split_times(&SplitBy::Times(vec![70.0, 10.0, 70.1]), &d, &idx), vec![10.0, 70.0]);
        // 1000 bytes every 10 s; at most 3200 bytes (3072 after the margin) per part.
        assert_eq!(split_times(&SplitBy::Size(3200), &d, &idx), vec![30.0, 60.0, 90.0]);
        assert_eq!(split_times(&SplitBy::Size(20_000), &d, &idx), Vec::<f64>::new());
        // Times land on the next keyframe; two before the same one make one part.
        assert_eq!(land_on_keyframes(&[11.0, 13.0, 20.0, 95.0], &idx.keyframes), vec![20.0]);
        assert_eq!(land_on_keyframes(&[11.0, 13.0], &[]), vec![11.0, 13.0]);
    }

    #[test]
    fn files_are_split_and_joined_back() {
        let Some((src, out)) = fresh("split") else { return };
        let d = media::inspect(&src);
        let idx = media::scan_packets(&src, d.video().map(|v| v.index), d.start);
        for c in [Container::Mkv, Container::Mp4] {
            let times = split_times(&SplitBy::Parts(3), &d, &idx);
            assert_eq!(times.len(), 2);
            let (op, _notes) = plan_split(&src, &d, &times, &idx.keyframes, c, &out, false).unwrap();
            let st = run_now(&op);
            assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
            assert_eq!(st.outputs, split_outputs(&src, 3, c, &out));
            let lens: Vec<f64> = st.outputs.iter().map(|p| measure(p).0).collect();
            // Splits land on the keyframes after 3.33 s and 6.67 s: 4 s, 3 s, 3 s.
            assert!((lens[0] - 4.0).abs() < 0.1 && (lens[1] - 3.0).abs() < 0.1 && (lens[2] - 3.0).abs() < 0.1, "{c:?} {lens:?}");
            let frames: usize = st.outputs.iter().map(|p| measure(p).1).sum();
            assert_eq!(frames, 250, "no picture lost or doubled");
            // And joined back.
            let files: Vec<(PathBuf, Details)> = st.outputs.iter().map(|p| (p.clone(), media::inspect_for_join(p))).collect();
            assert!(join_problems(&files).is_empty(), "{:?}", join_problems(&files));
            let joined = out.join(format!("joined.{}", c.ext()));
            let (op, _) = plan_join(&files, c, &joined, false).unwrap();
            let st = run_now(&op);
            assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
            let (len, frames) = measure(&joined);
            assert!((len - 10.0).abs() < 0.2, "{c:?} joined lasts {len}");
            assert_eq!(frames, 250);
            assert!(decodes_cleanly(&joined));
            assert_eq!(media::inspect(&joined).count(Kind::Audio), 2);
        }
        // Splitting by size: parts stay under the limit.
        let limit = d.size / 3;
        let times = split_times(&SplitBy::Size(limit), &d, &idx);
        assert!(!times.is_empty());
        let (op, _) = plan_split(&src, &d, &times, &idx.keyframes, Container::Mkv, &out.join("by-size"), false).unwrap();
        let st = run_now(&op);
        assert_eq!(st.status, OpStatus::Done, "{:?}", st.log);
        for p in &st.outputs {
            let size = std::fs::metadata(p).unwrap().len();
            assert!(size <= limit, "{} is {} bytes, limit {}", p.display(), size, limit);
        }
    }

    #[test]
    fn files_that_do_not_match_are_not_joined_blindly() {
        let v = |w: u32, codec: &str| Details {
            streams: vec![
                Stream { index: 0, kind: Kind::Video, codec: codec.into(), width: w, height: 720, ..Default::default() },
                Stream { index: 1, kind: Kind::Audio, codec: "aac".into(), sample_rate: 48000, channels: 2, ..Default::default() },
            ],
            ..Default::default()
        };
        let files = vec![(PathBuf::from("a.mp4"), v(1280, "h264")), (PathBuf::from("b.mp4"), v(1920, "h264")), (PathBuf::from("c.mp4"), v(1280, "hevc"))];
        let p = join_problems(&files);
        assert_eq!(p.len(), 2, "{p:?}");
        assert!(p[0].contains("1920×720") && p[1].contains("hevc"));
    }
}
