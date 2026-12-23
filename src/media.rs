//! Everything the Cut and Tracks workspaces need to know about a file: every
//! stream with its flags, the chapters, where the keyframes are, and which
//! container can hold which codec.

use crate::engine::{ffprobe_path, hidden_command};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Kind {
    #[default]
    Video,
    Audio,
    Subtitle,
    Attachment,
    Data,
}

impl Kind {
    pub fn icon(self) -> &'static str {
        match self {
            Kind::Video => "🎞",
            Kind::Audio => "🔊",
            Kind::Subtitle => "💬",
            Kind::Attachment => "📎",
            Kind::Data => "🗋",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Kind::Video => "Video",
            Kind::Audio => "Audio",
            Kind::Subtitle => "Subtitles",
            Kind::Attachment => "Attachment",
            Kind::Data => "Data",
        }
    }
}

/// One stream (track) of a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Stream {
    /// Index of the stream in its file.
    pub index: usize,
    pub kind: Kind,
    pub codec: String,
    pub profile: String,
    pub lang: String,
    pub title: String,
    pub default: bool,
    pub forced: bool,
    /// A cover picture stored as a video stream.
    pub cover: bool,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub pix_fmt: String,
    /// Frames of reordering delay (B-frames).
    pub delay: u32,
    pub channels: u32,
    pub sample_rate: u32,
    pub bitrate: u64,
    /// Attachments: the stored file name and its type.
    pub filename: String,
    pub mimetype: String,
    /// Degrees a player turns the picture (counter-clockwise), as phones store it.
    pub rotation: i32,
    /// Width of one pixel divided by its height (1 for nearly every file).
    pub pixel_aspect: f64,
    /// Seconds this track begins after the file does.
    pub starts_at: f64,
    /// Check sum of the decoder settings stored in the file's header.
    pub setup: String,
}

impl Stream {
    /// The size the picture is shown at: turned as the file says, with square pixels.
    pub fn shown_size(&self) -> (u32, u32) {
        let sar = if (0.05..20.0).contains(&self.pixel_aspect) { self.pixel_aspect } else { 1.0 };
        let (w, h) = ((self.width as f64 * sar).round() as u32, self.height);
        if self.rotation.rem_euclid(180) == 90 {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// "1920×1080 · 25 fps · yuv420p", "48000 Hz · stereo", "font.ttf".
    pub fn details(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        match self.kind {
            Kind::Video => {
                if self.width > 0 {
                    parts.push(format!("{}×{}", self.width, self.height));
                }
                if self.fps > 0.0 && !self.cover {
                    parts.push(format!("{} fps", trim(self.fps)));
                }
                if self.cover {
                    parts.push("cover picture".into());
                }
            }
            Kind::Audio => {
                if self.sample_rate > 0 {
                    parts.push(format!("{} Hz", self.sample_rate));
                }
                parts.push(channels_name(self.channels));
            }
            Kind::Attachment if !self.filename.is_empty() => parts.push(self.filename.clone()),
            _ => {}
        }
        if self.bitrate > 0 {
            parts.push(format!("{} kb/s", self.bitrate / 1000));
        }
        parts.retain(|p| !p.is_empty());
        parts.join(" · ")
    }

    /// The codec in plain words.
    pub fn codec_name(&self) -> String {
        let n = match self.codec.as_str() {
            "h264" => "H.264",
            "hevc" => "HEVC (H.265)",
            "av1" => "AV1",
            "vp9" => "VP9",
            "vp8" => "VP8",
            "mpeg4" => "MPEG-4",
            "mpeg2video" => "MPEG-2",
            "prores" => "ProRes",
            "aac" => "AAC",
            "mp3" => "MP3",
            "ac3" => "AC-3",
            "eac3" => "E-AC-3",
            "dts" => "DTS",
            "truehd" => "TrueHD",
            "opus" => "Opus",
            "vorbis" => "Vorbis",
            "flac" => "FLAC",
            "alac" => "ALAC",
            "subrip" => "SRT",
            "ass" => "ASS",
            "ssa" => "SSA",
            "mov_text" => "MP4 text",
            "webvtt" => "WebVTT",
            "hdmv_pgs_subtitle" => "PGS (picture)",
            "dvd_subtitle" => "VobSub (picture)",
            "dvb_subtitle" => "DVB (picture)",
            "ttf" => "TrueType font",
            "otf" => "OpenType font",
            c if c.starts_with("pcm_") => "PCM",
            c => return c.to_uppercase(),
        };
        n.to_string()
    }
}

fn trim(v: f64) -> String {
    let s = format!("{:.3}", v);
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn channels_name(c: u32) -> String {
    match c {
        0 => String::new(),
        1 => "mono".into(),
        2 => "stereo".into(),
        6 => "5.1".into(),
        8 => "7.1".into(),
        n => format!("{} channels", n),
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Chapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

/// Everything about one file.
#[derive(Clone, Debug, Default)]
pub struct Details {
    pub ok: bool,
    pub error: String,
    pub duration: f64,
    pub size: u64,
    /// FFmpeg's name for the container ("matroska,webm", "mov,mp4,…").
    pub format: String,
    pub streams: Vec<Stream>,
    pub chapters: Vec<Chapter>,
    /// Length of the picture from its first to its last frame (0 = not measured);
    /// joining uses it so files follow each other without gaps.
    pub length: f64,
    /// The time stamp the file starts with (recordings and .ts files rarely
    /// start at 0). Every other time in ReelForge counts from here, as
    /// FFmpeg's `-ss` does.
    pub start: f64,
    /// When the picture starts, counted from the start of the file.
    pub video_start: f64,
}

impl Details {
    /// The main picture (not a cover image).
    pub fn video(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.kind == Kind::Video && !s.cover)
    }
    pub fn count(&self, kind: Kind) -> usize {
        self.streams.iter().filter(|s| s.kind == kind).count()
    }
}

fn num(v: &serde_json::Value) -> u64 {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64()).unwrap_or(0)
}

fn fnum(v: &serde_json::Value) -> f64 {
    v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_f64()).unwrap_or(0.0)
}

fn rate(s: &str) -> f64 {
    let mut it = s.split('/');
    let a: f64 = it.next().and_then(|x| x.parse().ok()).unwrap_or(0.0);
    let b: f64 = it.next().and_then(|x| x.parse().ok()).unwrap_or(1.0);
    if b > 0.0 {
        a / b
    } else {
        0.0
    }
}

/// Reads ffprobe's JSON (`-show_format -show_streams -show_chapters`).
pub fn parse_details(json: &[u8], size: u64) -> Details {
    let mut d = Details { size, ..Default::default() };
    let Ok(v) = serde_json::from_slice::<serde_json::Value>(json) else {
        d.error = "Not a media file".into();
        return d;
    };
    d.duration = fnum(&v["format"]["duration"]);
    d.start = fnum(&v["format"]["start_time"]);
    d.format = v["format"]["format_name"].as_str().unwrap_or("").to_string();
    for st in v["streams"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let kind = match st["codec_type"].as_str().unwrap_or("") {
            "video" => Kind::Video,
            "audio" => Kind::Audio,
            "subtitle" => Kind::Subtitle,
            "attachment" => Kind::Attachment,
            _ => Kind::Data,
        };
        let tags = &st["tags"];
        let tag = |k: &str| tags[k].as_str().or_else(|| tags[k.to_uppercase()].as_str()).unwrap_or("").to_string();
        let disp = &st["disposition"];
        let mut fps = rate(st["avg_frame_rate"].as_str().unwrap_or("0/1"));
        if !(0.5..=1000.0).contains(&fps) {
            fps = rate(st["r_frame_rate"].as_str().unwrap_or("0/1"));
        }
        if !(0.5..=1000.0).contains(&fps) {
            fps = 0.0;
        }
        let mut lang = tag("language");
        if lang == "und" {
            lang.clear();
        }
        d.streams.push(Stream {
            setup: st["extradata_hash"].as_str().unwrap_or("").to_string(),
            index: st["index"].as_u64().unwrap_or(d.streams.len() as u64) as usize,
            kind,
            codec: st["codec_name"].as_str().unwrap_or(if kind == Kind::Attachment { "file" } else { "?" }).to_string(),
            profile: st["profile"].as_str().unwrap_or("").to_string(),
            lang,
            title: {
                // MP4 keeps a track's name as its handler name.
                let t = tag("title");
                let h = tag("handler_name");
                let generic = h.is_empty()
                    || h.ends_with("Handler")
                    || h.starts_with("Core Media")
                    || h.starts_with("Apple")
                    || h.starts_with("Mainconcept")
                    || h.eq_ignore_ascii_case("ISO Media file produced by Google Inc.");
                if t.is_empty() && !generic {
                    h
                } else {
                    t
                }
            },
            default: disp["default"].as_i64() == Some(1),
            forced: disp["forced"].as_i64() == Some(1),
            cover: disp["attached_pic"].as_i64() == Some(1),
            width: st["width"].as_u64().unwrap_or(0) as u32,
            height: st["height"].as_u64().unwrap_or(0) as u32,
            fps,
            pix_fmt: st["pix_fmt"].as_str().unwrap_or("").to_string(),
            delay: st["has_b_frames"].as_u64().unwrap_or(0) as u32,
            channels: st["channels"].as_u64().unwrap_or(0) as u32,
            sample_rate: num(&st["sample_rate"]) as u32,
            bitrate: num(&st["bit_rate"]),
            filename: tag("filename"),
            mimetype: tag("mimetype"),
            rotation: st["side_data_list"].as_array().and_then(|l| l.iter().find_map(|x| x["rotation"].as_f64())).unwrap_or(0.0).round() as i32,
            starts_at: st["start_time"].as_str().and_then(|t| t.parse::<f64>().ok()).map(|t| (t - d.start).max(0.0)).unwrap_or(0.0),
            pixel_aspect: {
                let r = rate(&st["sample_aspect_ratio"].as_str().unwrap_or("1:1").replace(':', "/"));
                if r > 0.0 {
                    r
                } else {
                    1.0
                }
            },
        });
        if d.duration <= 0.0 {
            d.duration = fnum(&st["duration"]);
        }
    }
    for ch in v["chapters"].as_array().map(|a| a.as_slice()).unwrap_or(&[]) {
        let at = |k: &str| (fnum(&ch[k]) - d.start).max(0.0);
        d.chapters.push(Chapter { start: at("start_time"), end: at("end_time"), title: ch["tags"]["title"].as_str().unwrap_or("").to_string() });
    }
    d.ok = d.streams.iter().any(|s| matches!(s.kind, Kind::Video | Kind::Audio | Kind::Subtitle));
    if !d.ok {
        d.error = "No video, audio or subtitles found".into();
    }
    d
}

/// Every stream, flag and chapter of a file.
pub fn inspect(path: &Path) -> Details {
    let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let Some(fp) = ffprobe_path() else {
        return Details { error: "FFprobe not found".into(), size, ..Default::default() };
    };
    match hidden_command(fp).args(["-v", "error", "-show_format", "-show_streams", "-show_data_hash", "crc32", "-show_chapters", "-of", "json"]).arg(path).output() {
        Ok(out) => parse_details(&out.stdout, size),
        Err(_) => Details { error: "Could not run FFprobe".into(), size, ..Default::default() },
    }
}

/// [`inspect`], with the exact length of the picture measured (for joining).
pub fn inspect_for_join(path: &Path) -> Details {
    let mut d = inspect(path);
    if let Some(v) = d.video().cloned() {
        let idx = scan_packets(path, Some(v.index), d.start);
        if let (Some(first), Some(last)) = (idx.frames.first(), idx.frames.last()) {
            let fd = if v.fps > 0.0 { 1.0 / v.fps } else { 0.04 };
            d.length = last - first + fd;
            d.video_start = *first;
        }
    }
    d
}

// ---------------------------------------------------------------- packets and keyframes

/// Where every picture and keyframe of the main video is, and how the bytes
/// of the whole file are spread over time (for splitting by size).
#[derive(Clone, Debug, Default)]
pub struct PacketIndex {
    /// Start time of every picture, sorted.
    pub frames: Vec<f64>,
    /// Start time of every keyframe, sorted.
    pub keyframes: Vec<f64>,
    /// Where a copy of the picture can stop: every picture before such a time
    /// can be shown without one after it (B-frames need the picture that
    /// follows them). Sorted.
    pub ends: Vec<f64>,
    /// Pictures shown before a keyframe but stored after it need the pictures
    /// before that keyframe ("open GOP", common on discs and in broadcasts).
    pub open_gop: bool,
    /// Bytes of all packets (every stream) that come before each keyframe.
    pub bytes_before_key: Vec<u64>,
    pub total_bytes: u64,
}

/// Reads `ffprobe -show_entries packet=stream_index,pts_time,dts_time,size,flags -of csv=p=0`.
pub fn parse_packets(csv: &str, video_stream: Option<usize>) -> PacketIndex {
    let mut idx = PacketIndex::default();
    // (time in decoding order, size) of every packet, to count bytes before keyframes.
    let mut sizes: Vec<(f64, u64)> = Vec::new();
    let mut keys_dts: Vec<(f64, f64)> = Vec::new();
    for line in csv.lines() {
        let f: Vec<&str> = line.trim().split(',').collect();
        if f.len() < 5 {
            continue;
        }
        let stream: usize = f[0].parse().unwrap_or(usize::MAX);
        let pts: Option<f64> = f[1].parse().ok();
        let dts: Option<f64> = f[2].parse().ok();
        let size: u64 = f[3].parse().unwrap_or(0);
        let key = f[4].starts_with('K');
        let order_time = dts.or(pts).unwrap_or(f64::NAN);
        if order_time.is_finite() {
            sizes.push((order_time, size));
        }
        idx.total_bytes += size;
        if Some(stream) == video_stream {
            if let Some(p) = pts.or(dts) {
                idx.frames.push(p);
                if key {
                    keys_dts.push((p, order_time));
                } else if keys_dts.last().is_some_and(|k| p < k.0) {
                    idx.open_gop = true;
                }
            }
        }
    }
    // `frames` is still in decoding order here.
    let mut before = f64::NEG_INFINITY;
    let mut after = vec![f64::INFINITY; idx.frames.len()];
    for i in (1..idx.frames.len()).rev() {
        after[i - 1] = after[i].min(idx.frames[i]);
    }
    for (p, a) in idx.frames.iter().zip(&after) {
        before = before.max(*p);
        if a.is_finite() && before < *a {
            idx.ends.push(*a);
        }
    }
    idx.frames.sort_by(f64::total_cmp);
    idx.frames.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    // Behind the last picture (sound often goes on a little longer).
    if let [.., a, b] = idx.frames[..] {
        idx.ends.push(b + (b - a));
    }
    keys_dts.sort_by(|a, b| a.0.total_cmp(&b.0));
    keys_dts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-6);
    sizes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut acc = 0u64;
    let mut si = 0usize;
    for (pts, dts) in &keys_dts {
        let limit = if dts.is_finite() { *dts } else { *pts };
        while si < sizes.len() && sizes[si].0 < limit - 1e-6 {
            acc += sizes[si].1;
            si += 1;
        }
        idx.keyframes.push(*pts);
        idx.bytes_before_key.push(acc);
    }
    idx
}

impl PacketIndex {
    /// Counts every time from `start` (the file's first time stamp).
    fn counted_from(mut self, start: f64) -> PacketIndex {
        if start != 0.0 {
            for t in self.frames.iter_mut().chain(&mut self.keyframes).chain(&mut self.ends) {
                *t -= start;
            }
        }
        self
    }
}

/// Lists every packet of the file (fast: nothing is decoded). `start` is the
/// file's [`Details::start`].
pub fn scan_packets(path: &Path, video_stream: Option<usize>, start: f64) -> PacketIndex {
    let Some(fp) = ffprobe_path() else { return PacketIndex::default() };
    let out = hidden_command(fp).args(["-v", "error", "-show_entries", "packet=stream_index,pts_time,dts_time,size,flags", "-of", "csv=p=0"]).arg(path).output();
    match out {
        Ok(o) => parse_packets(&String::from_utf8_lossy(&o.stdout), video_stream).counted_from(start),
        Err(_) => PacketIndex::default(),
    }
}

/// Times closer than this are the same moment (1 ms).
pub const EPS: f64 = 0.001;

/// The last keyframe at or before `t`: where a lossless cut starting at `t` really starts.
pub fn key_at_or_before(keys: &[f64], t: f64) -> Option<f64> {
    let i = keys.partition_point(|k| *k <= t + EPS);
    if i == 0 {
        None
    } else {
        Some(keys[i - 1])
    }
}

/// The first keyframe strictly after `t`.
pub fn key_after(keys: &[f64], t: f64) -> Option<f64> {
    let i = keys.partition_point(|k| *k <= t + EPS);
    keys.get(i).copied()
}

/// The last keyframe strictly before `t`.
pub fn key_before(keys: &[f64], t: f64) -> Option<f64> {
    let i = keys.partition_point(|k| *k < t - EPS);
    if i == 0 {
        None
    } else {
        Some(keys[i - 1])
    }
}

/// The keyframe nearest to `t`.
pub fn key_nearest(keys: &[f64], t: f64) -> Option<f64> {
    match (key_at_or_before(keys, t), key_after(keys, t)) {
        (Some(a), Some(b)) => Some(if t - a <= b - t { a } else { b }),
        (a, b) => a.or(b),
    }
}

/// The picture on screen at `t` (the last one starting at or before it).
pub fn frame_at(frames: &[f64], t: f64) -> Option<f64> {
    key_at_or_before(frames, t).or_else(|| frames.first().copied())
}

/// The picture `n` pictures away from the one on screen at `t` (negative = back).
pub fn frame_step(frames: &[f64], t: f64, n: i64) -> Option<f64> {
    if frames.is_empty() {
        return None;
    }
    let cur = frames.partition_point(|k| *k <= t + EPS).saturating_sub(1) as i64;
    let i = (cur + n).clamp(0, frames.len() as i64 - 1) as usize;
    Some(frames[i])
}

// ---------------------------------------------------------------- containers

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Container {
    Mkv,
    Mp4,
    Mov,
    Webm,
}

pub const CONTAINERS: [Container; 4] = [Container::Mkv, Container::Mp4, Container::Mov, Container::Webm];

impl Container {
    pub fn ext(self) -> &'static str {
        match self {
            Container::Mkv => "mkv",
            Container::Mp4 => "mp4",
            Container::Mov => "mov",
            Container::Webm => "webm",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Container::Mkv => "MKV (holds anything)",
            Container::Mp4 => "MP4 (plays everywhere)",
            Container::Mov => "MOV (Apple, editing)",
            Container::Webm => "WebM (web)",
        }
    }
    /// The container a file name asks for.
    pub fn from_path(p: &Path) -> Option<Container> {
        let e = p.extension()?.to_string_lossy().to_lowercase();
        Some(match e.as_str() {
            "mkv" | "mka" | "mks" => Container::Mkv,
            "mp4" | "m4v" | "m4a" => Container::Mp4,
            "mov" => Container::Mov,
            "webm" => Container::Webm,
            _ => return None,
        })
    }
    pub fn chapters(self) -> bool {
        !matches!(self, Container::Webm)
    }
}

/// How a stream goes into a container.
#[derive(Clone, Debug, PartialEq)]
pub enum Fit {
    /// Copied as it is.
    Copy,
    /// Changed to another (text) format on the way; the note says what is lost.
    Convert { encoder: &'static str, note: &'static str },
    /// Cannot go in; the reason says why and what to do.
    No(&'static str),
}

/// Whether a stream can go into a container, as FFmpeg writes them.
pub fn fit(c: Container, s: &Stream) -> Fit {
    let codec = s.codec.as_str();
    let text_sub = matches!(codec, "subrip" | "ass" | "ssa" | "webvtt" | "mov_text" | "text");
    match (c, s.kind) {
        (_, Kind::Data) => Fit::No("data streams are left out"),
        (Container::Mkv, Kind::Subtitle) if codec == "mov_text" => Fit::Convert { encoder: "srt", note: "MP4 text becomes SRT" },
        (Container::Mkv, _) => Fit::Copy,
        (Container::Mp4 | Container::Mov, Kind::Attachment) => Fit::No("MP4 and MOV cannot hold attached files (fonts); use MKV"),
        (Container::Mp4 | Container::Mov, Kind::Subtitle) => {
            if codec == "mov_text" {
                Fit::Copy
            } else if text_sub {
                if matches!(codec, "ass" | "ssa") {
                    Fit::Convert { encoder: "mov_text", note: "becomes MP4 text: colours, fonts and positions are lost" }
                } else {
                    Fit::Convert { encoder: "mov_text", note: "becomes MP4 text" }
                }
            } else if codec == "dvd_subtitle" && c == Container::Mp4 {
                Fit::Copy
            } else {
                Fit::No("picture subtitles (PGS) cannot go into MP4/MOV; use MKV")
            }
        }
        (Container::Mp4, Kind::Video) => match codec {
            "h264" | "hevc" | "av1" | "vp9" | "mpeg4" | "mpeg2video" | "mpeg1video" | "mjpeg" | "png" => Fit::Copy,
            _ => Fit::No("this video codec does not go into MP4; use MKV or MOV"),
        },
        (Container::Mov, Kind::Video) => match codec {
            "h264" | "hevc" | "av1" | "mpeg4" | "mpeg2video" | "mpeg1video" | "mjpeg" | "png" | "prores" | "dnxhd" | "qtrle" | "dvvideo" => Fit::Copy,
            _ => Fit::No("this video codec does not go into MOV; use MKV"),
        },
        (Container::Mp4, Kind::Audio) => match codec {
            "aac" | "mp3" | "mp2" | "ac3" | "eac3" | "opus" | "flac" | "alac" | "dts" => Fit::Copy,
            _ => Fit::No("this audio codec does not go into MP4; use MKV (or MOV for PCM)"),
        },
        (Container::Mov, Kind::Audio) => match codec {
            "aac" | "mp3" | "mp2" | "ac3" | "eac3" | "alac" => Fit::Copy,
            c if c.starts_with("pcm_") => Fit::Copy,
            _ => Fit::No("this audio codec does not go into MOV; use MKV"),
        },
        (Container::Webm, Kind::Video) => match codec {
            "vp8" | "vp9" | "av1" => Fit::Copy,
            _ => Fit::No("WebM holds only VP8, VP9 and AV1 video"),
        },
        (Container::Webm, Kind::Audio) => match codec {
            "opus" | "vorbis" => Fit::Copy,
            _ => Fit::No("WebM holds only Opus and Vorbis audio"),
        },
        (Container::Webm, Kind::Subtitle) => {
            if codec == "webvtt" {
                Fit::Copy
            } else if text_sub {
                Fit::Convert { encoder: "webvtt", note: "becomes WebVTT: styling is lost" }
            } else {
                Fit::No("WebM holds only WebVTT text subtitles")
            }
        }
        (Container::Webm, Kind::Attachment) => Fit::No("WebM cannot hold attached files"),
    }
}

/// The file type a single extracted track is saved as, and the encoder to
/// use when it cannot be copied as it is.
pub fn extract_format(s: &Stream) -> (&'static str, Option<&'static str>) {
    let c = s.codec.as_str();
    match s.kind {
        Kind::Video => match c {
            "h264" | "hevc" | "av1" | "mpeg4" => ("mp4", None),
            "vp8" | "vp9" => ("webm", None),
            "prores" | "dnxhd" => ("mov", None),
            _ => ("mkv", None),
        },
        Kind::Audio => match c {
            "aac" => ("m4a", None),
            "alac" => ("m4a", None),
            "mp3" => ("mp3", None),
            "mp2" => ("mp2", None),
            "ac3" => ("ac3", None),
            "eac3" => ("eac3", None),
            "dts" => ("dts", None),
            "truehd" => ("thd", None),
            "opus" => ("opus", None),
            "vorbis" => ("ogg", None),
            "flac" => ("flac", None),
            // WAV holds little-endian samples only.
            "pcm_s16be" | "pcm_s8" => ("wav", Some("pcm_s16le")),
            "pcm_s24be" | "pcm_bluray" | "pcm_dvd" => ("wav", Some("pcm_s24le")),
            "pcm_s32be" => ("wav", Some("pcm_s32le")),
            "pcm_f32be" => ("wav", Some("pcm_f32le")),
            "pcm_f64be" => ("wav", Some("pcm_f64le")),
            c if c.starts_with("pcm_") => ("wav", None),
            _ => ("mka", None),
        },
        Kind::Subtitle => match c {
            "subrip" => ("srt", None),
            "ass" | "ssa" => ("ass", None),
            "webvtt" => ("vtt", None),
            "mov_text" | "text" => ("srt", Some("srt")),
            "hdmv_pgs_subtitle" => ("sup", None),
            _ => ("mks", None),
        },
        Kind::Attachment | Kind::Data => ("bin", None),
    }
}

/// Whether a file of this type can say that its sound begins later than 0.
/// (The others are bare sound: what comes first plays first.)
pub fn keeps_start(ext: &str) -> bool {
    matches!(ext, "m4a" | "mp4" | "mov" | "mka" | "mkv" | "mks" | "webm" | "ogg" | "opus" | "srt" | "ass" | "vtt" | "sup")
}

/// MIME type of a file attached to an MKV, from its name.
pub fn mimetype_for(path: &Path) -> &'static str {
    match path.extension().map(|e| e.to_string_lossy().to_lowercase()).as_deref() {
        Some("ttf") => "font/ttf",
        Some("otf") => "font/otf",
        Some("ttc") => "font/collection",
        Some("woff") => "font/woff",
        Some("woff2") => "font/woff2",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("png") => "image/png",
        Some("txt") | Some("nfo") => "text/plain",
        Some("xml") => "application/xml",
        Some("pdf") => "application/pdf",
        _ => "application/octet-stream",
    }
}

/// Common languages for the language menu: (ISO 639-2 code, name).
pub const LANGUAGES: &[(&str, &str)] = &[
    ("", "(none)"),
    ("eng", "English"),
    ("kur", "Kurdish"),
    ("ckb", "Kurdish (Sorani)"),
    ("kmr", "Kurdish (Kurmanji)"),
    ("ara", "Arabic"),
    ("per", "Persian"),
    ("tur", "Turkish"),
    ("fre", "French"),
    ("ger", "German"),
    ("spa", "Spanish"),
    ("por", "Portuguese"),
    ("ita", "Italian"),
    ("dut", "Dutch"),
    ("swe", "Swedish"),
    ("nor", "Norwegian"),
    ("dan", "Danish"),
    ("fin", "Finnish"),
    ("pol", "Polish"),
    ("rus", "Russian"),
    ("ukr", "Ukrainian"),
    ("gre", "Greek"),
    ("heb", "Hebrew"),
    ("hin", "Hindi"),
    ("urd", "Urdu"),
    ("chi", "Chinese"),
    ("jpn", "Japanese"),
    ("kor", "Korean"),
    ("ind", "Indonesian"),
    ("vie", "Vietnamese"),
    ("tha", "Thai"),
    ("und", "Undetermined"),
];

pub fn language_name(code: &str) -> String {
    LANGUAGES.iter().find(|(c, _)| c.eq_ignore_ascii_case(code)).map(|(_, n)| n.to_string()).unwrap_or_else(|| code.to_string())
}

/// A typed language becomes a short lowercase code ("English" → "eng", "EN" → "en").
pub fn normalize_language(input: &str) -> String {
    let t = input.trim();
    if let Some((c, _)) = LANGUAGES.iter().find(|(c, n)| n.eq_ignore_ascii_case(t) || c.eq_ignore_ascii_case(t)) {
        return c.to_string();
    }
    t.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(12).collect::<String>().to_lowercase()
}

// ---------------------------------------------------------------- chapters files

/// Reads a chapter list: FFmpeg's own format (`;FFMETADATA1`), or simple
/// lines such as `00:01:30.000 Title` / OGM pairs (`CHAPTER01=00:00:00.000`,
/// `CHAPTER01NAME=Intro`).
pub fn parse_chapters(text: &str, duration: f64) -> Vec<Chapter> {
    let mut out: Vec<Chapter> = Vec::new();
    if text.trim_start_matches('\u{feff}').starts_with(";FFMETADATA") {
        let mut cur: Option<(f64, f64, f64, String)> = None; // timebase, start, end, title
        let flush = |c: &mut Option<(f64, f64, f64, String)>, out: &mut Vec<Chapter>| {
            if let Some((tb, s, e, t)) = c.take() {
                out.push(Chapter { start: s * tb, end: e * tb, title: t });
            }
        };
        for line in text.lines() {
            let l = line.trim();
            if l.eq_ignore_ascii_case("[CHAPTER]") {
                flush(&mut cur, &mut out);
                cur = Some((0.001, 0.0, 0.0, String::new()));
            } else if l.starts_with('[') {
                flush(&mut cur, &mut out);
            } else if let (Some(c), Some((k, v))) = (cur.as_mut(), l.split_once('=')) {
                match k.trim().to_uppercase().as_str() {
                    "TIMEBASE" => c.0 = rate(v.trim()),
                    "START" => c.1 = v.trim().parse().unwrap_or(0.0),
                    "END" => c.2 = v.trim().parse().unwrap_or(0.0),
                    "TITLE" => c.3 = v.trim().to_string(),
                    _ => {}
                }
            }
        }
        flush(&mut cur, &mut out);
    } else if text.contains("<ChapterAtom") {
        // Matroska chapters as XML, the way MKV tools save them.
        let field = |atom: &str, tag: &str| -> Option<String> {
            let from = atom.find(&format!("<{}>", tag))? + tag.len() + 2;
            let len = atom[from..].find("</")?;
            Some(atom[from..from + len].trim().replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
        };
        for atom in text.split("<ChapterAtom").skip(1) {
            if let Some(start) = field(atom, "ChapterTimeStart").and_then(|t| crate::engine::parse_clock(&t)) {
                let end = field(atom, "ChapterTimeEnd").and_then(|t| crate::engine::parse_clock(&t)).unwrap_or(0.0);
                out.push(Chapter { start, end, title: field(atom, "ChapterString").unwrap_or_default() });
            }
        }
    } else {
        let mut ogm: Vec<(String, f64)> = Vec::new();
        let mut names: std::collections::HashMap<String, String> = Default::default();
        for line in text.lines() {
            let l = line.trim().trim_start_matches('\u{feff}');
            if l.is_empty() {
                continue;
            }
            if let Some((k, v)) = l.split_once('=') {
                let k = k.trim().to_uppercase();
                if k.starts_with("CHAPTER") && k.ends_with("NAME") {
                    names.insert(k.trim_end_matches("NAME").to_string(), v.trim().to_string());
                    continue;
                }
                if k.starts_with("CHAPTER") {
                    if let Some(t) = crate::engine::parse_clock(v.trim()) {
                        ogm.push((k, t));
                    }
                    continue;
                }
            }
            let (time, title) = l.split_once(char::is_whitespace).unwrap_or((l, ""));
            if let Some(t) = crate::engine::parse_clock(time) {
                out.push(Chapter { start: t, end: 0.0, title: title.trim().trim_start_matches(['-', '–']).trim().to_string() });
            }
        }
        for (k, t) in ogm {
            out.push(Chapter { start: t, end: 0.0, title: names.get(&k).cloned().unwrap_or_default() });
        }
    }
    out.sort_by(|a, b| a.start.total_cmp(&b.start));
    let n = out.len();
    for i in 0..n {
        if out[i].end <= out[i].start {
            out[i].end = if i + 1 < n { out[i + 1].start } else { duration.max(out[i].start) };
        }
        if out[i].title.is_empty() {
            out[i].title = format!("Chapter {}", i + 1);
        }
    }
    out
}

/// FFmpeg's chapter format, for `-map_chapters`.
pub fn ffmetadata(chapters: &[Chapter]) -> String {
    let mut s = String::from(";FFMETADATA1\n");
    let esc = |t: &str| t.replace('\\', "\\\\").replace('=', "\\=").replace(';', "\\;").replace('#', "\\#").replace('\n', " ");
    for c in chapters {
        s.push_str(&format!("[CHAPTER]\nTIMEBASE=1/1000\nSTART={}\nEND={}\ntitle={}\n", (c.start * 1000.0).round() as i64, (c.end * 1000.0).round() as i64, esc(&c.title)));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const PROBE: &str = r#"{"streams":[
        {"index":0,"codec_name":"h264","codec_type":"video","profile":"High","width":1920,"height":1080,"pix_fmt":"yuv420p","has_b_frames":2,"avg_frame_rate":"25/1","disposition":{"default":1,"forced":0}},
        {"index":1,"codec_name":"aac","codec_type":"audio","channels":2,"sample_rate":"48000","bit_rate":"128000","disposition":{"default":1,"forced":0},"tags":{"language":"eng"}},
        {"index":2,"codec_name":"ac3","codec_type":"audio","channels":6,"sample_rate":"48000","disposition":{"default":0},"tags":{"language":"kur","title":"دەنگی کوردی"}},
        {"index":3,"codec_name":"subrip","codec_type":"subtitle","disposition":{"default":0,"forced":1},"tags":{"language":"und"}},
        {"index":4,"codec_name":"hdmv_pgs_subtitle","codec_type":"subtitle","disposition":{}},
        {"index":5,"codec_type":"attachment","codec_name":"ttf","tags":{"filename":"font.ttf","mimetype":"font/ttf"}},
        {"index":6,"codec_name":"mjpeg","codec_type":"video","disposition":{"attached_pic":1},"avg_frame_rate":"0/0"}],
      "chapters":[{"start_time":"0.000000","end_time":"60.000000","tags":{"title":"Intro"}},{"start_time":"60.000000","end_time":"120.5","tags":{"title":"Main"}}],
      "format":{"duration":"120.500000","format_name":"matroska,webm"}}"#;

    #[test]
    fn every_stream_flag_and_chapter_is_read() {
        let d = parse_details(PROBE.as_bytes(), 1000);
        assert!(d.ok);
        assert_eq!(d.streams.len(), 7);
        assert_eq!(d.duration, 120.5);
        let v = d.video().unwrap();
        assert_eq!((v.width, v.fps, v.delay, v.default), (1920, 25.0, 2, true));
        assert_eq!(d.streams[2].title, "دەنگی کوردی");
        assert_eq!(d.streams[2].lang, "kur");
        assert_eq!(d.streams[3].lang, "", "und means no language");
        assert!(d.streams[3].forced && !d.streams[3].default);
        assert_eq!(d.streams[5].kind, Kind::Attachment);
        assert_eq!(d.streams[5].filename, "font.ttf");
        assert!(d.streams[6].cover);
        assert_eq!(d.count(Kind::Audio), 2);
        assert_eq!(d.chapters, vec![Chapter { start: 0.0, end: 60.0, title: "Intro".into() }, Chapter { start: 60.0, end: 120.5, title: "Main".into() }]);
        assert!(!parse_details(b"nonsense", 0).ok);
    }

    #[test]
    fn keyframes_and_frames_are_found() {
        // stream 0 video (B-frames: decoding order differs), stream 1 audio.
        let csv = "0,0.000000,-0.080000,5000,K__\n1,0.000000,0.000000,300,K__\n0,0.120000,-0.040000,800,___\n0,0.040000,0.000000,400,___\n0,0.080000,0.040000,400,___\n\
                   1,0.021000,0.021000,300,K__\n0,1.000000,0.920000,6000,K__\n0,1.040000,0.960000,500,___\n0,2.000000,1.920000,7000,K__\n";
        let idx = parse_packets(csv, Some(0));
        assert_eq!(idx.frames, vec![0.0, 0.04, 0.08, 0.12, 1.0, 1.04, 2.0]);
        assert_eq!(idx.keyframes, vec![0.0, 1.0, 2.0]);
        assert_eq!(idx.bytes_before_key[0], 0);
        assert_eq!(idx.bytes_before_key[1], 5000 + 300 + 800 + 400 + 400 + 300);
        assert_eq!(idx.bytes_before_key[2], idx.bytes_before_key[1] + 6000 + 500);
        assert_eq!(idx.total_bytes, 20_700);
    }

    #[test]
    fn keyframe_snapping() {
        let k = [0.0, 2.0, 4.0, 6.0];
        assert_eq!(key_at_or_before(&k, 3.9), Some(2.0));
        assert_eq!(key_at_or_before(&k, 4.0), Some(4.0));
        assert_eq!(key_at_or_before(&k, 3.9995), Some(4.0), "a hair before counts as on it");
        assert_eq!(key_after(&k, 4.0), Some(6.0));
        assert_eq!(key_after(&k, 6.0), None);
        assert_eq!(key_before(&k, 4.0), Some(2.0));
        assert_eq!(key_before(&k, 0.0), None);
        assert_eq!(key_nearest(&k, 2.9), Some(2.0));
        assert_eq!(key_nearest(&k, 3.1), Some(4.0));
        let f = [0.0, 0.04, 0.08, 0.12];
        assert_eq!(frame_at(&f, 0.05), Some(0.04));
        assert_eq!(frame_step(&f, 0.05, 1), Some(0.08));
        assert_eq!(frame_step(&f, 0.05, -5), Some(0.0));
        assert_eq!(frame_step(&f, 0.12, 3), Some(0.12));
    }

    fn st(kind: Kind, codec: &str) -> Stream {
        Stream { kind, codec: codec.into(), ..Default::default() }
    }

    #[test]
    fn containers_say_what_fits() {
        assert_eq!(fit(Container::Mkv, &st(Kind::Subtitle, "hdmv_pgs_subtitle")), Fit::Copy);
        assert!(matches!(fit(Container::Mp4, &st(Kind::Subtitle, "subrip")), Fit::Convert { encoder: "mov_text", .. }));
        assert!(matches!(fit(Container::Mp4, &st(Kind::Subtitle, "hdmv_pgs_subtitle")), Fit::No(_)));
        assert!(matches!(fit(Container::Mp4, &st(Kind::Attachment, "ttf")), Fit::No(_)));
        assert!(matches!(fit(Container::Mp4, &st(Kind::Audio, "pcm_s16le")), Fit::No(_)));
        assert_eq!(fit(Container::Mov, &st(Kind::Audio, "pcm_s16le")), Fit::Copy);
        assert_eq!(fit(Container::Mp4, &st(Kind::Audio, "opus")), Fit::Copy);
        assert!(matches!(fit(Container::Webm, &st(Kind::Video, "h264")), Fit::No(_)));
        assert!(matches!(fit(Container::Mkv, &st(Kind::Subtitle, "mov_text")), Fit::Convert { encoder: "srt", .. }));
        assert_eq!(extract_format(&st(Kind::Audio, "aac")).0, "m4a");
        assert_eq!(extract_format(&st(Kind::Subtitle, "mov_text")), ("srt", Some("srt")));
        assert_eq!(Container::from_path(Path::new("a.MP4")), Some(Container::Mp4));
    }

    #[test]
    fn languages_are_tidied() {
        assert_eq!(normalize_language("English"), "eng");
        assert_eq!(normalize_language(" KUR "), "kur");
        assert_eq!(normalize_language("pt-BR"), "pt-br");
        assert_eq!(language_name("ara"), "Arabic");
    }

    #[test]
    fn chapter_files_of_every_kind_are_read() {
        let ff = ";FFMETADATA1\ntitle=x\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=4000\ntitle=Intro\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=4000\nEND=10000\ntitle=Main\n";
        let c = parse_chapters(ff, 10.0);
        assert_eq!(c, vec![Chapter { start: 0.0, end: 4.0, title: "Intro".into() }, Chapter { start: 4.0, end: 10.0, title: "Main".into() }]);
        assert_eq!(parse_chapters(&ffmetadata(&c), 10.0), c, "written and read back");
        let simple = "00:00:00 Opening\n0:01:30.5 - The middle\n2:00 End\n";
        let c = parse_chapters(simple, 200.0);
        assert_eq!(c.len(), 3);
        assert_eq!((c[1].start, c[1].end, c[1].title.as_str()), (90.5, 120.0, "The middle"));
        assert_eq!(c[2].end, 200.0);
        let ogm = "CHAPTER01=00:00:00.000\nCHAPTER01NAME=One\nCHAPTER02=00:00:05.000\nCHAPTER02NAME=Two\n";
        let c = parse_chapters(ogm, 9.0);
        assert_eq!(c.iter().map(|c| (c.start, c.title.as_str())).collect::<Vec<_>>(), vec![(0.0, "One"), (5.0, "Two")]);
    }
}

#[cfg(test)]
mod chapter_tests {
    use super::*;

    #[test]
    fn chapters_from_mkv_tools_are_read() {
        let xml = "<?xml version=\"1.0\"?><Chapters><EditionEntry><ChapterAtom><ChapterUID>1</ChapterUID><ChapterTimeStart>00:00:00.000000000</ChapterTimeStart>\
            <ChapterDisplay><ChapterString>Tom &amp; \u{6af}\u{6c6}</ChapterString></ChapterDisplay></ChapterAtom>\
            <ChapterAtom><ChapterTimeStart>00:01:30.500000000</ChapterTimeStart><ChapterTimeEnd>00:02:00.000000000</ChapterTimeEnd></ChapterAtom></EditionEntry></Chapters>";
        let c = parse_chapters(xml, 120.0);
        assert_eq!(c.len(), 2);
        assert_eq!((c[0].start, c[0].end, c[0].title.as_str()), (0.0, 90.5, "Tom & \u{6af}\u{6c6}"));
        assert_eq!((c[1].start, c[1].end), (90.5, 120.0));
    }
}
