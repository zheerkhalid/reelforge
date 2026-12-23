//! The Cut workspace: a player with exact frames, a zoomable timeline with
//! pictures, sound and keyframes, the list of marked parts, and export.

use super::*;
use crate::cut::{self, fmt_precise, CutMode, Joining, Segments};
use crate::media::{self, Container, Details, Kind, PacketIndex, CONTAINERS};
use crate::player::{self, FrameWorker, Playback};
use std::time::Instant;

pub(super) const KEYS_HELP: &str = "Cut: Space play · J K L slower / pause / faster · ← → one frame · Shift+← → keyframe · Ctrl+← → 1 s · I O mark a part · S split · P play the parts · Del remove part · Ctrl+Z undo · Ctrl+E export";

const PART_COLORS: [Color32; 6] = [
    Color32::from_rgb(47, 124, 246),
    Color32::from_rgb(255, 138, 61),
    Color32::from_rgb(52, 199, 89),
    Color32::from_rgb(224, 47, 122),
    Color32::from_rgb(175, 82, 222),
    Color32::from_rgb(0, 190, 190),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum KeepMode {
    /// Export the marked parts.
    Keep,
    /// Export everything except the marked parts.
    Remove,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Drag {
    Playhead,
    Start(usize),
    End(usize),
}

type Loaded = (PathBuf, Details, MediaInfo, PacketIndex);
type ThumbsInbox = Arc<Mutex<Option<(PathBuf, egui::ColorImage, u32, u32)>>>;
type WaveInbox = Arc<Mutex<Option<(PathBuf, usize, Vec<f32>)>>>;

pub(super) struct CutState {
    pub path: Option<PathBuf>,
    pub details: Option<Details>,
    pub info: Option<MediaInfo>,
    pub index: PacketIndex,
    pub loading: bool,
    load_inbox: Arc<Mutex<Option<Loaded>>>,
    thumbs: Option<(egui::TextureHandle, u32, u32)>,
    thumbs_inbox: ThumbsInbox,
    thumbs_wanted: bool,
    wave: Option<Vec<f32>>,
    wave_inbox: WaveInbox,
    wave_track: Option<usize>,
    /// Where the playhead is (seconds).
    pub pos: f64,
    tex: Option<egui::TextureHandle>,
    worker: Option<FrameWorker>,
    requested: Option<f64>,
    pub playback: Option<Playback>,
    pub speed: f64,
    /// Playing only the parts that will be exported.
    pub play_parts: bool,
    /// Which of them is playing (position in the export).
    part_now: Option<usize>,
    /// J while paused: stepping backwards.
    reverse: Option<Instant>,
    pub segs: Segments,
    /// The parts and the keep mode as they were last remembered.
    remembered: (Vec<cut::Segment>, bool),
    changed_at: Option<Instant>,
    pub mark_in: Option<f64>,
    /// Visible part of the timeline.
    pub view: (f64, f64),
    pub mode: CutMode,
    pub joining: Joining,
    pub container: Option<Container>,
    /// Sound files: keep the file's own type ("mp3") instead of a container.
    pub sound_ext: Option<String>,
    pub keep: Vec<usize>,
    pub keep_mode: KeepMode,
    pub chapters: bool,
    pub audio_track: usize,
    pub out_dir: Option<PathBuf>,
    frame_size: (u32, u32),
    drag: Option<Drag>,
    /// `--demo`: mark a few parts once the clip is read.
    pub demo_parts: bool,
    pub error: Option<String>,
}

impl Default for CutState {
    fn default() -> Self {
        CutState {
            path: None,
            details: None,
            info: None,
            index: PacketIndex::default(),
            loading: false,
            load_inbox: Arc::new(Mutex::new(None)),
            thumbs: None,
            thumbs_inbox: Arc::new(Mutex::new(None)),
            thumbs_wanted: false,
            wave: None,
            wave_inbox: Arc::new(Mutex::new(None)),
            wave_track: None,
            pos: 0.0,
            tex: None,
            worker: None,
            requested: None,
            playback: None,
            speed: 1.0,
            play_parts: false,
            part_now: None,
            reverse: None,
            segs: Segments::default(),
            remembered: (vec![], false),
            changed_at: None,
            mark_in: None,
            view: (0.0, 1.0),
            mode: CutMode::Keyframe,
            joining: Joining::OneFile,
            container: None,
            sound_ext: None,
            keep: vec![],
            keep_mode: KeepMode::Keep,
            chapters: true,
            audio_track: 0,
            out_dir: None,
            frame_size: (960, 540),
            drag: None,
            demo_parts: false,
            error: None,
        }
    }
}

impl CutState {
    pub fn duration(&self) -> f64 {
        self.details.as_ref().map(|d| d.duration).unwrap_or(0.0)
    }
    fn has_video(&self) -> bool {
        self.details.as_ref().and_then(|d| d.video()).is_some()
    }
    fn audio_count(&self) -> usize {
        self.details.as_ref().map(|d| d.count(Kind::Audio)).unwrap_or(0)
    }
    /// The parts that will be exported, in export order.
    pub fn export_parts(&self) -> Vec<cut::Segment> {
        match self.keep_mode {
            KeepMode::Keep => self.segs.included(),
            KeepMode::Remove => cut::complement(&self.segs.list, self.duration()),
        }
    }
    fn frame_dur(&self) -> f64 {
        let fps = self.details.as_ref().and_then(|d| d.video()).map(|v| v.fps).unwrap_or(25.0);
        if fps > 0.0 {
            1.0 / fps
        } else {
            0.04
        }
    }
    /// How FFmpeg opens the file for what is shown at `t`.
    fn open_at(&self, t: f64) -> player::Opening {
        let (format, start) = self.details.as_ref().map(|d| (d.format.as_str(), d.start)).unwrap_or(("", 0.0));
        player::Opening::at(format, start, &self.index.keyframes, t)
    }
    /// Where a part ends when its end is marked now: before the picture shown,
    /// but at the end of the file the last picture belongs to it.
    fn end_time(&self) -> f64 {
        let dur = self.duration();
        let at_end = self.pos >= dur - 0.001 || self.index.frames.last().map(|l| self.pos >= *l - 1e-6).unwrap_or(false);
        if at_end {
            dur
        } else if self.playback.is_some() {
            self.pos
        } else {
            self.shown_time()
        }
    }
    /// The playhead on the start of the picture shown.
    fn shown_time(&self) -> f64 {
        media::frame_at(&self.index.frames, self.pos).unwrap_or(self.pos)
    }
}

#[derive(Debug, PartialEq)]
enum Follow {
    /// Part `i` is playing.
    Stay(usize),
    /// Go to the start of part `i`.
    Jump(usize),
    Stop,
}

/// What "Play the parts" does at `t` while part `now` plays. The parts come in
/// export order, which need not be the order in time, and may overlap.
fn follow_parts(parts: &[cut::Segment], now: Option<usize>, t: f64) -> Follow {
    let Some(i) = now.filter(|i| *i < parts.len()) else {
        // After a click in the timeline: the part there, else the next one.
        return match parts.iter().position(|p| t >= p.start - 0.02 && t < p.end) {
            Some(i) => Follow::Stay(i),
            None => parts.iter().position(|p| p.start > t).map(Follow::Jump).unwrap_or(Follow::Stop),
        };
    };
    if t < parts[i].end - 0.001 {
        return Follow::Stay(i);
    }
    match parts.get(i + 1) {
        // It goes on right here: no need to stop and start again.
        Some(p) if (p.start - parts[i].end).abs() < 0.002 && t < p.end => Follow::Stay(i + 1),
        Some(_) => Follow::Jump(i + 1),
        None => Follow::Stop,
    }
}

fn clock(t: f64) -> String {
    fmt_precise(t)
}

/// Nice spacing for the time ruler.
fn tick_step(span: f64, width: f32) -> f64 {
    let want = span / (width as f64 / 90.0).max(1.0);
    for s in [0.04, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0] {
        if s >= want {
            return s;
        }
    }
    7200.0
}

fn short_clock(t: f64, step: f64) -> String {
    if step < 1.0 {
        let s = fmt_precise(t);
        s[..s.len() - 1].to_string()
    } else {
        engine::fmt_time(t)
    }
}

impl App {
    // ------------------------------------------------------------ loading

    pub(super) fn open_cut(&mut self, path: PathBuf) {
        self.cut_remember(true);
        if let Some(mut p) = self.cut.playback.take() {
            p.stop();
        }
        let keep_demo = self.cut.demo_parts;
        self.cut = CutState { demo_parts: keep_demo, mode: self.cut.mode, joining: self.cut.joining, out_dir: self.cut.out_dir.clone(), ..Default::default() };
        self.cut.path = Some(path.clone());
        self.cut.loading = true;
        let inbox = self.cut.load_inbox.clone();
        let ctx = self.ctx.clone();
        if !self.live {
            return;
        }
        std::thread::spawn(move || {
            let d = media::inspect(&path);
            let info = engine::probe(&path);
            let idx = media::scan_packets(&path, d.video().map(|v| v.index), d.start);
            *inbox.lock().unwrap() = Some((path, d, info, idx));
            ctx.request_repaint();
        });
    }

    /// Loads a file straight away (tests and pictures).
    #[cfg(test)]
    pub(super) fn cut_loaded(&mut self, path: PathBuf, d: Details, info: MediaInfo, idx: PacketIndex) {
        self.cut.path = Some(path.clone());
        *self.cut.load_inbox.lock().unwrap() = Some((path, d, info, idx));
        self.cut_poll();
    }

    pub(super) fn cut_poll(&mut self) {
        let loaded = self.cut.load_inbox.lock().unwrap().take();
        if let Some((path, d, info, idx)) = loaded {
            if Some(&path) == self.cut.path.as_ref() {
                self.cut.loading = false;
                if !d.ok {
                    self.cut.error = Some(format!("Can't read this file: {}", d.error));
                } else {
                    let dur = d.duration.max(0.04);
                    self.cut.view = (0.0, dur);
                    self.cut.keep = d.streams.iter().filter(|s| s.kind != Kind::Data && !s.cover).map(|s| s.index).collect();
                    self.cut.container = Container::from_path(&path).or(Some(Container::Mkv));
                    self.cut.sound_ext = cut::sound_type(&d, &path);
                    if let Some(v) = d.video() {
                        self.cut.frame_size = {
                            let (w, h) = v.shown_size();
                            player::fit_size(w, h, 960)
                        };
                    }
                    self.cut.mode = if self.cut.mode == CutMode::Smart && !cut::smart_cut_possible(&d, &idx) { CutMode::Keyframe } else { self.cut.mode };
                    let size = d.size;
                    self.cut.details = Some(d);
                    self.cut.info = Some(info);
                    self.cut.index = idx;
                    if self.settings.remember_parts && !self.cut.demo_parts {
                        if let Some(e) = self.memory.find(&path, size, dur) {
                            let n = e.parts.len();
                            self.cut.remembered = (e.parts.clone(), e.remove);
                            self.cut.segs.begin_with(e.parts);
                            self.cut.keep_mode = if e.remove { KeepMode::Remove } else { KeepMode::Keep };
                            self.message = Some((format!("The {} part(s) you marked in this file last time are back (\"Clear\" removes them)", n), GOOD));
                        }
                    }
                    self.cut.thumbs_wanted = true;
                    if self.cut.demo_parts {
                        self.cut.demo_parts = false;
                        let dur = self.cut.duration();
                        self.cut.segs.set(vec![cut::Segment::new(3.3, 10.6, "Boats arrive"), cut::Segment::new(16.2, 22.9, "Harbour lights"), cut::Segment::new(31.4, 40.1, "Bells")]);
                        self.cut.segs.selected = Some(1);
                        self.cut.pos = 18.36;
                        self.cut.mark_in = None;
                        self.cut.view = (0.0, dur);
                    }
                    if self.live {
                        self.cut_load_pictures();
                    }
                }
            }
        }
        if let Some((path, img, w, n)) = self.cut.thumbs_inbox.lock().unwrap().take() {
            if Some(&path) == self.cut.path.as_ref() {
                let tex = self.ctx.load_texture("cut-thumbs", img, egui::TextureOptions::LINEAR);
                self.cut.thumbs = Some((tex, w, n));
            }
        }
        if let Some((path, track, w)) = self.cut.wave_inbox.lock().unwrap().take() {
            if Some(&path) == self.cut.path.as_ref() && track == self.cut.audio_track {
                self.cut.wave = Some(w);
            }
        }
        self.cut_remember(false);
        // Playback moves the playhead; a still frame shows the playhead's picture.
        let mut stop = false;
        let dur = self.cut.duration();
        if let Some(pb) = self.cut.playback.as_mut() {
            if let Some((_t, img)) = pb.due_frame() {
                match &mut self.cut.tex {
                    Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                    None => self.cut.tex = Some(self.ctx.load_texture("cut-frame", img, egui::TextureOptions::LINEAR)),
                }
            }
            let now = pb.clock();
            self.cut.pos = now.min(dur);
            if now >= dur - 0.001 || (pb.ended.load(std::sync::atomic::Ordering::SeqCst) && !pb.has_audio() && now > dur - 0.2) {
                stop = true;
            }
            self.ctx.request_repaint();
        }
        if stop {
            self.cut_pause();
        }
        if self.cut.play_parts && self.cut.playback.is_some() {
            self.cut_follow_parts();
        }
        if let Some(t0) = self.cut.reverse {
            // Backwards: one picture each time the last one has arrived.
            let busy = self.cut.worker.as_ref().map(|w| w.busy.load(std::sync::atomic::Ordering::SeqCst)).unwrap_or(false);
            if !busy && t0.elapsed().as_secs_f64() > 0.03 {
                let prev = media::frame_step(&self.cut.index.frames, self.cut.pos, -1).unwrap_or(0.0);
                if prev >= self.cut.pos - 1e-6 {
                    self.cut.reverse = None;
                } else {
                    self.cut.pos = prev;
                    self.cut.reverse = Some(Instant::now());
                }
            }
            self.ctx.request_repaint_after(std::time::Duration::from_millis(15));
        }
        if self.cut.playback.is_none() {
            self.cut_still();
        }
    }

    /// Stores the marked parts of the open file: `now`, or once they have not
    /// changed for a moment.
    pub(super) fn cut_remember(&mut self, now: bool) {
        if self.demo || !self.settings.remember_parts || self.cut.details.is_none() || self.cut.drag.is_some() && !now {
            return;
        }
        let remove = self.cut.keep_mode == KeepMode::Remove;
        if self.cut.remembered.0 == self.cut.segs.list && self.cut.remembered.1 == remove {
            self.cut.changed_at = None;
            return;
        }
        let since = *self.cut.changed_at.get_or_insert_with(Instant::now);
        if !now && since.elapsed().as_secs_f64() < 1.0 {
            self.ctx.request_repaint_after(std::time::Duration::from_millis(1100));
            return;
        }
        self.cut.changed_at = None;
        self.cut.remembered = (self.cut.segs.list.clone(), remove);
        let (Some(path), Some(size)) = (self.cut.path.clone(), self.cut.details.as_ref().map(|d| d.size)) else { return };
        // Another ReelForge window may have added files meanwhile.
        if let Some(d) = self.memory_dir.clone() {
            self.memory = crate::memory::Memory::load(&d);
        }
        self.memory.put(crate::memory::Entry { path, size, parts: self.cut.segs.list.clone(), remove });
        if let Some(d) = &self.memory_dir {
            self.memory.save(d);
        }
    }

    fn cut_load_pictures(&mut self) {
        let Some(path) = self.cut.path.clone() else { return };
        let Some(d) = self.cut.details.clone() else { return };
        let ctx = self.ctx.clone();
        if let Some(v) = d.video() {
            if self.cut.thumbs_wanted {
                self.cut.thumbs_wanted = false;
                let inbox = self.cut.thumbs_inbox.clone();
                let (vw, vh) = v.shown_size();
                let aspect = if vh > 0 { vw as f32 / vh as f32 } else { 16.0 / 9.0 };
                let (dur, c2) = (d.duration, ctx.clone());
                std::thread::spawn(move || {
                    if let Some((img, w)) = player::thumbnails(&path, dur, 48, 54, aspect) {
                        *inbox.lock().unwrap() = Some((path, img, w, 48));
                        c2.request_repaint();
                    }
                });
            }
        }
        self.cut_load_wave();
    }

    fn cut_load_wave(&mut self) {
        let (Some(path), Some(d)) = (self.cut.path.clone(), self.cut.details.clone()) else { return };
        if d.count(Kind::Audio) == 0 || self.cut.wave_track == Some(self.cut.audio_track) {
            return;
        }
        self.cut.wave_track = Some(self.cut.audio_track);
        self.cut.wave = None;
        let (inbox, ctx, track, start, dur) = (self.cut.wave_inbox.clone(), self.ctx.clone(), self.cut.audio_track, d.start, d.duration);
        std::thread::spawn(move || {
            if let Some(w) = player::waveform(&path, track, start, dur, 3000) {
                *inbox.lock().unwrap() = Some((path, track, w));
                ctx.request_repaint();
            }
        });
    }

    pub(super) fn cut_ready(&self) -> bool {
        if self.cut.path.is_none() {
            return true;
        }
        let pics =
            !self.cut.has_video() || (self.cut.thumbs.is_some() && self.cut.tex.is_some() && self.cut.worker.as_ref().map(|w| !w.busy.load(std::sync::atomic::Ordering::SeqCst)).unwrap_or(true));
        let wave = self.cut.audio_count() == 0 || self.cut.wave.is_some();
        !self.cut.loading && self.cut.details.is_some() && pics && wave && self.cut.requested.map(|r| (r - self.cut.shown_time()).abs() < 1e-6).unwrap_or(false)
    }

    /// Asks for the exact picture at the playhead when it changed.
    fn cut_still(&mut self) {
        if !self.cut.has_video() || !self.live {
            return;
        }
        let Some(path) = self.cut.path.clone() else { return };
        let ctx = self.ctx.clone();
        let worker = self.cut.worker.get_or_insert_with(|| FrameWorker::new(move || ctx.request_repaint()));
        if let Some((_, _, img)) = worker.take() {
            match &mut self.cut.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.cut.tex = Some(self.ctx.load_texture("cut-frame", img, egui::TextureOptions::LINEAR)),
            }
        }
        let t = self.cut.shown_time();
        if self.cut.requested.map(|r| (r - t).abs() > 1e-6).unwrap_or(true) {
            let (w, h) = self.cut.frame_size;
            if let Some(worker) = &self.cut.worker {
                worker.request(&path, self.cut.open_at(t), w, h);
            }
            self.cut.requested = Some(t);
        }
    }

    // ------------------------------------------------------------ playing

    fn cut_seek(&mut self, t: f64) {
        let t = t.clamp(0.0, self.cut.duration());
        let was_playing = self.cut.playback.is_some();
        if was_playing {
            self.cut_stop_playback();
        }
        self.cut.reverse = None;
        self.cut.pos = t;
        self.cut.part_now = None;
        if was_playing {
            self.cut_play_from(t);
        }
    }

    fn cut_stop_playback(&mut self) {
        if let Some(mut p) = self.cut.playback.take() {
            p.stop();
        }
        // The still picture must match the playhead again.
        self.cut.requested = None;
    }

    pub(super) fn cut_pause(&mut self) {
        self.cut_stop_playback();
        self.cut.play_parts = false;
        self.cut.reverse = None;
    }

    fn cut_play_from(&mut self, t: f64) {
        let Some(path) = self.cut.path.clone() else { return };
        if self.cut.details.is_none() || !self.live {
            return;
        }
        let t = if t >= self.cut.duration() - 0.05 { 0.0 } else { t };
        let (w, h) = self.cut.frame_size;
        let audio = if self.cut.audio_count() > 0 { Some(self.cut.audio_track.min(self.cut.audio_count() - 1)) } else { None };
        let ctx = self.ctx.clone();
        self.cut.playback = Playback::start(&path, self.cut.open_at(t), self.cut.speed, &self.cut.index.frames, self.cut.has_video(), w, h, audio, move || ctx.request_repaint());
        self.cut.pos = t;
    }

    fn cut_toggle_play(&mut self) {
        if self.cut.playback.is_some() {
            self.cut_pause();
        } else {
            self.cut.reverse = None;
            self.cut_play_from(self.cut.pos);
        }
    }

    /// Plays the exported parts one after another.
    fn cut_play_parts(&mut self) {
        let parts = self.cut.export_parts();
        let Some(first) = parts.first() else {
            self.message = Some(("Mark a part first (I and O)".into(), WARN));
            return;
        };
        self.cut_stop_playback();
        // Start in the part under the playhead, else at the first part.
        let here = parts.iter().position(|p| self.cut.pos >= p.start && self.cut.pos < p.end - 0.05);
        let start = if here.is_some() { self.cut.pos } else { first.start };
        self.cut.part_now = Some(here.unwrap_or(0));
        self.cut.play_parts = true;
        self.cut_play_from(start);
    }

    fn cut_follow_parts(&mut self) {
        let parts = self.cut.export_parts();
        match follow_parts(&parts, self.cut.part_now, self.cut.pos) {
            Follow::Stay(i) => self.cut.part_now = Some(i),
            Follow::Jump(i) => {
                self.cut_stop_playback();
                self.cut_play_from(parts[i].start);
                self.cut.play_parts = true;
                self.cut.part_now = Some(i);
            }
            Follow::Stop => self.cut_pause(),
        }
    }

    fn cut_set_speed(&mut self, faster: bool) {
        let speeds = [0.25, 0.5, 1.0, 1.5, 2.0, 4.0, 8.0];
        let i = speeds.iter().position(|s| (*s - self.cut.speed).abs() < 1e-6).unwrap_or(2);
        let j = if faster { (i + 1).min(speeds.len() - 1) } else { i.saturating_sub(1) };
        self.cut.speed = speeds[j];
        if self.cut.playback.is_some() {
            let pos = self.cut.pos;
            let parts = self.cut.play_parts;
            self.cut_stop_playback();
            self.cut_play_from(pos);
            self.cut.play_parts = parts;
        }
    }

    fn cut_step(&mut self, frames: i64) {
        self.cut_pause();
        if self.cut.index.frames.is_empty() {
            self.cut_seek(self.cut.pos + frames as f64 * self.cut.frame_dur());
        } else if let Some(t) = media::frame_step(&self.cut.index.frames, self.cut.pos, frames) {
            self.cut.pos = t;
        }
    }

    fn cut_key_step(&mut self, forward: bool) {
        self.cut_pause();
        let keys = &self.cut.index.keyframes;
        let t = if forward { media::key_after(keys, self.cut.pos) } else { media::key_before(keys, self.cut.pos) };
        if let Some(t) = t {
            self.cut.pos = t;
        }
    }

    // ------------------------------------------------------------ marking

    fn cut_mark_in(&mut self) {
        let t = self.cut.shown_time();
        self.cut.mark_in = Some(t);
        self.message = Some((format!("Part starts at {} – now go to its end and press O", clock(t)), ACCENT));
    }

    fn cut_mark_out(&mut self) {
        let t = self.cut.end_time();
        let dur = self.cut.duration();
        // Without I: from the end of the last part (or the beginning).
        let start = self.cut.mark_in.take().unwrap_or_else(|| self.cut.segs.list.iter().map(|s| s.end).filter(|e| *e <= t).fold(0.0, f64::max));
        match self.cut.segs.add(start, t, dur) {
            Some(i) => {
                let s = &self.cut.segs.list[i];
                self.message = Some((format!("{}: {} – {} ({})", s.name, clock(s.start), clock(s.end), engine::fmt_clock(s.len())), GOOD));
            }
            None => self.message = Some(("A part needs a start (I) before its end (O)".into(), WARN)),
        }
    }

    fn cut_undo(&mut self, redo: bool) {
        let ok = if redo { self.cut.segs.redo() } else { self.cut.segs.undo() };
        if !ok {
            self.message = Some((if redo { "Nothing to redo" } else { "Nothing to undo" }.into(), WARN));
        }
    }

    // ------------------------------------------------------------ keys

    pub(super) fn cut_keys(&mut self, ctx: &egui::Context) {
        if self.confirm.is_some() || self.ask_close || self.show_options || self.show_about || self.op_log.is_some() || self.show_picker || self.show_customize {
            return;
        }
        if ctx.wants_keyboard_input() || egui::Popup::is_any_open(ctx) {
            return;
        }
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) {
            self.cut_pick_file();
            return;
        }
        if self.cut.details.is_none() {
            return;
        }
        use egui::{Key, Modifiers};
        // Ctrl+Shift+Z first: asking for Ctrl+Z takes it too.
        let (ctrl_shift_z, ctrl_z, ctrl_y, ctrl_e) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::Z),
                i.consume_key(Modifiers::COMMAND, Key::Y),
                i.consume_key(Modifiers::COMMAND, Key::E),
            )
        });
        if ctrl_z {
            self.cut_undo(false);
        }
        if ctrl_y || ctrl_shift_z {
            self.cut_undo(true);
        }
        if ctrl_e {
            self.cut_export();
        }
        let (ctrl_l, ctrl_r) = ctx.input_mut(|i| (i.consume_key(Modifiers::COMMAND, Key::ArrowLeft), i.consume_key(Modifiers::COMMAND, Key::ArrowRight)));
        if ctrl_l || ctrl_r {
            self.cut_seek(self.cut.pos + if ctrl_r { 1.0 } else { -1.0 });
        }
        let (sl, sr) = ctx.input_mut(|i| (i.consume_key(Modifiers::SHIFT, Key::ArrowLeft), i.consume_key(Modifiers::SHIFT, Key::ArrowRight)));
        if sl || sr {
            self.cut_key_step(sr);
        }
        let pressed = |k: Key| ctx.input(|i| i.key_pressed(k) && i.modifiers.is_none());
        if pressed(Key::Space) {
            self.cut_toggle_play();
        }
        if pressed(Key::K) {
            self.cut_pause();
        }
        if pressed(Key::L) {
            if self.cut.playback.is_some() {
                self.cut_set_speed(true);
            } else {
                self.cut.speed = 1.0;
                self.cut_toggle_play();
            }
        }
        if pressed(Key::J) {
            if self.cut.playback.is_some() && self.cut.speed > 0.25 + 1e-6 {
                self.cut_set_speed(false);
            } else {
                // Paused (or slowest): play backwards, picture by picture.
                self.cut_stop_playback();
                self.cut.reverse = Some(Instant::now());
            }
        }
        if pressed(Key::ArrowLeft) {
            self.cut_step(-1);
        }
        if pressed(Key::ArrowRight) {
            self.cut_step(1);
        }
        if pressed(Key::Home) {
            self.cut_seek(0.0);
        }
        if pressed(Key::End) {
            self.cut_seek(self.cut.duration());
        }
        if pressed(Key::I) {
            self.cut_mark_in();
        }
        if pressed(Key::O) {
            self.cut_mark_out();
        }
        if pressed(Key::S) {
            let t = self.cut.shown_time();
            if !self.cut.segs.split_at(t) {
                self.message = Some(("Put the playhead inside a part to split it".into(), WARN));
            }
        }
        if pressed(Key::P) {
            if self.cut.play_parts {
                self.cut_pause();
            } else {
                self.cut_play_parts();
            }
        }
        if pressed(Key::Delete) || pressed(Key::Backspace) {
            if let Some(i) = self.cut.segs.selected {
                self.cut.segs.remove(i);
            }
        }
        if pressed(Key::Escape) {
            self.cut.mark_in = None;
        }
        if pressed(Key::ArrowUp) || pressed(Key::ArrowDown) {
            let n = self.cut.segs.list.len();
            if n > 0 {
                let i = match (self.cut.segs.selected, pressed(Key::ArrowUp)) {
                    (Some(i), true) => i.saturating_sub(1),
                    (Some(i), false) => (i + 1).min(n - 1),
                    (None, _) => 0,
                };
                self.cut.segs.selected = Some(i);
                let s = self.cut.segs.list[i].start;
                self.cut_seek(s);
            }
        }
        if pressed(Key::Plus) || pressed(Key::Equals) {
            self.cut_zoom(0.5, None);
        }
        if pressed(Key::Minus) {
            self.cut_zoom(2.0, None);
        }
        if pressed(Key::Num0) {
            self.cut.view = (0.0, self.cut.duration().max(0.04));
        }
    }

    fn cut_zoom(&mut self, factor: f64, around: Option<f64>) {
        let dur = self.cut.duration().max(0.04);
        let (a, b) = self.cut.view;
        let c = around.unwrap_or(self.cut.pos).clamp(a, b);
        let span = ((b - a) * factor).clamp(0.4_f64.min(dur), dur);
        let frac = if b > a { (c - a) / (b - a) } else { 0.5 };
        let mut na = c - span * frac;
        na = na.clamp(0.0, (dur - span).max(0.0));
        self.cut.view = (na, na + span);
    }

    fn cut_pick_file(&mut self) {
        if let Some(f) = rfd::FileDialog::new().add_filter("Video and audio", MEDIA_EXT).add_filter("All files", &["*"]).pick_file() {
            self.open_cut(f);
        }
    }

    // ------------------------------------------------------------ export

    pub(super) fn cut_export(&mut self) {
        let (Some(path), Some(d)) = (self.cut.path.clone(), self.cut.details.clone()) else { return };
        let parts = self.cut.export_parts();
        if parts.is_empty() {
            self.message = Some((
                if self.cut.keep_mode == KeepMode::Remove { "Marked parts cover the whole file: nothing would be left".into() } else { "Mark at least one part first (I and O keys)".to_string() },
                WARN,
            ));
            return;
        }
        let out_dir = self.cut.out_dir.clone().or_else(|| path.parent().map(|p| p.to_path_buf())).unwrap_or_default();
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "clip".into());
        let opts = cut::ExportOptions {
            mode: self.cut.mode,
            joining: self.cut.joining,
            container: self.cut.container,
            sound_ext: self.cut.sound_ext.clone(),
            streams: self.cut.keep.clone(),
            out_dir,
            stem,
            replace: false,
            chapters: self.cut.chapters,
        };
        let enc = if self.cut.mode == CutMode::Exact {
            let p = self.current.clone();
            if p.vcodec == VCodec::Copy || p.acodec == ACodec::Copy && p.vcodec == VCodec::None {
                self.message = Some(("Re-encode needs a format that re-encodes: choose one in Convert (for example MP4 – H.264)".into(), WARN));
                return;
            }
            let (hw, dec) = self.hw_for(&p);
            Some(cut::Encode { profile: p, info: self.cut.info.clone().unwrap_or_default(), hw_encoder: hw, hw_decode: dec, threads: self.settings.threads })
        } else {
            None
        };
        let source = cut::Source { path: &path, details: &d, index: &self.cut.index };
        match cut::plan_export(&source, &parts, &opts, enc.as_ref()) {
            Ok(plan) => {
                for o in &plan.outputs {
                    if crate::ops::same_file(o, &path) {
                        self.message = Some(("The export would write over the original: choose another folder".into(), BAD));
                        return;
                    }
                }
                self.cut_pause();
                self.queue_ops(plan.ops, &plan.notes);
            }
            Err(e) => self.message = Some((e, WARN)),
        }
    }

    #[cfg(test)]
    pub(super) fn cut_send_to_convert_for_test(&mut self) {
        self.cut_send_to_convert();
    }

    /// Sends the parts to Convert, each as a trimmed file.
    fn cut_send_to_convert(&mut self) {
        let Some(path) = self.cut.path.clone() else { return };
        let parts = self.cut.export_parts();
        if parts.is_empty() {
            self.message = Some(("Mark at least one part first".into(), WARN));
            return;
        }
        let info = self.cut.info.clone();
        let dur = self.cut.duration();
        for p in &parts {
            let id = self.push_task(path.clone());
            if let Some(t) = self.task_mut(id) {
                t.edits.trim_start = p.start;
                t.edits.trim_end = if p.end >= dur - 0.001 { 0.0 } else { p.end };
                t.name = format!("{} – {}", t.name, p.name);
                t.info = info.clone();
            }
            if info.is_none() {
                self.probes.submit(id, path.clone(), &self.ctx);
            }
        }
        self.cut_pause();
        self.workspace = Workspace::Convert;
        self.message = Some((format!("{} part(s) added, each trimmed: pick a format and press Convert", parts.len()), GOOD));
    }

    // ------------------------------------------------------------ drawing

    pub(super) fn cut_toolbar(&mut self, ui: &mut egui::Ui) {
        let big = |t: &str| egui::Button::new(RichText::new(t).size(14.0)).min_size(egui::vec2(0.0, 30.0));
        if ui.add(big("📂  Open video")).on_hover_text("Open a video or audio file to cut (Ctrl+O)").clicked() {
            self.cut_pick_file();
        }
        let has = self.cut.details.is_some();
        if ui.add_enabled(has, big("💾  Export")).on_hover_text("Write the parts (Ctrl+E)").clicked() {
            self.cut_export();
        }
        if ui.add_enabled(has && !self.cut.segs.list.is_empty(), big("🔄  Convert the parts…")).on_hover_text("Send each part to Convert to re-encode it with any format").clicked() {
            self.cut_send_to_convert();
        }
    }

    pub(super) fn cut_ui(&mut self, ctx: &egui::Context) {
        if self.cut.path.is_none() {
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(ui.available_height() * 0.28);
                    ui.label(RichText::new("✂").size(56.0).color(ACCENT));
                    ui.label(RichText::new("Cut parts out of a video without re-encoding").size(20.0).strong());
                    ui.label(RichText::new("Open or drop a video. Mark parts with I and O, preview them, then export them as one file or one file each.").weak());
                    ui.add_space(10.0);
                    if ui.add(egui::Button::new(RichText::new("📂  Open video").size(16.0)).min_size(egui::vec2(180.0, 36.0))).clicked() {
                        self.cut_pick_file();
                    }
                    ui.add_space(14.0);
                    ui.label(RichText::new(KEYS_HELP).weak().size(11.0));
                });
            });
            return;
        }
        egui::SidePanel::right("cut-side").resizable(true).default_width(370.0).min_width(320.0).show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.cut_side(ui));
        });
        egui::TopBottomPanel::bottom("cut-timeline")
            .resizable(false)
            .frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(10, 6)))
            .show(ctx, |ui| self.cut_timeline(ui));
        egui::CentralPanel::default().show(ctx, |ui| self.cut_player(ui));
    }

    fn cut_player(&mut self, ui: &mut egui::Ui) {
        let name = self.cut.path.as_ref().map(|p| file_name(p)).unwrap_or_default();
        ui.horizontal(|ui| {
            colored(ui, &name, ui.visuals().strong_text_color());
            if let Some(d) = &self.cut.details {
                let mut info = vec![engine::fmt_time(d.duration)];
                if let Some(v) = d.video() {
                    info.push(format!("{} {}×{}", v.codec_name(), v.width, v.height));
                    if v.fps > 0.0 {
                        let f = format!("{:.3}", v.fps);
                        info.push(format!("{} fps", f.trim_end_matches('0').trim_end_matches('.')));
                    }
                }
                info.push(format!("{} keyframes", self.cut.index.keyframes.len()));
                ui.label(RichText::new(info.join(" · ")).weak());
            }
        });
        if self.cut.loading {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.spinner();
                ui.label("Reading the file and its keyframes…");
            });
            return;
        }
        if let Some(e) = &self.cut.error {
            colored(ui, &e.clone(), BAD);
            return;
        }
        // The picture.
        let controls_h = 74.0;
        let avail = ui.available_size() - egui::vec2(0.0, controls_h);
        let (fw, fh) = self.cut.frame_size;
        let aspect = fw as f32 / fh.max(1) as f32;
        let mut size = egui::vec2(avail.x, avail.x / aspect);
        if size.y > avail.y {
            size = egui::vec2(avail.y * aspect, avail.y);
        }
        let (outer, _) = ui.allocate_exact_size(egui::vec2(avail.x, avail.y.max(60.0)), egui::Sense::hover());
        let rect = egui::Rect::from_center_size(outer.center(), size);
        ui.painter().rect_filled(outer, 6.0, Color32::from_rgb(12, 13, 16));
        if let Some(tex) = &self.cut.tex {
            ui.painter().image(tex.id(), rect, egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), Color32::WHITE);
        } else if !self.cut.has_video() {
            ui.painter().text(outer.center(), egui::Align2::CENTER_CENTER, "🔊 Sound only", egui::FontId::proportional(22.0), Color32::GRAY);
        }
        // Where the playhead is, inside which part.
        let t = self.cut.shown_time();
        let part = self.cut.segs.at(t).map(|i| self.cut.segs.list[i].name.clone());
        if let Some(n) = part {
            let r = egui::Rect::from_min_size(outer.min + egui::vec2(10.0, 10.0), egui::vec2(0.0, 0.0));
            let g = ui.painter().layout_no_wrap(n, egui::FontId::proportional(13.0), Color32::WHITE);
            let bg = egui::Rect::from_min_size(r.min, g.size() + egui::vec2(14.0, 8.0));
            ui.painter().rect_filled(bg, 4.0, Color32::from_black_alpha(160));
            ui.painter().galley(bg.min + egui::vec2(7.0, 4.0), g, Color32::WHITE);
        }
        ui.add_space(6.0);
        self.cut_transport(ui);
    }

    fn cut_transport(&mut self, ui: &mut egui::Ui) {
        let t = self.cut.shown_time();
        let keys = self.cut.index.keyframes.clone();
        let keys = &keys;
        let on_key = media::key_at_or_before(keys, t).map(|k| (t - k).abs() < 0.002).unwrap_or(keys.is_empty());
        let playing = self.cut.playback.is_some();
        ui.horizontal(|ui| {
            let b = |t: &str| egui::Button::new(RichText::new(t).size(16.0)).min_size(egui::vec2(36.0, 30.0));
            if ui.add(b("⏮")).on_hover_text("Previous keyframe (Shift+←)").clicked() {
                self.cut_key_step(false);
            }
            if ui.add(b("◀|")).on_hover_text("One frame back (←)").clicked() {
                self.cut_step(-1);
            }
            let play = egui::Button::new(RichText::new(if playing { "⏸" } else { "▶" }).size(18.0).color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(48.0, 30.0));
            if ui.add(play).on_hover_text("Play / pause (Space, or J K L)").clicked() {
                self.cut_toggle_play();
            }
            if ui.add(b("|▶")).on_hover_text("One frame on (→)").clicked() {
                self.cut_step(1);
            }
            if ui.add(b("⏭")).on_hover_text("Next keyframe (Shift+→)").clicked() {
                self.cut_key_step(true);
            }
            ui.add_space(6.0);
            ui.label(RichText::new(clock(if playing { self.cut.pos } else { t })).monospace().size(18.0).strong());
            ui.label(RichText::new(format!("/ {}", clock(self.cut.duration()))).monospace().weak());
            if (self.cut.speed - 1.0).abs() > 1e-6 {
                status_chip(ui, format!("{}×", self.cut.speed), WARN);
            }
            if self.cut.reverse.is_some() {
                status_chip(ui, "◀◀ backwards".into(), WARN);
            }
            if !playing && self.cut.has_video() {
                if on_key {
                    status_chip(ui, "🔑 keyframe".into(), GOOD).on_hover_text("A lossless cut can start exactly here");
                } else if let Some(k) = media::key_at_or_before(keys, t) {
                    status_chip(ui, format!("keyframe {:.2} s before", t - k), Color32::GRAY)
                        .on_hover_text("A lossless cut starting here really starts on that keyframe; smart cut or re-encode starts exactly here");
                }
            }
        });
        ui.horizontal(|ui| {
            let mark = |t: &str| egui::Button::new(RichText::new(t).size(13.0)).min_size(egui::vec2(0.0, 26.0));
            let in_label = match self.cut.mark_in {
                Some(m) => format!("[ Start: {}", clock(m)),
                None => "[ Mark start (I)".into(),
            };
            if ui.add(mark(&in_label)).on_hover_text("A part starts at the playhead (I)").clicked() {
                self.cut_mark_in();
            }
            if ui.add(mark("Mark end (O) ]")).on_hover_text("The part ends at the playhead and is added to the list (O)").clicked() {
                self.cut_mark_out();
            }
            if ui.add(mark("✂ Split part (S)")).on_hover_text("Cut the part under the playhead in two").clicked() {
                let t = self.cut.shown_time();
                if !self.cut.segs.split_at(t) {
                    self.message = Some(("Put the playhead inside a part to split it".into(), WARN));
                }
            }
            let pp = if self.cut.play_parts { "⏹ Stop preview" } else { "▶ Play the parts (P)" };
            if ui.add(mark(pp)).on_hover_text("Plays only what will be exported, part after part").clicked() {
                if self.cut.play_parts {
                    self.cut_pause();
                } else {
                    self.cut_play_parts();
                }
            }
            if self.cut.audio_count() > 1 {
                let n = self.cut.audio_count();
                let names: Vec<String> = self
                    .cut
                    .details
                    .as_ref()
                    .map(|d| {
                        d.streams.iter().filter(|s| s.kind == Kind::Audio).map(|s| format!("🔊 {} {}", s.codec_name(), if s.lang.is_empty() { s.title.clone() } else { s.lang.clone() })).collect()
                    })
                    .unwrap_or_default();
                let mut track = self.cut.audio_track.min(n - 1);
                egui::ComboBox::from_id_salt("cut-audio").selected_text(names.get(track).cloned().unwrap_or_default()).width(150.0).show_ui(ui, |ui| {
                    for (i, n) in names.iter().enumerate() {
                        ui.selectable_value(&mut track, i, n);
                    }
                });
                if track != self.cut.audio_track {
                    self.cut.audio_track = track;
                    if self.live {
                        self.cut_load_wave();
                    }
                    if self.cut.playback.is_some() {
                        let pos = self.cut.pos;
                        self.cut_stop_playback();
                        self.cut_play_from(pos);
                    }
                }
            }
        });
    }

    fn cut_timeline(&mut self, ui: &mut egui::Ui) {
        let dur = self.cut.duration();
        if dur <= 0.0 {
            ui.add_space(4.0);
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new("Timeline").strong());
            ui.label(RichText::new("scroll to zoom · Shift+scroll to move · drag a part's edge to change it").weak().size(11.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Whole file").on_hover_text("0").clicked() {
                    self.cut.view = (0.0, dur);
                }
                if ui.small_button("－").on_hover_text("Zoom out (-)").clicked() {
                    self.cut_zoom(2.0, None);
                }
                if ui.small_button("＋").on_hover_text("Zoom in (+)").clicked() {
                    self.cut_zoom(0.5, None);
                }
                let span = self.cut.view.1 - self.cut.view.0;
                ui.label(RichText::new(format!("showing {}", engine::fmt_clock(span))).weak().size(11.0));
            });
        });
        let has_thumbs = self.cut.has_video();
        let has_wave = self.cut.audio_count() > 0;
        let (ruler_h, thumb_h, wave_h, part_h) = (18.0, if has_thumbs { 54.0 } else { 0.0 }, if has_wave { 40.0 } else { 0.0 }, 30.0);
        let height = ruler_h + thumb_h + wave_h + part_h + 6.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), height), egui::Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let dark = ui.visuals().dark_mode;
        let bg = if dark { Color32::from_rgb(20, 22, 27) } else { Color32::from_rgb(226, 230, 238) };
        painter.rect_filled(rect, 6.0, bg);
        let (a, b) = self.cut.view;
        let span = (b - a).max(1e-6);
        let x_of = |t: f64| rect.left() + ((t - a) / span) as f32 * rect.width();
        let t_of = |x: f32| a + ((x - rect.left()) / rect.width()) as f64 * span;
        let text_col = ui.visuals().text_color();
        let weak = ui.visuals().weak_text_color();

        // Ruler.
        let step = tick_step(span, rect.width());
        let mut tt = (a / step).floor() * step;
        while tt <= b {
            let x = x_of(tt);
            if x >= rect.left() - 1.0 {
                painter.line_segment([egui::pos2(x, rect.top() + 12.0), egui::pos2(x, rect.top() + ruler_h)], egui::Stroke::new(1.0_f32, weak));
                painter.text(egui::pos2(x + 3.0, rect.top() + 1.0), egui::Align2::LEFT_TOP, short_clock(tt, step), egui::FontId::proportional(10.0), weak);
            }
            tt += step;
        }
        let mut y = rect.top() + ruler_h;

        // Pictures: fixed-width tiles, each showing the moment under it.
        if has_thumbs {
            let row = egui::Rect::from_min_size(egui::pos2(rect.left(), y), egui::vec2(rect.width(), thumb_h));
            if let Some((tex, tile_w, n)) = &self.cut.thumbs {
                let tw = (*tile_w as f32 * thumb_h / 54.0).max(8.0);
                let mut x = row.left();
                while x < row.right() {
                    let t = t_of(x + tw / 2.0).clamp(0.0, dur);
                    let i = ((t / dur) * *n as f64).floor().min(*n as f64 - 1.0) as u32;
                    let u0 = i as f32 / *n as f32;
                    let u1 = (i + 1) as f32 / *n as f32;
                    let r = egui::Rect::from_min_size(egui::pos2(x, row.top()), egui::vec2(tw, thumb_h)).intersect(row);
                    let frac = r.width() / tw;
                    painter.image(tex.id(), r, egui::Rect::from_min_max(egui::pos2(u0, 0.0), egui::pos2(u0 + (u1 - u0) * frac, 1.0)), Color32::WHITE);
                    x += tw;
                }
            } else {
                painter.text(row.center(), egui::Align2::CENTER_CENTER, "making pictures…", egui::FontId::proportional(11.0), weak);
            }
            y += thumb_h;
        }
        // Sound.
        if has_wave {
            let row = egui::Rect::from_min_size(egui::pos2(rect.left(), y), egui::vec2(rect.width(), wave_h));
            painter.rect_filled(row, 0.0, if dark { Color32::from_rgb(26, 30, 38) } else { Color32::from_rgb(236, 240, 246) });
            if let Some(w) = &self.cut.wave {
                let n = w.len();
                let col = if dark { Color32::from_rgb(90, 160, 255) } else { Color32::from_rgb(40, 110, 220) };
                let mid = row.center().y;
                let mut x = row.left();
                while x < row.right() {
                    let t0 = t_of(x).clamp(0.0, dur);
                    let t1 = t_of(x + 2.0).clamp(0.0, dur);
                    let i0 = ((t0 / dur) * n as f64) as usize;
                    let i1 = (((t1 / dur) * n as f64) as usize).max(i0 + 1).min(n);
                    let v = w[i0.min(n - 1)..i1].iter().cloned().fold(0.0f32, f32::max);
                    let hgt = (v.sqrt() * (wave_h / 2.0 - 2.0)).max(0.5);
                    painter.line_segment([egui::pos2(x, mid - hgt), egui::pos2(x, mid + hgt)], egui::Stroke::new(1.6_f32, col));
                    x += 2.0;
                }
            } else {
                painter.text(row.center(), egui::Align2::CENTER_CENTER, "reading the sound…", egui::FontId::proportional(11.0), weak);
            }
            y += wave_h;
        }
        // Parts, with where a lossless cut really starts.
        let row = egui::Rect::from_min_size(egui::pos2(rect.left(), y + 3.0), egui::vec2(rect.width(), part_h));
        let keys = self.cut.index.keyframes.clone();
        let removing = self.cut.keep_mode == KeepMode::Remove;
        for (i, s) in self.cut.segs.list.iter().enumerate() {
            let x0 = x_of(s.start).max(row.left());
            let x1 = x_of(s.end).min(row.right());
            if x1 < row.left() || x0 > row.right() {
                continue;
            }
            let col = PART_COLORS[i % PART_COLORS.len()];
            let fill = if !s.include {
                col.gamma_multiply(0.18)
            } else if removing {
                BAD.gamma_multiply(0.55)
            } else {
                col.gamma_multiply(0.75)
            };
            let r = egui::Rect::from_x_y_ranges(x0..=x1, row.y_range());
            painter.rect_filled(r, 4.0, fill);
            if self.cut.segs.selected == Some(i) {
                painter.rect_stroke(r, 4.0, egui::Stroke::new(2.0_f32, text_col), egui::StrokeKind::Inside);
            }
            // The overlay on the pictures too, so the part is easy to see.
            let over = egui::Rect::from_x_y_ranges(x0..=x1, (rect.top() + ruler_h)..=row.top());
            painter.rect_filled(over, 0.0, if removing { BAD.gamma_multiply(0.18) } else { col.gamma_multiply(0.16) });
            if r.width() > 40.0 {
                let label = if removing { format!("🗙 {}", s.name) } else { s.name.clone() };
                painter.text(egui::pos2(x0 + 6.0, row.center().y), egui::Align2::LEFT_CENTER, label, egui::FontId::proportional(12.0), Color32::WHITE);
            }
            if self.cut.mode == CutMode::Keyframe && !keys.is_empty() && !removing {
                let k = cut::real_start(&keys, s.start);
                if s.start - k > 0.002 {
                    let kx = x_of(k).max(rect.left());
                    let hatch = egui::Rect::from_x_y_ranges(kx..=x0.max(kx), row.y_range());
                    painter.rect_filled(hatch, 0.0, WARN.gamma_multiply(0.45));
                    painter.line_segment([egui::pos2(kx, row.top() - 4.0), egui::pos2(kx, row.bottom())], egui::Stroke::new(2.0_f32, WARN));
                }
            }
        }
        // Keyframe ticks when there is room to tell them apart.
        let visible: Vec<f64> = keys.iter().cloned().filter(|k| *k >= a && *k <= b).collect();
        if !visible.is_empty() && (visible.len() as f32) < rect.width() / 4.0 {
            for k in visible {
                let x = x_of(k);
                painter.line_segment([egui::pos2(x, row.bottom() - 6.0), egui::pos2(x, row.bottom())], egui::Stroke::new(1.0_f32, if dark { Color32::from_gray(200) } else { Color32::from_gray(70) }));
            }
        }
        if let Some(m) = self.cut.mark_in {
            let x = x_of(m);
            painter.line_segment([egui::pos2(x, rect.top()), egui::pos2(x, rect.bottom())], egui::Stroke::new(2.0_f32, GOOD));
            painter.text(egui::pos2(x + 3.0, rect.bottom() - 2.0), egui::Align2::LEFT_BOTTOM, "start", egui::FontId::proportional(10.0), GOOD);
        }
        // Playhead.
        let px = x_of(self.cut.pos);
        if px >= rect.left() && px <= rect.right() {
            painter.line_segment([egui::pos2(px, rect.top()), egui::pos2(px, rect.bottom())], egui::Stroke::new(2.0_f32, BAD));
            let tri = vec![egui::pos2(px - 6.0, rect.top()), egui::pos2(px + 6.0, rect.top()), egui::pos2(px, rect.top() + 8.0)];
            painter.add(egui::Shape::convex_polygon(tri, BAD, egui::Stroke::NONE));
        }

        // Mouse: wheel zooms, Shift+wheel moves, drag scrubs or moves an edge.
        if resp.hovered() {
            let (scroll, shift, hover) = ui.input(|i| (i.raw_scroll_delta, i.modifiers.shift, i.pointer.hover_pos()));
            let d = if scroll.y.abs() > scroll.x.abs() { scroll.y } else { scroll.x };
            if d.abs() > 0.0 {
                if shift || scroll.x.abs() > scroll.y.abs() {
                    let move_by = -(d as f64) / rect.width() as f64 * span;
                    let na = (a + move_by).clamp(0.0, (dur - span).max(0.0));
                    self.cut.view = (na, na + span);
                } else if let Some(p) = hover {
                    self.cut_zoom(if d > 0.0 { 0.8 } else { 1.25 }, Some(t_of(p.x)));
                }
            }
        }
        let edge_hit = |pos: egui::Pos2, segs: &[cut::Segment]| -> Option<Drag> {
            if !row.expand(4.0).contains(pos) {
                return None;
            }
            for (i, s) in segs.iter().enumerate() {
                if (x_of(s.start) - pos.x).abs() < 6.0 {
                    return Some(Drag::Start(i));
                }
                if (x_of(s.end) - pos.x).abs() < 6.0 {
                    return Some(Drag::End(i));
                }
            }
            None
        };
        if let Some(p) = resp.hover_pos() {
            if edge_hit(p, &self.cut.segs.list).is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
            }
        }
        if resp.drag_started() {
            if let Some(p) = resp.interact_pointer_pos() {
                self.cut.drag = Some(match edge_hit(p, &self.cut.segs.list) {
                    Some(d) => {
                        self.cut.segs.checkpoint();
                        d
                    }
                    None => Drag::Playhead,
                });
            }
        }
        if let (Some(d), Some(p)) = (self.cut.drag, resp.interact_pointer_pos()) {
            let t = t_of(p.x).clamp(0.0, dur);
            // Edges snap to keyframes when Shift is held.
            let snap = |t: f64| if ui.input(|i| i.modifiers.shift) { media::key_nearest(&keys, t).unwrap_or(t) } else { media::frame_at(&self.cut.index.frames, t).unwrap_or(t) };
            match d {
                Drag::Playhead => {
                    self.cut_pause();
                    self.cut.pos = t;
                }
                Drag::Start(i) => {
                    let t = snap(t);
                    if let Some(s) = self.cut.segs.list.get_mut(i) {
                        if t < s.end - cut::MIN_LEN {
                            s.start = t;
                            self.cut.pos = t;
                        }
                    }
                    self.cut.segs.selected = Some(i);
                }
                Drag::End(i) => {
                    let t = snap(t);
                    if let Some(s) = self.cut.segs.list.get_mut(i) {
                        if t > s.start + cut::MIN_LEN {
                            s.end = t;
                            self.cut.pos = t;
                        }
                    }
                    self.cut.segs.selected = Some(i);
                }
            }
        }
        if resp.drag_stopped() {
            self.cut.drag = None;
        }
        if resp.clicked() {
            if let Some(p) = resp.interact_pointer_pos() {
                let t = t_of(p.x).clamp(0.0, dur);
                if row.contains(p) {
                    self.cut.segs.selected = self.cut.segs.list.iter().position(|s| t >= s.start && t <= s.end);
                }
                self.cut_seek(t);
            }
        }
        // Keep the playhead in view while playing.
        if self.cut.playback.is_some() && (self.cut.pos > b || self.cut.pos < a) {
            let na = (self.cut.pos - span * 0.1).clamp(0.0, (dur - span).max(0.0));
            self.cut.view = (na, na + span);
        }
    }

    fn cut_side(&mut self, ui: &mut egui::Ui) {
        let dur = self.cut.duration();
        ui.horizontal(|ui| {
            ui.label(RichText::new("Parts").size(16.0).strong());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(self.cut.segs.can_redo(), egui::Button::new("Redo").small()).on_hover_text("Redo (Ctrl+Y)").clicked() {
                    self.cut_undo(true);
                }
                if ui.add_enabled(self.cut.segs.can_undo(), egui::Button::new("Undo").small()).on_hover_text("Undo (Ctrl+Z)").clicked() {
                    self.cut_undo(false);
                }
            });
        });
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.cut.keep_mode, KeepMode::Keep, "Keep marked parts").on_hover_text("Export what is marked");
            ui.selectable_value(&mut self.cut.keep_mode, KeepMode::Remove, "Cut marked parts out").on_hover_text("Export everything except what is marked");
        });
        if self.cut.segs.list.is_empty() {
            ui.add_space(6.0);
            ui.label(RichText::new("No parts yet. Go to where a part starts and press I, then to its end and press O.").weak());
        }
        let mut action: Option<(usize, &str)> = None;
        let mut rename: Option<(usize, String)> = None;
        let mut seek = None;
        let n = self.cut.segs.list.len();
        for i in 0..n {
            let s = self.cut.segs.list[i].clone();
            let sel = self.cut.segs.selected == Some(i);
            let col = PART_COLORS[i % PART_COLORS.len()];
            let frame = egui::Frame::new()
                .fill(if sel { col.gamma_multiply(0.16) } else { Color32::TRANSPARENT })
                .stroke(egui::Stroke::new(1.0_f32, if sel { col } else { ui.visuals().widgets.noninteractive.bg_stroke.color }))
                .corner_radius(6)
                .inner_margin(egui::Margin::same(6));
            let r = frame.show(ui, |ui| {
                ui.horizontal(|ui| {
                    let mut inc = s.include;
                    if ui.checkbox(&mut inc, "").on_hover_text("Include in the export").changed() {
                        action = Some((i, "toggle"));
                    }
                    let (dot, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter().circle_filled(dot.center(), 5.0, col);
                    let mut name = s.name.clone();
                    let te = ui.add(egui::TextEdit::singleline(&mut name).desired_width(130.0));
                    if te.changed() {
                        rename = Some((i, name));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("🗙").on_hover_text("Remove (Delete)").clicked() {
                            action = Some((i, "remove"));
                        }
                        if ui.add_enabled(i + 1 < n, egui::Button::new("⏷").small()).on_hover_text("Later in the export").clicked() {
                            action = Some((i, "down"));
                        }
                        if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).on_hover_text("Earlier in the export").clicked() {
                            action = Some((i, "up"));
                        }
                    });
                });
                ui.horizontal(|ui| {
                    if ui.link(RichText::new(clock(s.start)).monospace()).on_hover_text("Go to the start").clicked() {
                        seek = Some((i, s.start));
                    }
                    ui.label("→");
                    if ui.link(RichText::new(clock(s.end)).monospace()).on_hover_text("Go to the end").clicked() {
                        seek = Some((i, s.end));
                    }
                    ui.label(RichText::new(engine::fmt_clock(s.len())).weak());
                    if sel {
                        if ui.small_button("[ here").on_hover_text("Start at the playhead").clicked() {
                            action = Some((i, "start"));
                        }
                        if ui.small_button("here ]").on_hover_text("End at the playhead").clicked() {
                            action = Some((i, "end"));
                        }
                    }
                });
                if self.cut.mode == CutMode::Keyframe && self.cut.keep_mode == KeepMode::Keep && !self.cut.index.keyframes.is_empty() {
                    let k = cut::real_start(&self.cut.index.keyframes, s.start);
                    if s.start - k > 0.002 {
                        ui.label(RichText::new(format!("⚠ Lossless starts at {} (keyframe, {:.2} s earlier)", clock(k), s.start - k)).color(WARN).size(11.0));
                    }
                }
            });
            if r.response.interact(egui::Sense::click()).clicked() {
                self.cut.segs.selected = Some(i);
            }
        }
        if let Some((i, t)) = seek {
            self.cut.segs.selected = Some(i);
            self.cut_seek(t);
        }
        if let Some((i, name)) = rename {
            self.cut.segs.rename(i, &name);
        }
        if let Some((i, what)) = action {
            let pos = self.cut.shown_time();
            let end = self.cut.end_time();
            match what {
                "toggle" => self.cut.segs.toggle(i),
                "remove" => self.cut.segs.remove(i),
                "up" => self.cut.segs.move_by(i, -1),
                "down" => self.cut.segs.move_by(i, 1),
                "start" if !self.cut.segs.set_start(i, pos) => {
                    self.message = Some(("The start must be before the end".into(), WARN));
                }
                "end" if !self.cut.segs.set_end(i, end, dur) => {
                    self.message = Some(("The end must be after the start".into(), WARN));
                }
                _ => {}
            }
        }
        ui.horizontal_wrapped(|ui| {
            let has = !self.cut.segs.list.is_empty();
            if ui.add_enabled(has, egui::Button::new("Invert")).on_hover_text("Mark the parts between the marked parts instead").clicked() {
                self.cut.segs.invert(dur);
            }
            if ui.add_enabled(has, egui::Button::new("Sort by time")).clicked() {
                self.cut.segs.sort_by_time();
            }
            if ui
                .add_enabled(has && !self.cut.index.keyframes.is_empty(), egui::Button::new("🔑 Snap starts to keyframes"))
                .on_hover_text("Move every start back to its keyframe: a lossless export is then exactly what is marked")
                .clicked()
            {
                let keys = self.cut.index.keyframes.clone();
                self.cut.segs.snap_to_keyframes(&keys);
            }
            if ui.add_enabled(has, egui::Button::new("Clear")).clicked() {
                self.cut.segs.clear();
            }
        });
        let parts = self.cut.export_parts();
        let total: f64 = parts.iter().map(|p| p.len()).sum();
        ui.label(RichText::new(format!("Export: {} part(s), {} of {}", parts.len(), engine::fmt_clock(total), engine::fmt_clock(dur))).strong());

        ui.add_space(8.0);
        ui.separator();
        ui.label(RichText::new("Export").size(16.0).strong());
        let smart_ok = self.cut.details.as_ref().map(|d| cut::smart_cut_possible(d, &self.cut.index)).unwrap_or(false);
        ui.radio_value(&mut self.cut.mode, CutMode::Keyframe, "Lossless (no re-encoding)").on_hover_text("Instant and perfect quality. A part starts on the keyframe at or before its start.");
        ui.add_enabled_ui(smart_ok, |ui| {
            ui.radio_value(&mut self.cut.mode, CutMode::Smart, "Smart cut (exact start, beta)")
                .on_hover_text("Re-encodes only from the start to the next keyframe (H.264 and HEVC) and copies the rest. Some players may show a short glitch where the two meet.")
                .on_disabled_hover_text(if self.cut.index.open_gop { "Not for this video: its keyframes lean on the pictures before them (open GOP)" } else { "Needs H.264 or HEVC video" });
        });
        let fmt_name = self.current.name.clone();
        ui.radio_value(&mut self.cut.mode, CutMode::Exact, format!("Re-encode exactly: {}", fmt_name))
            .on_hover_text("Uses the format chosen in Convert, with the graphics card when it can. Exact but slower; one sound track.");
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.cut.joining, Joining::OneFile, "One file (parts joined)");
            ui.selectable_value(&mut self.cut.joining, Joining::PerPart, "One file per part");
        });
        if self.cut.mode != CutMode::Exact && self.cut.joining == Joining::OneFile && self.cut.index.open_gop && parts.len() > 1 {
            ui.label(RichText::new(format!("⚠ {}", cut::OPEN_GOP_NOTE)).color(WARN).size(11.0));
        }
        if self.cut.mode != CutMode::Exact {
            ui.horizontal(|ui| {
                ui.label("Container");
                let cur = self.cut.container.unwrap_or(Container::Mkv);
                let own_type = self.cut.details.as_ref().zip(self.cut.path.as_ref()).and_then(|(d, p)| cut::sound_type(d, p));
                let own_label = |e: &str| format!("{} (as it is)", e.to_uppercase());
                // `None` = the sound file's own type.
                let mut sel = if self.cut.sound_ext.is_some() { None } else { Some(cur) };
                let before = sel;
                let shown = self.cut.sound_ext.as_deref().map(own_label).unwrap_or_else(|| cur.label().to_string());
                egui::ComboBox::from_id_salt("cut-container").selected_text(shown).width(200.0).show_ui(ui, |ui| {
                    if let Some(e) = &own_type {
                        ui.selectable_value(&mut sel, None, own_label(e));
                    }
                    for c in CONTAINERS {
                        ui.selectable_value(&mut sel, Some(c), c.label());
                    }
                });
                if sel != before {
                    self.cut.sound_ext = if sel.is_none() { own_type } else { None };
                    self.cut.container = sel.or(self.cut.container);
                }
            });
            if self.cut.joining == Joining::OneFile && self.cut.sound_ext.is_none() {
                ui.checkbox(&mut self.cut.chapters, "Chapters named after the parts");
            }
            // Tracks to keep.
            if let Some(d) = self.cut.details.clone() {
                ui.label(RichText::new("Tracks").strong());
                let c = self.cut.container.unwrap_or(Container::Mkv);
                for s in d.streams.iter().filter(|s| s.kind != Kind::Data) {
                    let mut on = self.cut.keep.contains(&s.index);
                    let mut label = format!("{} {} {}", s.kind.icon(), s.codec_name(), s.details());
                    if !s.lang.is_empty() {
                        label.push_str(&format!(" [{}]", s.lang));
                    }
                    if !s.title.is_empty() {
                        label.push_str(&format!(" {}", s.title));
                    }
                    ui.horizontal(|ui| {
                        if ui.checkbox(&mut on, "").changed() {
                            if on {
                                self.cut.keep.push(s.index);
                            } else {
                                self.cut.keep.retain(|i| *i != s.index);
                            }
                        }
                        colored(ui, &label, ui.visuals().text_color());
                        match media::fit(c, s) {
                            media::Fit::No(why) if on => {
                                ui.label(RichText::new("⚠").color(WARN)).on_hover_text(why);
                            }
                            media::Fit::Convert { note, .. } if on => {
                                ui.label(RichText::new("ℹ").color(ACCENT)).on_hover_text(note);
                            }
                            _ => {}
                        }
                    });
                }
            }
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label("Save to");
            let label = match &self.cut.out_dir {
                Some(d) => file_name(d),
                None => "next to the original".into(),
            };
            colored(ui, &label, ui.visuals().text_color());
            if ui.small_button("📂").on_hover_text("Choose a folder").clicked() {
                if let Some(d) = rfd::FileDialog::new().pick_folder() {
                    self.cut.out_dir = Some(d);
                }
            }
            if self.cut.out_dir.is_some() && ui.small_button("🔄").on_hover_text("Next to the original").clicked() {
                self.cut.out_dir = None;
            }
        });
        ui.add_space(6.0);
        let b = egui::Button::new(RichText::new("💾  Export").size(17.0).strong().color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(ui.available_width(), 40.0));
        if ui.add_enabled(!parts.is_empty(), b).on_hover_text("Ctrl+E").clicked() {
            self.cut_export();
        }
        ui.add_space(6.0);
        ui.label(RichText::new(KEYS_HELP).weak().size(11.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playing_the_parts_follows_the_export_order() {
        let p = |a: f64, b: f64| cut::Segment::new(a, b, "x");
        // Later part first, then two that overlap, then one that touches the last.
        let parts = [p(20.0, 25.0), p(5.0, 10.0), p(8.0, 12.0), p(12.0, 14.0)];
        assert_eq!(follow_parts(&parts, Some(0), 22.0), Follow::Stay(0));
        assert_eq!(follow_parts(&parts, Some(0), 25.0), Follow::Jump(1));
        assert_eq!(follow_parts(&parts, Some(1), 9.0), Follow::Stay(1), "also inside the next part");
        assert_eq!(follow_parts(&parts, Some(1), 10.01), Follow::Jump(2), "the overlap is played twice, as exported");
        assert_eq!(follow_parts(&parts, Some(2), 12.0), Follow::Stay(3));
        assert_eq!(follow_parts(&parts, Some(3), 14.0), Follow::Stop);
        assert_eq!(follow_parts(&parts, None, 6.0), Follow::Stay(1));
        assert_eq!(follow_parts(&parts, None, 15.0), Follow::Jump(0));
        assert_eq!(follow_parts(&parts, None, 30.0), Follow::Stop);
        assert_eq!(follow_parts(&[], Some(0), 1.0), Follow::Stop);
    }
}
