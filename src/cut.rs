//! The Cut workspace's logic: the list of marked parts (segments) with undo,
//! and the FFmpeg steps that export them: lossless on keyframes, smart cut,
//! or re-encoded exactly with one of ReelForge's formats.

use crate::engine::{self, JobInput, JobSpec, MediaInfo};
use crate::media::{self, Container, Details, Fit, Kind, PacketIndex, EPS};
use crate::ops::{Finish, Op, Step};
use crate::profiles::Profile;
use std::path::{Path, PathBuf};

/// Shortest part that can be marked (one frame at 25 fps).
pub const MIN_LEN: f64 = 0.04;

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub name: String,
    /// Part of the export (unticked parts stay marked but are left out).
    pub include: bool,
}

impl Segment {
    pub fn new(start: f64, end: f64, name: &str) -> Self {
        Segment { start, end, name: name.to_string(), include: true }
    }
    pub fn len(&self) -> f64 {
        (self.end - self.start).max(0.0)
    }
}

type Snapshot = (Vec<Segment>, Option<usize>);

/// The marked parts, in export order, with undo and redo.
#[derive(Clone, Debug, Default)]
pub struct Segments {
    pub list: Vec<Segment>,
    pub selected: Option<usize>,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The part whose name is being typed: that is one step to undo, not one per letter.
    renaming: Option<usize>,
}

impl Segments {
    /// Remembers the list for undo (before a change made directly, such as dragging an edge).
    pub fn checkpoint(&mut self) {
        self.save();
    }

    fn save(&mut self) {
        self.undo.push((self.list.clone(), self.selected));
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.renaming = None;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo(&mut self) -> bool {
        self.renaming = None;
        match self.undo.pop() {
            Some(s) => {
                self.redo.push((std::mem::take(&mut self.list), self.selected));
                (self.list, self.selected) = s;
                true
            }
            None => false,
        }
    }
    pub fn redo(&mut self) -> bool {
        self.renaming = None;
        match self.redo.pop() {
            Some(s) => {
                self.undo.push((std::mem::take(&mut self.list), self.selected));
                (self.list, self.selected) = s;
                true
            }
            None => false,
        }
    }

    fn free_name(&self) -> String {
        let mut n = self.list.len() + 1;
        while self.list.iter().any(|s| s.name == format!("Part {}", n)) {
            n += 1;
        }
        format!("Part {}", n)
    }

    /// Marks a new part from `a` to `b` (either order) and selects it.
    pub fn add(&mut self, a: f64, b: f64, duration: f64) -> Option<usize> {
        let (mut s, mut e) = if a <= b { (a, b) } else { (b, a) };
        s = s.max(0.0);
        if duration > 0.0 {
            e = e.min(duration);
        }
        if e - s < MIN_LEN {
            return None;
        }
        self.save();
        let name = self.free_name();
        self.list.push(Segment::new(s, e, &name));
        self.selected = Some(self.list.len() - 1);
        self.selected
    }

    pub fn remove(&mut self, i: usize) {
        if i >= self.list.len() {
            return;
        }
        self.save();
        self.list.remove(i);
        self.selected = if self.list.is_empty() { None } else { Some(i.min(self.list.len() - 1)) };
    }

    /// Moves a part up (negative) or down in the export order.
    pub fn move_by(&mut self, i: usize, delta: i64) {
        let j = i as i64 + delta;
        if i >= self.list.len() || j < 0 || j as usize >= self.list.len() {
            return;
        }
        self.save();
        let s = self.list.remove(i);
        self.list.insert(j as usize, s);
        self.selected = Some(j as usize);
    }

    pub fn rename(&mut self, i: usize, name: &str) {
        if let Some(s) = self.list.get(i) {
            if s.name != name {
                if self.renaming != Some(i) {
                    self.save();
                    self.renaming = Some(i);
                }
                self.list[i].name = name.to_string();
            }
        }
    }

    pub fn toggle(&mut self, i: usize) {
        if i < self.list.len() {
            self.save();
            self.list[i].include = !self.list[i].include;
        }
    }

    /// Moves the start of a part; false when that would make it empty.
    pub fn set_start(&mut self, i: usize, t: f64) -> bool {
        match self.list.get(i) {
            Some(s) if t.max(0.0) < s.end - MIN_LEN + 1e-9 => {
                self.save();
                self.list[i].start = t.max(0.0);
                true
            }
            _ => false,
        }
    }

    pub fn set_end(&mut self, i: usize, t: f64, duration: f64) -> bool {
        let t = if duration > 0.0 { t.min(duration) } else { t };
        match self.list.get(i) {
            Some(s) if t > s.start + MIN_LEN - 1e-9 => {
                self.save();
                self.list[i].end = t;
                true
            }
            _ => false,
        }
    }

    /// The part under a moment (the selected one first).
    pub fn at(&self, t: f64) -> Option<usize> {
        if let Some(i) = self.selected {
            if let Some(s) = self.list.get(i) {
                if t >= s.start && t <= s.end {
                    return Some(i);
                }
            }
        }
        self.list.iter().position(|s| t >= s.start && t <= s.end)
    }

    /// Cuts the part under `t` in two.
    pub fn split_at(&mut self, t: f64) -> bool {
        let Some(i) = self.at(t) else { return false };
        let s = self.list[i].clone();
        if t - s.start < MIN_LEN || s.end - t < MIN_LEN {
            return false;
        }
        self.save();
        self.list[i].end = t;
        let mut second = s.clone();
        second.start = t;
        second.name = format!("{} (2)", s.name);
        self.list.insert(i + 1, second);
        self.selected = Some(i + 1);
        true
    }

    /// Replaces the marked parts with the parts between them ("cut these out").
    pub fn invert(&mut self, duration: f64) {
        let inv = complement(&self.list, duration);
        self.save();
        self.list = inv;
        self.selected = if self.list.is_empty() { None } else { Some(0) };
    }

    pub fn sort_by_time(&mut self) {
        self.save();
        self.list.sort_by(|a, b| a.start.total_cmp(&b.start));
        self.selected = None;
    }

    pub fn clear(&mut self) {
        if !self.list.is_empty() {
            self.save();
            self.list.clear();
            self.selected = None;
        }
    }

    /// Moves every start back to its keyframe, so a lossless export is exactly what is marked.
    pub fn snap_to_keyframes(&mut self, keys: &[f64]) {
        if keys.is_empty() {
            return;
        }
        self.save();
        for s in self.list.iter_mut() {
            if let Some(k) = media::key_at_or_before(keys, s.start) {
                s.start = k;
            }
        }
    }

    /// Starts with these parts, without anything to undo.
    pub fn begin_with(&mut self, list: Vec<Segment>) {
        *self = Segments { list, ..Default::default() };
        self.selected = if self.list.is_empty() { None } else { Some(0) };
    }

    /// Replaces everything at once (loading, tests).
    pub fn set(&mut self, list: Vec<Segment>) {
        self.save();
        self.list = list;
        self.selected = if self.list.is_empty() { None } else { Some(0) };
    }

    pub fn included(&self) -> Vec<Segment> {
        self.list.iter().filter(|s| s.include).cloned().collect()
    }
}

/// The parts of `0..duration` not covered by any included segment, in time order.
pub fn complement(segs: &[Segment], duration: f64) -> Vec<Segment> {
    let mut spans: Vec<(f64, f64)> = segs.iter().filter(|s| s.include).map(|s| (s.start, s.end)).collect();
    spans.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = Vec::new();
    let mut t = 0.0f64;
    for (s, e) in spans {
        if s - t >= MIN_LEN {
            out.push((t, s));
        }
        t = t.max(e);
    }
    if duration - t >= MIN_LEN {
        out.push((t, duration));
    }
    out.into_iter().enumerate().map(|(i, (s, e))| Segment::new(s, e, &format!("Kept {}", i + 1))).collect()
}

// ---------------------------------------------------------------- export

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CutMode {
    /// Stream copy: starts land on the keyframe at or before the mark.
    Keyframe,
    /// Re-encodes only from the mark to the next keyframe, copies the rest.
    Smart,
    /// Re-encodes the whole part with a ReelForge format: exact, slower.
    Exact,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Joining {
    /// All parts joined into one file.
    OneFile,
    /// One file per part.
    PerPart,
}

#[derive(Clone, Debug)]
pub struct ExportOptions {
    pub mode: CutMode,
    pub joining: Joining,
    /// Output container (`None`: the source's, or MKV when that cannot be written).
    pub container: Option<Container>,
    /// Sound files: write the parts as this file type ("mp3") instead of into a container.
    pub sound_ext: Option<String>,
    /// Stream indexes to keep.
    pub streams: Vec<usize>,
    pub out_dir: PathBuf,
    pub stem: String,
    pub replace: bool,
    /// One-file export: chapters named after the parts.
    pub chapters: bool,
}

/// The Exact mode's encoder: a ReelForge format and the graphics card to use.
#[derive(Clone, Debug)]
pub struct Encode {
    pub profile: Profile,
    pub info: MediaInfo,
    pub hw_encoder: Option<crate::gpu::HwEncoder>,
    pub hw_decode: Option<crate::gpu::Vendor>,
    pub threads: u32,
}

pub struct Source<'a> {
    pub path: &'a Path,
    pub details: &'a Details,
    pub index: &'a PacketIndex,
}

/// What will be written, for the confirm step and the job list.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub ops: Vec<Op>,
    pub outputs: Vec<PathBuf>,
    /// Things the person should know (tracks left out, starts moved…).
    pub notes: Vec<String>,
}

fn t4(v: f64) -> String {
    format!("{:.4}", v.max(0.0))
}

/// Times are compared this far before a picture's own time: files store
/// times rounded to the millisecond, pictures are at least 4 ms apart.
const SLACK: f64 = 0.002;

fn sv(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// A file name part without characters Windows refuses.
pub fn safe_name(s: &str) -> String {
    let t: String = s.chars().map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c }).collect();
    t.trim().trim_end_matches('.').chars().take(80).collect()
}

/// Where a lossless (keyframe) cut of a part starting at `t` really starts.
pub fn real_start(keys: &[f64], t: f64) -> f64 {
    if keys.is_empty() {
        return t;
    }
    media::key_at_or_before(keys, t).unwrap_or(0.0)
}

/// Where a copied part marked to end at `t` really ends: the picture can only
/// stop where no picture is left that needs a later one, so with B-frames the
/// end moves by a picture or two. Never at or before `from`.
pub fn real_end(ends: &[f64], from: f64, t: f64) -> f64 {
    ends.iter().copied().filter(|e| *e > from + EPS).min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs())).filter(|e| (e - t).abs() < 1.0).unwrap_or(t)
}

/// The `-ss` to give before `-i` for a copy that starts on keyframe `k`: well
/// before it, because FFmpeg lands on a different keyframe in every format.
/// What comes before `k` is dropped by [`only_between`].
fn seek_before(k: f64) -> f64 {
    let ss = k - 1.0;
    if ss < 0.05 {
        0.0
    } else {
        ss
    }
}

/// A bitstream filter that keeps only the packets shown from `a` up to `b`
/// (file times), for an input opened with `-ss ss`.
fn only_between(ss: f64, a: f64, b: Option<f64>) -> String {
    let mut drop = format!("lt(pts*tb\\,{:.4})", a - ss - SLACK);
    if let Some(b) = b {
        drop.push_str(&format!("+gte(pts*tb\\,{:.4})", b - ss - SLACK));
    }
    format!("noise=drop={}", drop)
}

/// Shown when parts of an open-GOP video are joined without re-encoding.
pub const OPEN_GOP_NOTE: &str =
    "This video's keyframes lean on the pictures before them (open GOP): where parts meet, a few pictures may look damaged. Use Re-encode, or one file per part, for a clean result";

/// File types a sound file can be cut in without changing the type.
pub fn sound_type(d: &Details, path: &Path) -> Option<String> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    let known = ["mp3", "m4a", "m4b", "aac", "flac", "wav", "ogg", "opus", "wma", "ac3", "eac3", "mp2", "mka"];
    (d.video().is_none() && d.count(Kind::Audio) == 1 && known.contains(&ext.as_str())).then_some(ext)
}

/// Encoder settings that match the source picture, for smart cut.
fn matching_encoder(v: &media::Stream) -> Option<Vec<String>> {
    let pix = if v.pix_fmt.is_empty() { "yuv420p".to_string() } else { v.pix_fmt.clone() };
    let mut a: Vec<String> = match v.codec.as_str() {
        "h264" => {
            let mut a = sv(&["-c:v", "libx264", "-preset", "medium", "-crf", "16"]);
            let prof = match v.profile.to_lowercase().as_str() {
                "baseline" | "constrained baseline" => Some("baseline"),
                "main" => Some("main"),
                "high" => Some("high"),
                "high 10" => Some("high10"),
                "high 4:2:2" => Some("high422"),
                "high 4:4:4 predictive" => Some("high444"),
                _ => None,
            };
            if let Some(p) = prof {
                a.extend(sv(&["-profile:v", p]));
            }
            a
        }
        "hevc" => sv(&["-c:v", "libx265", "-preset", "medium", "-crf", "16", "-x265-params", "log-level=error"]),
        _ => return None,
    };
    a.extend(sv(&["-pix_fmt", &pix, "-fps_mode", "passthrough"]));
    Some(a)
}

/// Whether smart cut can be used for this file's video.
pub fn smart_cut_possible(d: &Details, idx: &PacketIndex) -> bool {
    // With open GOPs the copied pictures refer to ones that were re-encoded.
    !idx.open_gop && d.video().map(|v| matching_encoder(v).is_some()).unwrap_or(false)
}

/// The picture's packets with their settings in front of every keyframe, so a
/// newly encoded piece and a copied one can follow each other.
pub fn in_band(codec: &str) -> String {
    format!("{}_mp4toannexb,dump_extra=freq=keyframe", codec)
}

fn container_for(src: &Path, opts: &ExportOptions) -> Container {
    opts.container.or_else(|| Container::from_path(src)).unwrap_or(Container::Mkv)
}

/// Stream maps and per-stream encoders for the kept streams. Returns the
/// arguments and notes about streams that cannot go into the container.
fn stream_args(d: &Details, keep: &[usize], c: Container, input: usize, notes: &mut Vec<String>) -> Vec<String> {
    let mut a = Vec::new();
    let mut out_i = 0;
    for s in d.streams.iter().filter(|s| keep.contains(&s.index)) {
        match media::fit(c, s) {
            Fit::No(why) => {
                notes.push(format!("{} track {} ({}) is left out: {}", s.kind.label(), s.index, s.codec_name(), why));
                continue;
            }
            Fit::Convert { encoder, note } => {
                a.extend(["-map".to_string(), format!("{}:{}", input, s.index), format!("-c:{}", out_i), encoder.to_string()]);
                notes.push(format!("{} track {}: {}", s.kind.label(), s.index, note));
            }
            Fit::Copy => {
                a.extend(["-map".to_string(), format!("{}:{}", input, s.index), format!("-c:{}", out_i), "copy".to_string()]);
            }
        }
        // MP4 keeps a track's name as its handler name.
        if matches!(c, Container::Mp4 | Container::Mov) && !s.title.is_empty() {
            a.extend([format!("-metadata:s:{}", out_i), format!("handler_name={}", s.title)]);
        }
        out_i += 1;
    }
    a
}

/// How a sound file's own track is written. FLAC keeps its total length in the
/// header, which a plain copy would leave wrong, and PCM comes in big blocks;
/// writing them anew is just as lossless and cuts to the sample.
fn sound_encoder(d: &Details) -> String {
    match d.streams.iter().find(|s| s.kind == Kind::Audio).map(|s| s.codec.as_str()) {
        Some(c) if c == "flac" || (c.starts_with("pcm_") && !c.contains("bluray") && !c.contains("dvd")) => c.to_string(),
        _ => "copy".into(),
    }
}

fn container_tail(c: Container) -> Vec<String> {
    match c {
        Container::Mp4 | Container::Mov => sv(&["-movflags", "+faststart"]),
        _ => vec![],
    }
}

/// Drops the options ReelForge's converter adds that the job runner adds itself.
fn strip_runner_args(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "-hide_banner" | "-nostdin" | "-y" | "-nostats" => {}
            "-progress" => i += 1,
            _ => out.push(args[i].clone()),
        }
        i += 1;
    }
    out
}

/// The steps that write one part to `{work}/<name>`. Returns the steps and
/// the length the part will really have.
#[allow(clippy::too_many_arguments)]
fn part_steps(
    src: &Source,
    seg: &Segment,
    n: usize,
    opts: &ExportOptions,
    enc: Option<&Encode>,
    c: Container,
    name: &str,
    in_pieces: bool,
    notes: &mut Vec<String>,
) -> Result<(Vec<Step>, f64), String> {
    let d = src.details;
    let path = src.path.to_string_lossy().to_string();
    let to_end = seg.end >= d.duration - EPS || d.duration <= 0.0;
    let mut steps = Vec::new();
    match opts.mode {
        CutMode::Exact => {
            let e = enc.ok_or("No format chosen for re-encoding")?;
            let mut info = e.info.clone();
            info.duration = d.duration;
            let edits = engine::Edits { trim_start: seg.start, trim_end: if to_end { 0.0 } else { seg.end }, ..Default::default() };
            let spec = JobSpec {
                inputs: vec![JobInput { path: src.path.to_path_buf(), info, edits, audio_track: 0, subtitle: engine::SubChoice::None, forced_only: false, sub_size: 0 }],
                profile: e.profile.clone(),
                output: PathBuf::from(format!("{{work}}/{}", name)),
                hw_encoder: e.hw_encoder.clone(),
                hw_decode: e.hw_decode,
                threads: e.threads,
                split_minutes: 0.0,
            };
            let gpu = e.hw_encoder.is_some() || e.hw_decode.is_some();
            let args = strip_runner_args(engine::build_args(&spec, gpu, None));
            let fallback = if gpu { Some(strip_runner_args(engine::build_args(&spec, false, None))) } else { None };
            steps.push(Step { label: format!("Part {}: re-encoding", n), args, fallback, duration: seg.len(), ..Default::default() });
            Ok((steps, seg.len()))
        }
        CutMode::Keyframe | CutMode::Smart => {
            let keys = &src.index.keyframes[..];
            let has_picture = d.video().map(|v| opts.streams.contains(&v.index)).unwrap_or(false);
            let k0 = if keys.is_empty() { seg.start } else { real_start(keys, seg.start) };
            let on_key = keys.is_empty() || (seg.start - k0).abs() < EPS * 2.0 || seg.start <= EPS;
            let smart = opts.mode == CutMode::Smart && has_picture && !keys.is_empty() && (!on_key || in_pieces);
            if !smart {
                // Lossless: one stream copy from the keyframe.
                let mut a: Vec<String> = Vec::new();
                let end = if to_end {
                    None
                } else if has_picture {
                    Some(real_end(&src.index.ends, k0, seg.end))
                } else {
                    Some(seg.end)
                };
                let ss = seek_before(k0);
                if ss > EPS {
                    a.extend(["-ss".into(), t4(ss)]);
                }
                if let Some(e) = end {
                    a.extend(["-to".into(), t4(e)]);
                }
                a.extend(["-i".into(), path.clone()]);
                if opts.sound_ext.is_some() {
                    let s = d.streams.iter().find(|s| s.kind == Kind::Audio && opts.streams.contains(&s.index)).ok_or("Keep a sound track")?;
                    a.extend(["-map".into(), format!("0:{}", s.index), "-c:a".into(), sound_encoder(d)]);
                    if sound_encoder(d) == "copy" {
                        a.extend(["-bsf:0".into(), only_between(ss, k0, end)]);
                    } else if ss > 0.0 {
                        a.extend(["-ss".into(), t4(k0 - ss)]);
                    }
                } else {
                    a.extend(stream_args(d, &opts.streams, c, 0, notes));
                    if k0 > EPS {
                        for i in 0..a.iter().filter(|x| *x == "-map").count() {
                            a.extend([format!("-bsf:{}", i), only_between(ss, k0, end)]);
                        }
                    }
                    a.extend(container_tail(c));
                }
                a.extend(sv(&["-map_metadata", "0", "-map_chapters", "-1", "-avoid_negative_ts", "make_zero"]));
                a.push(format!("{{work}}/{}", name));
                let real_len = end.unwrap_or(d.duration) - k0;
                steps.push(Step { label: format!("Part {}: copying", n), args: a, duration: real_len, ..Default::default() });
                return Ok((steps, real_len));
            }
            // Smart cut: re-encode the picture from the mark to the next keyframe,
            // copy the rest, and cut the other tracks exactly.
            let v = d.video().ok_or("Smart cut needs a video track")?;
            let enc_args = matching_encoder(v).ok_or("Smart cut works with H.264 and HEVC video only")?;
            // The first keyframe from the mark on, and where the copy after it ends.
            let tail = if on_key { Some(k0) } else { media::key_after(keys, seg.start) }.filter(|k| *k < seg.end - EPS).and_then(|k| {
                let e = if to_end { d.duration } else { real_end(&src.index.ends, seg.start, seg.end) };
                (e > k + EPS).then_some((k, e))
            });
            // Without one the whole part is re-encoded.
            let (head_end, end) = tail.unwrap_or((seg.end, seg.end));
            let mut list = String::new();
            if !on_key || tail.is_none() {
                // Decoded from the keyframe before the mark (read from well ahead of
                // it) and trimmed to the picture.
                let ss = seek_before(k0);
                let mut a = vec!["-noautorotate".to_string(), "-copyts".into()];
                if ss > 0.0 {
                    a.extend(["-ss".into(), t4(ss)]);
                }
                let mut trim = format!("trim=start={:.4}", d.start + seg.start - SLACK);
                if !(tail.is_none() && to_end) {
                    a.extend(["-to".into(), t4(head_end + 0.5)]);
                    trim.push_str(&format!(":end={:.4}", d.start + head_end - SLACK));
                }
                a.extend(["-i".into(), path.clone(), "-map".into(), format!("0:{}", v.index), "-an".into(), "-sn".into(), "-dn".into()]);
                a.extend(["-vf".into(), format!("{},setpts=PTS-STARTPTS", trim)]);
                a.extend(enc_args);
                a.extend(["-bsf:v".into(), in_band(&v.codec), format!("{{work}}/p{}_head.mkv", n)]);
                steps.push(Step { label: format!("Part {}: re-encoding up to the first keyframe", n), args: a, duration: head_end - seg.start, ..Default::default() });
                list.push_str(&format!("file '{{work}}/p{}_head.mkv'\nduration {:.6}\n", n, head_end - seg.start));
            }
            if let Some((k, e)) = tail {
                let ss = seek_before(k);
                // `-copyts`: with the picture alone, FFmpeg would count some files
                // (.ts) from the picture's start instead of the file's.
                let mut a = vec!["-copyts".to_string()];
                if ss > 0.0 {
                    a.extend(["-ss".to_string(), t4(ss)]);
                }
                if !to_end {
                    a.extend(["-to".into(), t4(e)]);
                }
                a.extend(["-i".into(), path.clone(), "-map".into(), format!("0:{}", v.index), "-c".into(), "copy".into()]);
                a.extend(["-bsf:v".into(), format!("{},{}", only_between(-d.start, k, (!to_end).then_some(e)), in_band(&v.codec))]);
                a.extend(["-avoid_negative_ts".into(), "make_zero".into(), format!("{{work}}/p{}_tail.mkv", n)]);
                steps.push(Step { label: format!("Part {}: copying the rest of the picture", n), args: a, duration: e - k, ..Default::default() });
                list.push_str(&format!("file '{{work}}/p{}_tail.mkv'\n", n));
            }
            let vid = format!("p{}_video.mkv", n);
            steps.push(Step {
                label: format!("Part {}: joining the picture", n),
                args: vec![
                    "-f".into(),
                    "concat".into(),
                    "-safe".into(),
                    "0".into(),
                    "-i".into(),
                    format!("{{work}}/p{}_list.txt", n),
                    "-map".into(),
                    "0:v".into(),
                    "-c".into(),
                    "copy".into(),
                    format!("{{work}}/{}", vid),
                ],
                duration: 0.05,
                files: vec![(format!("p{}_list.txt", n), list)],
                ..Default::default()
            });
            // Every other kept track, cut exactly at the marks.
            let others: Vec<&media::Stream> = d.streams.iter().filter(|s| opts.streams.contains(&s.index) && s.index != v.index && matches!(s.kind, Kind::Audio | Kind::Subtitle)).collect();
            for s in d.streams.iter().filter(|s| opts.streams.contains(&s.index) && s.index != v.index && !matches!(s.kind, Kind::Audio | Kind::Subtitle)) {
                notes.push(format!("{} track {} is left out by smart cut", s.kind.label(), s.index));
            }
            // `-copyts`: sound or subtitles that begin a little (or much) after the
            // mark keep their distance instead of being moved to the very start.
            let mut final_args: Vec<String> = vec!["-copyts".into()];
            if v.rotation != 0 {
                final_args.extend(["-display_rotation".into(), v.rotation.to_string()]);
            }
            final_args.extend(["-i".into(), format!("{{work}}/{}", vid)]);
            if !others.is_empty() {
                // As above: the file's own times, and only what lies between the marks.
                let ss = seek_before(seg.start);
                let mut a = vec!["-copyts".to_string()];
                if ss > 0.0 {
                    a.extend(["-ss".into(), t4(ss)]);
                }
                if !to_end {
                    a.extend(["-to".into(), t4(end)]);
                }
                a.extend(["-i".into(), path.clone()]);
                for s in &others {
                    a.extend(["-map".into(), format!("0:{}", s.index)]);
                }
                a.extend(sv(&["-c", "copy"]));
                a.extend(["-bsf".into(), only_between(-d.start, seg.start, (!to_end).then_some(end))]);
                a.push(format!("{{work}}/p{}_tracks.mkv", n));
                steps.push(Step { label: format!("Part {}: cutting sound and subtitles", n), args: a, duration: seg.len(), ..Default::default() });
                final_args.extend(["-itsoffset".into(), format!("{:.4}", -(d.start + seg.start)), "-i".into(), format!("{{work}}/p{}_tracks.mkv", n)]);
            }
            // The source once more, only for its titles and languages.
            let meta_in = if others.is_empty() { 1 } else { 2 };
            final_args.extend(["-i".into(), path.clone()]);
            let mut out_i = 0;
            let mut other_i = 0;
            for s in d.streams.iter().filter(|s| opts.streams.contains(&s.index)) {
                let (input, spec) = if s.index == v.index {
                    (0, "0:v:0".to_string())
                } else if others.iter().any(|o| o.index == s.index) {
                    other_i += 1;
                    (1, format!("1:{}", other_i - 1))
                } else {
                    continue;
                };
                let _ = input;
                match media::fit(c, s) {
                    Fit::No(why) => {
                        notes.push(format!("{} track {} ({}) is left out: {}", s.kind.label(), s.index, s.codec_name(), why));
                        continue;
                    }
                    Fit::Convert { encoder, .. } => final_args.extend(["-map".into(), spec, format!("-c:{}", out_i), encoder.into()]),
                    Fit::Copy => final_args.extend(["-map".into(), spec, format!("-c:{}", out_i), "copy".into()]),
                }
                final_args.extend([format!("-map_metadata:s:{}", out_i), format!("{}:s:{}", meta_in, s.index)]);
                out_i += 1;
            }
            final_args.extend(["-map_metadata".into(), format!("{}", meta_in), "-map_chapters".into(), "-1".into()]);
            final_args.extend(container_tail(c));
            final_args.push(format!("{{work}}/{}", name));
            steps.push(Step { label: format!("Part {}: putting it together", n), args: final_args, duration: 0.05, ..Default::default() });
            Ok((steps, end - seg.start))
        }
    }
}

/// Plans the export of `segs` (already in export order).
pub fn plan_export(src: &Source, segs: &[Segment], opts: &ExportOptions, enc: Option<&Encode>) -> Result<Plan, String> {
    if segs.is_empty() {
        return Err("Mark at least one part first (I and O keys)".into());
    }
    if opts.mode != CutMode::Exact && opts.streams.is_empty() {
        return Err("Keep at least one track".into());
    }
    let (c, ext) = match (opts.mode, enc) {
        (CutMode::Exact, Some(e)) => (Container::from_path(Path::new(&format!("x.{}", e.profile.ext))).unwrap_or(Container::Mkv), e.profile.ext.clone()),
        (CutMode::Exact, None) => return Err("No format chosen for re-encoding".into()),
        _ => {
            let c = container_for(src.path, opts);
            (c, opts.sound_ext.clone().unwrap_or_else(|| c.ext().to_string()))
        }
    };
    if opts.mode == CutMode::Smart && src.index.open_gop {
        return Err("Smart cut does not work with this video: its keyframes lean on the pictures before them (open GOP). Use Lossless or Re-encode.".into());
    }
    if opts.mode == CutMode::Smart && !smart_cut_possible(src.details, src.index) {
        return Err("Smart cut works with H.264 and HEVC video only. Use Lossless or Re-encode.".into());
    }
    let mut notes = Vec::new();
    let mut plan = Plan::default();
    let stem = safe_name(&opts.stem);
    // Joined parts must be made alike when some are partly re-encoded.
    let in_pieces = opts.joining == Joining::OneFile && segs.len() > 1;
    let mut steps = Vec::new();
    let mut finals: Vec<(String, PathBuf)> = Vec::new();
    let mut real: Vec<(f64, String)> = Vec::new();
    for (i, seg) in segs.iter().enumerate() {
        let n = i + 1;
        let name = format!("part{:03}.{}", n, ext);
        let (s, len) = part_steps(src, seg, n, opts, enc, c, &name, in_pieces, &mut notes)?;
        steps.extend(s);
        real.push((len, seg.name.clone()));
        if opts.joining == Joining::PerPart {
            let label = if seg.name.is_empty() { String::new() } else { format!(" {}", safe_name(&seg.name)) };
            finals.push((name, opts.out_dir.join(format!("{} - {:02}{}.{}", stem, n, label, ext))));
        }
        if opts.mode == CutMode::Keyframe && !src.index.keyframes.is_empty() {
            let k = real_start(&src.index.keyframes, seg.start);
            if seg.start - k > EPS * 2.0 {
                notes.push(format!("{} starts {:.2} s early, on the keyframe at {}", seg.name, seg.start - k, fmt_precise(k)));
            }
        }
    }
    if in_pieces && opts.mode != CutMode::Exact && src.index.open_gop {
        notes.push(OPEN_GOP_NOTE.into());
    }
    if opts.joining == Joining::OneFile {
        if segs.len() == 1 {
            finals.push(("part001.".to_string() + &ext, opts.out_dir.join(format!("{} (cut).{}", stem, ext))));
        } else {
            // Each part's real length, so the parts follow each other without gaps.
            let list: String = real.iter().enumerate().map(|(i, (len, _))| format!("file '{{work}}/part{:03}.{}'\nduration {:.6}\n", i + 1, ext, len)).collect();
            let mut a = sv(&["-f", "concat", "-safe", "0", "-i", "{work}/list.txt"]);
            let mut files = vec![("list.txt".to_string(), list)];
            let chapters = opts.chapters && opts.sound_ext.as_ref().map(|e| matches!(e.as_str(), "m4a" | "m4b" | "mka")).unwrap_or(c.chapters());
            if chapters {
                let mut t = 0.0;
                let ch: Vec<media::Chapter> = real
                    .iter()
                    .map(|(len, name)| {
                        let c = media::Chapter { start: t, end: t + len, title: name.clone() };
                        t += len;
                        c
                    })
                    .collect();
                files.push(("chapters.txt".into(), media::ffmetadata(&ch)));
                a.extend(sv(&["-i", "{work}/chapters.txt", "-map_chapters", "1"]));
            }
            let how = if opts.sound_ext.is_some() { sound_encoder(src.details) } else { "copy".into() };
            a.extend(sv(&["-map", "0", "-c", &how]));
            if opts.sound_ext.is_none() {
                a.extend(container_tail(c));
            }
            a.push(format!("{{work}}/joined.{}", ext));
            steps.push(Step { label: "Joining the parts".into(), args: a, duration: real.iter().map(|r| r.0).sum::<f64>() * 0.05, files, ..Default::default() });
            finals.push((format!("joined.{}", ext), opts.out_dir.join(format!("{} (cut).{}", stem, ext))));
        }
    }
    notes.dedup();
    plan.outputs = finals.iter().map(|(_, p)| p.clone()).collect();
    let title = if opts.joining == Joining::OneFile { format!("Cut {} part(s) into one file", segs.len()) } else { format!("Cut {} part(s) into separate files", segs.len()) };
    plan.ops.push(Op { title, steps, finish: Finish::Files(finals), out_dir: opts.out_dir.clone(), replace: opts.replace });
    plan.notes = notes;
    Ok(plan)
}

/// "01:02:03.456" (always with milliseconds).
pub fn fmt_precise(t: f64) -> String {
    let ms = (t.max(0.0) * 1000.0).round() as u64;
    let (h, m, s, f) = (ms / 3_600_000, (ms / 60_000) % 60, (ms / 1000) % 60, ms % 1000);
    if h > 0 {
        format!("{}:{:02}:{:02}.{:03}", h, m, s, f)
    } else {
        format!("{:02}:{:02}.{:03}", m, s, f)
    }
}

/// Folder for test files: `REELFORGE_TEST_DIR` when set, else the system temp folder.
#[cfg(test)]
pub fn test_dir(name: &str) -> PathBuf {
    let base = std::env::var_os("REELFORGE_TEST_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("reelforge-tests"));
    base.join(name)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::ops::{run_now, OpStatus};

    fn seg(s: f64, e: f64) -> Segment {
        Segment::new(s, e, "x")
    }

    #[test]
    fn parts_are_added_edited_and_undone() {
        let mut s = Segments::default();
        assert_eq!(s.add(5.0, 2.0, 60.0), Some(0), "either order");
        assert_eq!((s.list[0].start, s.list[0].end, s.list[0].name.as_str()), (2.0, 5.0, "Part 1"));
        assert_eq!(s.add(10.0, 10.01, 60.0), None, "too short");
        s.add(50.0, 99.0, 60.0);
        assert_eq!(s.list[1].end, 60.0, "kept inside the file");
        s.add(20.0, 30.0, 60.0);
        assert_eq!(s.selected, Some(2));
        s.move_by(2, -2);
        assert_eq!(s.list[0].start, 20.0);
        assert_eq!(s.selected, Some(0));
        s.move_by(0, -1);
        assert_eq!(s.list[0].start, 20.0, "cannot move past the top");
        s.rename(0, "Intro");
        assert_eq!(s.list[0].name, "Intro");
        assert!(!s.set_start(0, 30.0), "start cannot pass the end");
        assert!(s.set_start(0, 21.0));
        assert!(s.set_end(0, 70.0, 60.0));
        assert_eq!(s.list[0].end, 60.0);
        s.toggle(1);
        assert_eq!(s.included().len(), 2);
        assert!(s.split_at(40.0));
        assert_eq!(s.list.len(), 4);
        assert_eq!((s.list[0].end, s.list[1].start, s.list[1].name.as_str()), (40.0, 40.0, "Intro (2)"));
        assert!(!s.split_at(40.01), "too close to the edge");
        s.remove(1);
        assert_eq!(s.list.len(), 3);
        assert!(s.undo());
        assert_eq!(s.list.len(), 4);
        assert!(s.redo());
        assert_eq!(s.list.len(), 3);
        while s.undo() {}
        assert!(s.list.is_empty());
        assert!(!s.can_undo() && s.can_redo());
        // Typing a name is one step.
        let mut s = Segments::default();
        s.add(0.0, 1.0, 9.0);
        for n in ["I", "In", "Int", "Intro"] {
            s.rename(0, n);
        }
        assert!(s.undo());
        assert_eq!(s.list[0].name, "Part 1");
        assert!(s.redo());
        assert_eq!(s.list[0].name, "Intro");
        // New names never repeat.
        let mut s = Segments::default();
        s.add(0.0, 1.0, 9.0);
        s.add(1.0, 2.0, 9.0);
        s.remove(0);
        s.add(3.0, 4.0, 9.0);
        assert_eq!(s.list.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), vec!["Part 2", "Part 3"]);
    }

    #[test]
    fn inverting_keeps_what_is_between() {
        let segs = vec![seg(10.0, 20.0), seg(15.0, 30.0), seg(50.0, 60.0)];
        let inv = complement(&segs, 60.0);
        assert_eq!(inv.iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(0.0, 10.0), (30.0, 50.0)]);
        assert_eq!(complement(&[], 5.0).len(), 1);
        let mut s = Segments::default();
        s.set(vec![seg(0.0, 5.0), seg(8.0, 9.0)]);
        s.invert(10.0);
        assert_eq!(s.list.iter().map(|s| (s.start, s.end)).collect::<Vec<_>>(), vec![(5.0, 8.0), (9.0, 10.0)]);
        s.undo();
        assert_eq!(s.list.len(), 2);
        s.sort_by_time();
        s.snap_to_keyframes(&[0.0, 2.0, 4.0, 6.0, 8.0]);
        assert_eq!(s.list[1].start, 8.0);
        s.set(vec![seg(5.0, 9.0)]);
        s.snap_to_keyframes(&[0.0, 2.0, 4.0, 6.0, 8.0]);
        assert_eq!(s.list[0].start, 4.0);
    }

    #[test]
    fn where_a_lossless_cut_lands() {
        let k = [0.0, 1.0, 2.0, 3.0];
        assert_eq!(real_start(&k, 2.4), 2.0);
        assert_eq!(real_start(&k, 2.0), 2.0);
        assert_eq!(real_start(&[], 2.4), 2.4, "audio files cut anywhere");
        // B-frames: a copy can stop only between groups of pictures.
        let ends = [0.12, 0.24, 0.36, 9.0];
        assert_eq!(real_end(&ends, 0.0, 0.2), 0.24);
        assert_eq!(real_end(&ends, 0.24, 0.2), 0.36, "never empty");
        assert_eq!(real_end(&ends, 0.0, 5.0), 5.0, "nothing near: as marked");
        assert_eq!(real_end(&[], 0.0, 5.0), 5.0);
        assert_eq!(only_between(1.0, 2.0, Some(3.0)), r"noise=drop=lt(pts*tb\,0.9980)+gte(pts*tb\,1.9980)");
        assert_eq!(fmt_precise(3723.4567), "1:02:03.457");
        assert_eq!(fmt_precise(5.5), "00:05.500");
        assert_eq!(safe_name("a/b:c?. "), "a_b_c_");
    }

    // ------------------------------------------------------------ with real files

    /// Writes a 10 s test film: 25 fps H.264 with a keyframe every second and
    /// B-frames, two audio tracks (eng, kur), one subtitle track and chapters.
    pub fn sample(dir: &Path, name: &str) -> Option<PathBuf> {
        let ff = engine::ffmpeg_path()?;
        std::fs::create_dir_all(dir).ok()?;
        let out = dir.join(name);
        if out.is_file() {
            return Some(out);
        }
        let srt = dir.join("sample.srt");
        std::fs::write(&srt, "1\n00:00:01,000 --> 00:00:03,000\nHello\n\n2\n00:00:05,000 --> 00:00:07,000\nWorld\n").ok()?;
        let ch = dir.join("sample-chapters.txt");
        std::fs::write(&ch, ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=4000\ntitle=Intro\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=4000\nEND=10000\ntitle=Main\n").ok()?;
        let st = engine::hidden_command(ff)
            .args([
                "-hide_banner",
                "-loglevel",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=size=320x240:rate=25:duration=10",
                "-f",
                "lavfi",
                "-i",
                "sine=f=440:d=10",
                "-f",
                "lavfi",
                "-i",
                "sine=f=880:d=10",
                "-i",
            ])
            .arg(&srt)
            .arg("-i")
            .arg(&ch)
            .args([
                "-map",
                "0:v",
                "-map",
                "1:a",
                "-map",
                "2:a",
                "-map",
                "3:s",
                "-map_chapters",
                "4",
                "-c:v",
                "libx264",
                "-g",
                "25",
                "-keyint_min",
                "25",
                "-sc_threshold",
                "0",
                "-bf",
                "2",
                "-pix_fmt",
                "yuv420p",
            ])
            .args(["-c:a", "aac", "-c:s", "srt", "-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "language=kur", "-metadata:s:a:1", "title=Commentary", "-metadata:s:s:0", "language=eng"])
            .arg(&out)
            .status()
            .ok()?;
        if st.success() {
            Some(out)
        } else {
            None
        }
    }

    /// Duration of a file and its number of video frames (decoded, so a broken file shows).
    pub fn measure(p: &Path) -> (f64, usize) {
        let d = media::inspect(p);
        let fp = engine::ffprobe_path().unwrap();
        let o = engine::hidden_command(fp).args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"]).arg(p).output().unwrap();
        let n = String::from_utf8_lossy(&o.stdout).trim().parse().unwrap_or(0);
        (d.duration, n)
    }

    /// Decodes the whole file; true when FFmpeg reports no error.
    pub fn decodes_cleanly(p: &Path) -> bool {
        let ff = engine::ffmpeg_path().unwrap();
        let o = engine::hidden_command(ff).args(["-v", "error", "-i"]).arg(p).args(["-fps_mode", "passthrough", "-f", "null", "-"]).output().unwrap();
        o.status.success() && o.stderr.is_empty()
    }

    fn setup(name: &str) -> Option<(PathBuf, PathBuf, Details, media::PacketIndex)> {
        let base = test_dir("cut");
        let src = sample(&base, "sample.mkv")?;
        let out = base.join(name);
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).ok()?;
        let d = media::inspect(&src);
        let idx = media::scan_packets(&src, d.video().map(|v| v.index), d.start);
        Some((src, out, d, idx))
    }

    fn opts(out: &Path, d: &Details, mode: CutMode, joining: Joining, c: Option<Container>) -> ExportOptions {
        ExportOptions {
            mode,
            joining,
            container: c,
            sound_ext: None,
            streams: d.streams.iter().map(|s| s.index).collect(),
            out_dir: out.to_path_buf(),
            stem: "sample".into(),
            replace: false,
            chapters: true,
        }
    }

    #[test]
    fn lossless_cuts_land_on_keyframes() {
        let Some((src, out, d, idx)) = setup("keyframe") else { return };
        assert_eq!(idx.keyframes.len(), 10);
        let source = Source { path: &src, details: &d, index: &idx };
        for c in [Container::Mkv, Container::Mp4] {
            let o = opts(&out, &d, CutMode::Keyframe, Joining::PerPart, Some(c));
            // 2.4 → 5.0 really starts on the keyframe at 2.0; 6.0 → end starts exactly.
            let plan = plan_export(&source, &[Segment::new(2.4, 5.0, "a"), Segment::new(6.0, 10.0, "b")], &o, None).unwrap();
            assert!(plan.notes.iter().any(|n| n.contains("0.40 s early")), "{:?}", plan.notes);
            if c == Container::Mp4 {
                assert!(plan.notes.iter().any(|n| n.contains("MP4 text")), "SRT becomes MP4 text: {:?}", plan.notes);
            }
            let st = run_now(&plan.ops[0]);
            assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
            assert_eq!(st.outputs.len(), 2);
            let (len, frames) = measure(&st.outputs[0]);
            assert!((len - 3.0).abs() < 0.2, "{c:?} part 1 lasts {len}");
            assert_eq!(frames, 75, "{c:?} part 1: 2.0 to 5.0 s");
            let (len, frames) = measure(&st.outputs[1]);
            assert!((len - 4.0).abs() < 0.2, "{c:?} part 2 lasts {len}");
            assert_eq!(frames, 100, "{c:?} part 2: 6.0 s to the end");
            let tracks = media::inspect(&st.outputs[0]);
            assert_eq!(tracks.count(Kind::Audio), 2);
            assert_eq!(tracks.count(Kind::Subtitle), 1);
            assert_eq!(tracks.streams.iter().find(|s| s.kind == Kind::Audio && s.lang == "kur").map(|s| s.title.as_str()), Some("Commentary"));
            assert!(decodes_cleanly(&st.outputs[0]));
        }
        // Nothing but the parts is left in the folder.
        let names: Vec<String> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
        assert_eq!(names.len(), 4, "{names:?}");
        assert!(names.contains(&"sample - 01 a.mkv".to_string()));
    }

    #[test]
    fn parts_join_into_one_file_with_chapters() {
        let Some((src, out, d, idx)) = setup("joined") else { return };
        let source = Source { path: &src, details: &d, index: &idx };
        let mut o = opts(&out, &d, CutMode::Keyframe, Joining::OneFile, None);
        o.streams.retain(|i| *i != 2); // leave out the second audio track
        let plan = plan_export(&source, &[Segment::new(1.0, 3.0, "First"), Segment::new(7.0, 9.0, "Second")], &o, None).unwrap();
        assert_eq!(plan.outputs, vec![out.join("sample (cut).mkv")]);
        let st = run_now(&plan.ops[0]);
        assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
        let (len, frames) = measure(&st.outputs[0]);
        assert!((len - 4.0).abs() < 0.2, "joined lasts {len}");
        assert_eq!(frames, 100, "two parts of 50 pictures");
        let det = media::inspect(&st.outputs[0]);
        assert_eq!(det.count(Kind::Audio), 1);
        assert_eq!(det.chapters.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), vec!["First", "Second"]);
        assert!(decodes_cleanly(&st.outputs[0]));
    }

    #[test]
    fn smart_cut_is_frame_exact() {
        let Some((src, out, d, idx)) = setup("smart") else { return };
        let source = Source { path: &src, details: &d, index: &idx };
        assert!(smart_cut_possible(&d, &idx));
        for c in [Container::Mkv, Container::Mp4] {
            let o = opts(&out, &d, CutMode::Smart, Joining::PerPart, Some(c));
            // Starts between keyframes, one inside a single GOP, one on a keyframe.
            let segs = [Segment::new(2.4, 5.0, "a"), Segment::new(6.2, 6.8, "b"), Segment::new(8.0, 10.0, "c")];
            let plan = plan_export(&source, &segs, &o, None).unwrap();
            let st = run_now(&plan.ops[0]);
            assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
            let expect = [(2.6, 65usize), (0.6, 15), (2.0, 50)];
            for (p, (want, want_frames)) in st.outputs.iter().zip(expect) {
                let (len, frames) = measure(p);
                assert!((len - want).abs() < 0.15, "{c:?} {} lasts {len}, wanted {want}", p.display());
                assert_eq!(frames, want_frames, "{c:?} {} has {frames} frames", p.display());
                assert!(decodes_cleanly(p), "{} decodes without errors", p.display());
                let det = media::inspect(p);
                assert_eq!(det.count(Kind::Audio), 2);
                let a = det.streams.iter().find(|s| s.kind == Kind::Audio).unwrap();
                assert_eq!(a.lang, "eng", "track languages are kept");
            }
            for p in &st.outputs {
                let _ = std::fs::remove_file(p);
            }
        }
        // VP9 has no smart cut.
        let mut d2 = d.clone();
        d2.streams[0].codec = "vp9".into();
        let s2 = Source { path: &src, details: &d2, index: &idx };
        assert!(plan_export(&s2, &[Segment::new(2.4, 5.0, "a")], &opts(&out, &d2, CutMode::Smart, Joining::OneFile, None), None).is_err());
    }

    #[test]
    fn exact_cut_reencodes_with_a_reelforge_format() {
        let Some((src, out, d, idx)) = setup("exact") else { return };
        let source = Source { path: &src, details: &d, index: &idx };
        let profile = crate::profiles::library().into_iter().find(|p| p.ext == "mp4" && p.vcodec == crate::profiles::VCodec::H264).unwrap();
        let enc = Encode { profile, info: engine::probe(&src), hw_encoder: None, hw_decode: None, threads: 0 };
        let o = opts(&out, &d, CutMode::Exact, Joining::OneFile, None);
        let plan = plan_export(&source, &[Segment::new(1.3, 2.5, "a"), Segment::new(4.2, 5.0, "b")], &o, Some(&enc)).unwrap();
        assert_eq!(plan.outputs[0].extension().unwrap(), "mp4");
        let st = run_now(&plan.ops[0]);
        assert_eq!(st.status, OpStatus::Done, "{:?} {:?}", st.error, st.log);
        let (len, frames) = measure(&st.outputs[0]);
        assert!((len - 2.0).abs() < 0.15, "lasts {len}");
        assert!((49..=52).contains(&frames), "{frames} frames");
    }
}
