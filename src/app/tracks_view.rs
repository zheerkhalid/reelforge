//! The Tracks workspace: edit a file's tracks and write a new file (mux),
//! save tracks on their own (demux), split a file into parts, join files.

use super::*;
use crate::media::{self, Chapter, Container, Details, Fit, Kind, PacketIndex, CONTAINERS, LANGUAGES};
use crate::mux::{self, Chapters, Input, MuxJob, SplitBy, Track};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum TracksTab {
    Mux,
    Split,
    Join,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum SplitKind {
    Size,
    Duration,
    Parts,
    Chapters,
    Times,
}

/// A file that was read: for which main file, what for, and what is in it.
type Arrival = (u64, Purpose, PathBuf, Details);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Purpose {
    Main,
    AddTracks,
    Join,
}

pub(super) struct TracksState {
    pub tab: TracksTab,
    pub inputs: Vec<Input>,
    pub tracks: Vec<Track>,
    pub attach: Vec<PathBuf>,
    pub chapters: Chapters,
    pub container: Container,
    pub out_name: String,
    pub out_dir: Option<PathBuf>,
    inbox: Arc<Mutex<Vec<Arrival>>>,
    /// Counts the main files opened: results for an earlier one are dropped.
    round: u64,
    /// The main file is still being read; tracks that were read faster wait here.
    main_pending: bool,
    early: Vec<(PathBuf, Details)>,
    pending: usize,
    pub index: Option<PacketIndex>,
    index_inbox: Arc<Mutex<Option<(PathBuf, PacketIndex)>>>,
    index_loading: bool,
    pub split_kind: SplitKind,
    pub size_mb: f64,
    pub split_dur: String,
    pub split_parts: u32,
    pub split_times: String,
    pub split_container: Option<Container>,
    pub join: Vec<(PathBuf, Option<Details>)>,
    pub join_container: Option<Container>,
    pub join_name: String,
}

impl Default for TracksState {
    fn default() -> Self {
        TracksState {
            tab: TracksTab::Mux,
            inputs: vec![],
            tracks: vec![],
            attach: vec![],
            chapters: Chapters::Keep,
            container: Container::Mkv,
            out_name: String::new(),
            out_dir: None,
            inbox: Arc::new(Mutex::new(vec![])),
            round: 0,
            main_pending: false,
            early: vec![],
            pending: 0,
            index: None,
            index_inbox: Arc::new(Mutex::new(None)),
            index_loading: false,
            split_kind: SplitKind::Size,
            size_mb: 1950.0,
            split_dur: "10:00".into(),
            split_parts: 2,
            split_times: String::new(),
            split_container: None,
            join: vec![],
            join_container: None,
            join_name: String::new(),
        }
    }
}

impl TracksState {
    fn main(&self) -> Option<&Input> {
        self.inputs.first()
    }
    fn main_path(&self) -> Option<PathBuf> {
        self.main().map(|i| i.path.clone())
    }
    fn out_dir_for(&self, p: &Path) -> PathBuf {
        self.out_dir.clone().or_else(|| p.parent().map(|d| d.to_path_buf())).unwrap_or_default()
    }
    fn output(&self) -> Option<PathBuf> {
        let main = self.main()?;
        let name = format!("{}.{}", crate::cut::safe_name(self.out_name.trim()), self.container.ext());
        Some(self.out_dir_for(&main.path).join(name))
    }
    pub fn job(&self) -> Option<MuxJob> {
        Some(MuxJob { inputs: self.inputs.clone(), tracks: self.tracks.clone(), attach: self.attach.clone(), chapters: self.chapters.clone(), container: self.container, output: self.output()? })
    }
    fn split_by(&self) -> Option<SplitBy> {
        Some(match self.split_kind {
            SplitKind::Size => SplitBy::Size((self.size_mb * 1024.0 * 1024.0) as u64),
            SplitKind::Duration => SplitBy::Duration(engine::parse_clock(&self.split_dur)?),
            SplitKind::Parts => SplitBy::Parts(self.split_parts),
            SplitKind::Chapters => SplitBy::Chapters,
            SplitKind::Times => SplitBy::Times(self.split_times.split([',', ';', ' ', '\n']).filter(|x| !x.trim().is_empty()).filter_map(engine::parse_clock).collect()),
        })
    }
}

fn kind_color(k: Kind) -> Color32 {
    match k {
        Kind::Video => Color32::from_rgb(47, 124, 246),
        Kind::Audio => Color32::from_rgb(52, 199, 89),
        Kind::Subtitle => Color32::from_rgb(255, 159, 10),
        Kind::Attachment => Color32::from_rgb(175, 82, 222),
        Kind::Data => Color32::GRAY,
    }
}

impl App {
    fn tracks_probe(&mut self, purpose: Purpose, path: PathBuf) {
        self.tracks.pending += 1;
        let (inbox, ctx, round) = (self.tracks.inbox.clone(), self.ctx.clone(), self.tracks.round);
        if !self.live {
            return;
        }
        std::thread::spawn(move || {
            let d = if purpose == Purpose::Join { media::inspect_for_join(&path) } else { media::inspect(&path) };
            inbox.lock().unwrap().push((round, purpose, path, d));
            ctx.request_repaint();
        });
    }

    pub(super) fn tracks_open_main(&mut self, path: PathBuf) {
        self.tracks.inputs.clear();
        self.tracks.tracks.clear();
        self.tracks.attach.clear();
        self.tracks.chapters = Chapters::Keep;
        self.tracks.index = None;
        self.tracks.index_loading = false;
        self.tracks.round += 1;
        self.tracks.main_pending = true;
        self.tracks.early.clear();
        self.tracks_probe(Purpose::Main, path);
    }

    /// Dropped files: the main file, tracks to add, or files to join.
    pub(super) fn tracks_drop(&mut self, files: Vec<PathBuf>) {
        let files: Vec<PathBuf> = files.into_iter().filter(|p| p.is_file()).collect();
        match self.tracks.tab {
            TracksTab::Join => {
                for f in files {
                    self.tracks.join.push((f.clone(), None));
                    self.tracks_probe(Purpose::Join, f);
                }
            }
            _ => {
                let mut files = files;
                if self.tracks.inputs.is_empty() && !self.tracks.main_pending && !files.is_empty() {
                    // A film dropped together with its subtitles, fonts or chapters is the main file.
                    let side = |p: &PathBuf| is_subtitle(p) || !is_media(p);
                    let i = files.iter().position(|p| !side(p)).unwrap_or(0);
                    let main = files.remove(i);
                    self.tracks_open_main(main);
                }
                for f in files {
                    self.tracks_add_file(f);
                }
            }
        }
    }

    fn tracks_add_file(&mut self, f: PathBuf) {
        let ext = f.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
        if matches!(ext.as_str(), "ttf" | "otf" | "ttc" | "woff" | "woff2" | "jpg" | "jpeg" | "png" | "nfo") {
            self.tracks.attach.push(f);
            return;
        }
        if matches!(ext.as_str(), "txt" | "xml" | "chapters") {
            self.tracks_load_chapters(&f);
            return;
        }
        self.tracks_probe(Purpose::AddTracks, f);
    }

    fn tracks_load_chapters(&mut self, f: &Path) {
        let dur = self.tracks.main().map(|m| m.details.duration).unwrap_or(0.0);
        let text = std::fs::read(f).map(|b| String::from_utf8_lossy(&b).to_string()).unwrap_or_default();
        let list = media::parse_chapters(&text, dur);
        if list.is_empty() {
            self.message = Some(("No chapters found in that file".into(), WARN));
        } else {
            self.message = Some((format!("{} chapters read", list.len()), GOOD));
            self.tracks.chapters = Chapters::Replace(list);
        }
    }

    pub(super) fn tracks_probe_join(&mut self) {
        let missing: Vec<PathBuf> = self.tracks.join.iter().filter(|(_, d)| d.is_none()).map(|(p, _)| p.clone()).collect();
        for p in missing {
            self.tracks_probe(Purpose::Join, p);
        }
    }

    /// Takes a read file in straight away (tests).
    #[cfg(test)]
    pub(super) fn tracks_take(&mut self, purpose_main: bool, path: PathBuf, d: Details) {
        self.tracks_arrived(if purpose_main { Purpose::Main } else { Purpose::AddTracks }, path, d);
    }

    fn tracks_arrived(&mut self, purpose: Purpose, path: PathBuf, d: Details) {
        match purpose {
            Purpose::Main => {
                self.tracks.main_pending = false;
                if !d.ok {
                    self.message = Some((format!("Can't read {}: {}", file_name(&path), d.error), BAD));
                    return;
                }
                let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                self.tracks.container = Container::from_path(&path).unwrap_or(Container::Mkv);
                self.tracks.out_name = format!("{} (tracks)", stem);
                self.tracks.tracks = mux::tracks_of(0, &d);
                self.tracks.inputs = vec![Input { path: path.clone(), details: d, delay: 0.0 }];
                if self.tracks.join.is_empty() {
                    self.tracks.join.push((path.clone(), self.tracks.inputs[0].details.clone().into()));
                }
                if self.tracks.join_name.is_empty() {
                    self.tracks.join_name = format!("{} (joined)", stem);
                }
                for (path, d) in std::mem::take(&mut self.tracks.early) {
                    self.tracks_arrived(Purpose::AddTracks, path, d);
                }
            }
            Purpose::AddTracks => {
                if self.tracks.main_pending {
                    self.tracks.early.push((path, d));
                    return;
                }
                if self.tracks.inputs.is_empty() {
                    self.tracks_arrived(Purpose::Main, path, d);
                    return;
                }
                if !d.ok {
                    self.message = Some((format!("No tracks in {}", file_name(&path)), WARN));
                    return;
                }
                let n = self.tracks.inputs.len();
                let mut new = mux::tracks_of(n, &d);
                // Added tracks are never made default by themselves.
                for t in new.iter_mut() {
                    t.default = false;
                    if t.lang.is_empty() {
                        t.lang = guess_lang(&path);
                    }
                    if t.stream.kind == Kind::Video {
                        t.keep = false;
                    }
                }
                self.message = Some((format!("Added {} track(s) from {}", new.len(), file_name(&path)), GOOD));
                self.tracks.tracks.extend(new);
                self.tracks.inputs.push(Input { path, details: d, delay: 0.0 });
            }
            Purpose::Join => {
                if let Some(e) = self.tracks.join.iter_mut().find(|(p, d)| *p == path && d.is_none()) {
                    e.1 = Some(d);
                }
                if self.tracks.join_name.is_empty() {
                    self.tracks.join_name = format!("{} (joined)", path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
                }
            }
        }
    }

    pub(super) fn tracks_poll(&mut self) {
        let arrived: Vec<_> = std::mem::take(&mut *self.tracks.inbox.lock().unwrap());
        for (round, purpose, path, d) in arrived {
            self.tracks.pending = self.tracks.pending.saturating_sub(1);
            if purpose != Purpose::Join && round != self.tracks.round {
                continue;
            }
            self.tracks_arrived(purpose, path, d);
        }
        if let Some((path, idx)) = self.tracks.index_inbox.lock().unwrap().take() {
            if Some(path) == self.tracks.main_path() {
                self.tracks.index = Some(idx);
                self.tracks.index_loading = false;
            }
        }
        // Splitting needs the keyframes (and, by size, where the bytes are).
        if self.workspace == Workspace::Tracks && self.tracks.tab == TracksTab::Split && self.tracks.index.is_none() && !self.tracks.index_loading && self.live {
            if let Some((p, v, start)) = self.tracks.main().map(|m| (m.path.clone(), m.details.video().map(|v| v.index), m.details.start)) {
                self.tracks.index_loading = true;
                let (inbox, ctx) = (self.tracks.index_inbox.clone(), self.ctx.clone());
                std::thread::spawn(move || {
                    let idx = media::scan_packets(&p, v, start);
                    *inbox.lock().unwrap() = Some((p, idx));
                    ctx.request_repaint();
                });
            }
        }
    }

    pub(super) fn tracks_ready(&self) -> bool {
        self.tracks.pending == 0 && (self.tracks.tab != TracksTab::Split || self.tracks.index.is_some() || self.tracks.inputs.is_empty()) && self.tracks.join.iter().all(|j| j.1.is_some())
    }

    fn tracks_pick_main(&mut self) {
        if let Some(f) = rfd::FileDialog::new().add_filter("Video and audio", MEDIA_EXT).add_filter("All files", &["*"]).pick_file() {
            self.tracks_open_main(f);
        }
    }

    pub(super) fn tracks_toolbar(&mut self, ui: &mut egui::Ui) {
        let big = |t: &str| egui::Button::new(RichText::new(t).size(14.0)).min_size(egui::vec2(0.0, 30.0));
        if ui.add(big("📂  Open file")).on_hover_text("The file whose tracks you edit, save or split").clicked() {
            self.tracks_pick_main();
        }
        ui.add_space(8.0);
        for (t, label) in [(TracksTab::Mux, "Tracks & mux"), (TracksTab::Split, "Split"), (TracksTab::Join, "Join")] {
            ui.selectable_value(&mut self.tracks.tab, t, RichText::new(label).size(14.0));
        }
    }

    pub(super) fn tracks_ui(&mut self, ctx: &egui::Context) {
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::O)) && self.confirm.is_none() && !ctx.wants_keyboard_input() {
            self.tracks_pick_main();
        }
        egui::CentralPanel::default().show(ctx, |ui| match self.tracks.tab {
            TracksTab::Mux => self.tracks_mux_ui(ui),
            TracksTab::Split => self.tracks_split_ui(ui),
            TracksTab::Join => self.tracks_join_ui(ui),
        });
    }

    fn tracks_empty(&mut self, ui: &mut egui::Ui, what: &str) {
        ui.vertical_centered(|ui| {
            ui.add_space(ui.available_height() * 0.28);
            ui.label(RichText::new("🎞").size(52.0).color(ACCENT));
            ui.label(RichText::new(what).size(20.0).strong());
            ui.label(RichText::new("Open or drop a video (MKV, MP4, MOV, …). Nothing is changed in it: every job writes a new file.").weak());
            ui.add_space(10.0);
            if self.tracks.pending > 0 {
                ui.spinner();
            } else if ui.add(egui::Button::new(RichText::new("📂  Open file").size(16.0)).min_size(egui::vec2(180.0, 36.0))).clicked() {
                self.tracks_pick_main();
            }
        });
    }

    fn tracks_file_header(&mut self, ui: &mut egui::Ui) {
        let Some(m) = self.tracks.main() else { return };
        let d = &m.details;
        ui.horizontal(|ui| {
            colored(ui, &file_name(&m.path), ui.visuals().strong_text_color());
            let fmt = d.format.split(',').next().unwrap_or("").to_uppercase();
            ui.label(
                RichText::new(format!(
                    "{} · {} · {} · {} video, {} audio, {} subtitles, {} attachments, {} chapters",
                    fmt,
                    engine::fmt_time(d.duration),
                    engine::fmt_bytes(d.size),
                    d.streams.iter().filter(|s| s.kind == Kind::Video && !s.cover).count(),
                    d.count(Kind::Audio),
                    d.count(Kind::Subtitle),
                    d.count(Kind::Attachment) + d.streams.iter().filter(|s| s.cover).count(),
                    d.chapters.len()
                ))
                .weak(),
            );
        });
    }

    // ------------------------------------------------------------ tracks & mux

    #[allow(clippy::needless_range_loop)]
    fn tracks_mux_ui(&mut self, ui: &mut egui::Ui) {
        if self.tracks.inputs.is_empty() {
            self.tracks_empty(ui, "Tracks, languages, chapters and containers");
            return;
        }
        self.tracks_file_header(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("➕ Add tracks from a file…").on_hover_text("Sound, subtitles (.srt, .ass, .vtt) or another video's tracks").clicked() {
                if let Some(files) = rfd::FileDialog::new().add_filter("Media and subtitles", &[MEDIA_EXT, &["srt", "ass", "ssa", "vtt", "sup", "mks"]].concat()).pick_files() {
                    for f in files {
                        self.tracks_add_file(f);
                    }
                }
            }
            if ui.button("📎 Attach a file…").on_hover_text("Fonts for ASS subtitles, a cover picture (MKV only)").clicked() {
                if let Some(files) = rfd::FileDialog::new().add_filter("Fonts and pictures", &["ttf", "otf", "ttc", "woff", "woff2", "jpg", "jpeg", "png", "txt", "nfo"]).pick_files() {
                    self.tracks.attach.extend(files);
                }
            }
            let main_path = self.tracks.main_path().unwrap_or_default();
            let d = self.tracks.main().map(|m| m.details.clone()).unwrap_or_default();
            if ui.button("💾 Save every track separately").on_hover_text("Demux: each track (and the chapters) into its own file, next to the original").clicked() {
                let all: Vec<usize> = d.streams.iter().filter(|s| s.kind != Kind::Data).map(|s| s.index).collect();
                let out = self.tracks.out_dir_for(&main_path);
                match mux::plan_extract(&main_path, &d, &all, true, &out, false) {
                    Ok(op) => self.queue_ops(vec![op], &[]),
                    Err(e) => self.message = Some((e, WARN)),
                }
            }
        });
        ui.add_space(6.0);

        let container = self.tracks.container;
        let mut actions: Vec<(usize, &str)> = Vec::new();
        let n = self.tracks.tracks.len();
        let job_for_refs = self.tracks.job();
        egui::ScrollArea::vertical().id_salt("tracks-table").max_height((ui.available_height() - 250.0).max(160.0)).show(ui, |ui| {
            egui::Grid::new("tracks-grid").striped(true).num_columns(11).spacing([10.0, 6.0]).show(ui, |ui| {
                for h in ["Keep", "Order", "Track", "Codec", "Details", "Language", "Title", "Default", "Forced", "", ""] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                for i in 0..n {
                    let t = self.tracks.tracks[i].clone();
                    let mut t2 = t.clone();
                    ui.checkbox(&mut t2.keep, "");
                    ui.horizontal(|ui| {
                        if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).clicked() {
                            actions.push((i, "up"));
                        }
                        if ui.add_enabled(i + 1 < n, egui::Button::new("⏷").small()).clicked() {
                            actions.push((i, "down"));
                        }
                    });
                    let src = match &job_for_refs {
                        Some(j) => mux::track_ref(j, &t),
                        None => format!("#{}", t.stream.index),
                    };
                    let kind_label = if t.stream.cover { "Cover".to_string() } else { t.stream.kind.label().to_string() };
                    let lab = ui.label(RichText::new(format!("{} {} {}", t.stream.kind.icon(), kind_label, src)).color(kind_color(t.stream.kind)).strong());
                    if t.input > 0 {
                        lab.on_hover_text("Added from another file");
                    }
                    ui.label(t.stream.codec_name());
                    let det = if t.stream.kind == Kind::Attachment { t.stream.filename.clone() } else { t.stream.details() };
                    colored(ui, &det, ui.visuals().weak_text_color());
                    if t.stream.kind == Kind::Attachment || t.stream.cover {
                        ui.label("");
                        ui.label("");
                        ui.label("");
                        ui.label("");
                    } else {
                        ui.horizontal(|ui| {
                            let r = ui.add(egui::TextEdit::singleline(&mut t2.lang).desired_width(44.0).hint_text("und"));
                            if r.lost_focus() {
                                t2.lang = media::normalize_language(&t2.lang);
                            }
                            egui::ComboBox::from_id_salt(("lang", i)).selected_text(if t2.lang.is_empty() { String::new() } else { media::language_name(&t2.lang) }).width(110.0).show_ui(ui, |ui| {
                                for (code, name) in LANGUAGES {
                                    ui.selectable_value(&mut t2.lang, code.to_string(), *name);
                                }
                            });
                        });
                        bidi::text_edit_fixed(ui, &mut t2.title, 190.0, "title");
                        ui.checkbox(&mut t2.default, "").on_hover_text("Players pick this track first");
                        ui.checkbox(&mut t2.forced, "").on_hover_text("Shown even when subtitles are off (foreign-language lines)");
                    }
                    // Does it fit the container?
                    match media::fit(container, &t.stream) {
                        Fit::No(why) if t2.keep => {
                            ui.label(RichText::new("⚠ won't fit").color(BAD)).on_hover_text(why);
                        }
                        Fit::Convert { note, .. } if t2.keep => {
                            ui.label(RichText::new("ℹ converted").color(ACCENT)).on_hover_text(note);
                        }
                        _ if t2.edited() => {
                            ui.label(RichText::new("edited").color(GOOD));
                        }
                        _ => {
                            ui.label("");
                        }
                    }
                    ui.horizontal(|ui| {
                        if t.input == 0 {
                            if ui.small_button("💾 Save").on_hover_text("Save this track on its own").clicked() {
                                actions.push((i, "extract"));
                            }
                        } else if ui.small_button("🗙").on_hover_text("Take this added track away").clicked() {
                            actions.push((i, "remove"));
                        }
                    });
                    ui.end_row();
                    if t2 != t {
                        self.tracks.tracks[i] = t2;
                    }
                }
            });
            // Delays of added files.
            let extra: Vec<usize> = (1..self.tracks.inputs.len()).collect();
            if !extra.is_empty() {
                ui.add_space(6.0);
                for k in extra {
                    ui.horizontal(|ui| {
                        let name = file_name(&self.tracks.inputs[k].path);
                        colored(ui, &format!("Added: {}", name), ui.visuals().text_color());
                        ui.label("delay");
                        let mut ms = self.tracks.inputs[k].delay * 1000.0;
                        if ui
                            .add(egui::DragValue::new(&mut ms).speed(10.0).suffix(" ms").range(-600_000.0..=600_000.0))
                            .on_hover_text("Moves this file's tracks later (or earlier, negative) to line them up")
                            .changed()
                        {
                            self.tracks.inputs[k].delay = ms / 1000.0;
                        }
                    });
                }
            }
        });
        for (i, what) in actions {
            match what {
                "up" if i > 0 => self.tracks.tracks.swap(i, i - 1),
                "down" if i + 1 < self.tracks.tracks.len() => self.tracks.tracks.swap(i, i + 1),
                "remove" => {
                    self.tracks.tracks.remove(i);
                }
                "extract" => {
                    let (path, d) = match self.tracks.main() {
                        Some(m) => (m.path.clone(), m.details.clone()),
                        None => continue,
                    };
                    let idx = self.tracks.tracks[i].stream.index;
                    let out = self.tracks.out_dir_for(&path);
                    match mux::plan_extract(&path, &d, &[idx], false, &out, false) {
                        Ok(op) => self.queue_ops(vec![op], &[]),
                        Err(e) => self.message = Some((e, WARN)),
                    }
                }
                _ => {}
            }
        }

        ui.separator();
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.label(RichText::new("Chapters and attachments").strong());
            let main_ch = self.tracks.main().map(|m| m.details.chapters.clone()).unwrap_or_default();
            ui.horizontal(|ui| {
                let keep = self.tracks.chapters == Chapters::Keep;
                if ui.selectable_label(keep, format!("Keep ({})", main_ch.len())).clicked() {
                    self.tracks.chapters = Chapters::Keep;
                }
                if ui.selectable_label(self.tracks.chapters == Chapters::Remove, "Remove").clicked() {
                    self.tracks.chapters = Chapters::Remove;
                }
                let from = matches!(self.tracks.chapters, Chapters::Replace(_));
                if ui.selectable_label(from, "From a file…").on_hover_text("FFmpeg chapter file, OGM (CHAPTER01=…) or lines such as 00:01:30 Title").clicked() {
                    if let Some(f) = rfd::FileDialog::new().add_filter("Chapter list", &["txt", "chapters", "ffmeta"]).pick_file() {
                        self.tracks_load_chapters(&f);
                    }
                }
            });
            let shown: Vec<Chapter> = match &self.tracks.chapters {
                Chapters::Keep => main_ch,
                Chapters::Replace(l) => l.clone(),
                Chapters::Remove => vec![],
            };
            if !shown.is_empty() {
                let list = shown.iter().take(6).map(|c| format!("{} {}", engine::fmt_time(c.start), c.title)).collect::<Vec<_>>().join(" · ");
                let more = if shown.len() > 6 { format!(" · +{}", shown.len() - 6) } else { String::new() };
                colored(ui, &format!("{}{}", list, more), ui.visuals().weak_text_color());
            }
            let mut drop_att = None;
            for (i, a) in self.tracks.attach.iter().enumerate() {
                ui.horizontal(|ui| {
                    colored(ui, &format!("📎 {} ({})", file_name(a), media::mimetype_for(a)), ui.visuals().text_color());
                    if ui.small_button("🗙").clicked() {
                        drop_att = Some(i);
                    }
                });
            }
            if let Some(i) = drop_att {
                self.tracks.attach.remove(i);
            }

            let ui = &mut cols[1];
            ui.label(RichText::new("New file").strong());
            ui.horizontal(|ui| {
                ui.label("Container");
                let mut c = self.tracks.container;
                egui::ComboBox::from_id_salt("mux-container").selected_text(c.label()).width(200.0).show_ui(ui, |ui| {
                    for k in CONTAINERS {
                        ui.selectable_value(&mut c, k, k.label());
                    }
                });
                self.tracks.container = c;
            });
            ui.horizontal(|ui| {
                ui.label("Name");
                bidi::text_edit(ui, &mut self.tracks.out_name, 260.0, "name");
                ui.label(format!(".{}", self.tracks.container.ext()));
            });
            ui.horizontal(|ui| {
                ui.label("Save to");
                let label = match &self.tracks.out_dir {
                    Some(d) => file_name(d),
                    None => "next to the original".into(),
                };
                colored(ui, &label, ui.visuals().text_color());
                if ui.small_button("📂").clicked() {
                    if let Some(d) = rfd::FileDialog::new().pick_folder() {
                        self.tracks.out_dir = Some(d);
                    }
                }
                if self.tracks.out_dir.is_some() && ui.small_button("🔄").clicked() {
                    self.tracks.out_dir = None;
                }
            });
            let (errors, warnings) = self.tracks.job().map(|j| mux::check(&j)).unwrap_or_default();
            for e in errors.iter().take(3) {
                colored(ui, &format!("⚠ {}", e), BAD);
            }
            for w in warnings.iter().take(3) {
                colored(ui, &format!("ℹ {}", w), WARN);
            }
            let b = egui::Button::new(RichText::new("💾  Write new file").size(16.0).strong().color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(220.0, 38.0));
            if ui.add_enabled(errors.is_empty() && !self.tracks.out_name.trim().is_empty(), b).on_hover_text("Copies the kept tracks, in this order, with these labels: no re-encoding").clicked() {
                self.tracks_write();
            }
        });
    }

    pub(super) fn tracks_write(&mut self) {
        let Some(job) = self.tracks.job() else { return };
        match mux::plan_mux(&job, false) {
            Ok(op) => {
                let (_, warnings) = mux::check(&job);
                self.queue_ops(vec![op], &warnings);
            }
            Err(e) => self.message = Some((e, WARN)),
        }
    }

    // ------------------------------------------------------------ split

    fn tracks_split_ui(&mut self, ui: &mut egui::Ui) {
        if self.tracks.inputs.is_empty() {
            self.tracks_empty(ui, "Split a file into parts, without re-encoding");
            return;
        }
        self.tracks_file_header(ui);
        ui.add_space(8.0);
        let d = self.tracks.main().map(|m| m.details.clone()).unwrap_or_default();
        ui.label(RichText::new("Split").size(16.0).strong());
        ui.horizontal(|ui| {
            ui.radio_value(&mut self.tracks.split_kind, SplitKind::Size, "By size");
            ui.radio_value(&mut self.tracks.split_kind, SplitKind::Duration, "By length");
            ui.radio_value(&mut self.tracks.split_kind, SplitKind::Parts, "Into equal parts");
            ui.add_enabled_ui(!d.chapters.is_empty(), |ui| {
                ui.radio_value(&mut self.tracks.split_kind, SplitKind::Chapters, format!("At chapters ({})", d.chapters.len()));
            });
            ui.radio_value(&mut self.tracks.split_kind, SplitKind::Times, "At times");
        });
        ui.horizontal(|ui| match self.tracks.split_kind {
            SplitKind::Size => {
                ui.label("Each part at most");
                ui.add(egui::DragValue::new(&mut self.tracks.size_mb).range(1.0..=1_000_000.0).speed(10.0).suffix(" MB"));
                for (label, mb) in [("FAT32 (4 GB)", 4000.0), ("2 GB", 1950.0), ("Email 25 MB", 24.0), ("Discord 10 MB", 9.5)] {
                    if ui.small_button(label).clicked() {
                        self.tracks.size_mb = mb;
                    }
                }
            }
            SplitKind::Duration => {
                ui.label("Each part");
                ui.add(egui::TextEdit::singleline(&mut self.tracks.split_dur).desired_width(80.0));
                ui.label(RichText::new("for example 10:00 or 90").weak());
            }
            SplitKind::Parts => {
                ui.label("Parts");
                ui.add(egui::DragValue::new(&mut self.tracks.split_parts).range(2..=100));
            }
            SplitKind::Chapters => {
                ui.label(RichText::new("A new part starts at every chapter").weak());
            }
            SplitKind::Times => {
                ui.label("Start new parts at");
                ui.add(egui::TextEdit::singleline(&mut self.tracks.split_times).desired_width(320.0).hint_text("5:00, 12:30, 1:02:00"));
            }
        });
        ui.horizontal(|ui| {
            ui.label("Container");
            let src_c = self.tracks.main().and_then(|m| Container::from_path(&m.path)).unwrap_or(Container::Mkv);
            let mut c = self.tracks.split_container.unwrap_or(src_c);
            egui::ComboBox::from_id_salt("split-container").selected_text(c.label()).width(200.0).show_ui(ui, |ui| {
                for k in CONTAINERS {
                    ui.selectable_value(&mut c, k, k.label());
                }
            });
            self.tracks.split_container = Some(c);
        });
        ui.add_space(6.0);
        let Some(idx) = self.tracks.index.clone() else {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("Finding the keyframes…");
            });
            return;
        };
        let times = self.tracks.split_by().map(|b| mux::split_times(&b, &d, &idx)).unwrap_or_default();
        // Each part really starts on the keyframe at or after its time.
        let times = mux::land_on_keyframes(&times, &idx.keyframes);
        let starts: Vec<f64> = std::iter::once(0.0).chain(times.iter().copied()).collect();
        let bytes_at = |t: f64| -> u64 {
            let i = idx.keyframes.partition_point(|k| *k < t - 0.001);
            if i < idx.bytes_before_key.len() {
                idx.bytes_before_key[i]
            } else {
                idx.total_bytes
            }
        };
        ui.label(RichText::new(if times.is_empty() { "Nothing to split with these settings".to_string() } else { format!("{} parts (each starts on a keyframe):", starts.len()) }).strong());
        if times.is_empty() {
            return;
        }
        egui::ScrollArea::vertical().id_salt("split-parts").max_height((ui.available_height() - 80.0).max(80.0)).show(ui, |ui| {
            egui::Grid::new("split-grid").striped(true).num_columns(4).spacing([18.0, 4.0]).show(ui, |ui| {
                for h in ["Part", "From", "Length", "About"] {
                    ui.label(RichText::new(h).strong());
                }
                ui.end_row();
                {
                    for (i, s) in starts.iter().enumerate() {
                        let e = starts.get(i + 1).copied().unwrap_or(d.duration);
                        ui.label(format!("{:03}", i + 1));
                        ui.label(RichText::new(crate::cut::fmt_precise(*s)).monospace());
                        ui.label(engine::fmt_clock(e - s));
                        let b = bytes_at(e).saturating_sub(bytes_at(*s));
                        ui.label(if idx.total_bytes > 0 { engine::fmt_bytes(b) } else { "—".into() });
                        ui.end_row();
                    }
                }
            });
        });
        let b = egui::Button::new(RichText::new("✂  Split").size(16.0).strong().color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(200.0, 38.0));
        if ui.add_enabled(!times.is_empty(), b).clicked() {
            self.tracks_split(&times);
        }
    }

    pub(super) fn tracks_split(&mut self, times: &[f64]) {
        let Some(m) = self.tracks.main().cloned() else { return };
        let keys = self.tracks.index.as_ref().map(|i| i.keyframes.clone()).unwrap_or_default();
        let c = self.tracks.split_container.or_else(|| Container::from_path(&m.path)).unwrap_or(Container::Mkv);
        let out = self.tracks.out_dir_for(&m.path);
        match mux::plan_split(&m.path, &m.details, times, &keys, c, &out, false) {
            Ok((op, notes)) => self.queue_ops(vec![op], &notes),
            Err(e) => self.message = Some((e, WARN)),
        }
    }

    // ------------------------------------------------------------ join

    fn tracks_join_ui(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Join files end to end").size(16.0).strong());
            if ui.button("➕ Add files…").clicked() {
                if let Some(files) = rfd::FileDialog::new().add_filter("Video and audio", MEDIA_EXT).pick_files() {
                    for f in files {
                        self.tracks.join.push((f.clone(), None));
                        self.tracks_probe(Purpose::Join, f);
                    }
                }
            }
            if ui.add_enabled(!self.tracks.join.is_empty(), egui::Button::new("Clear")).clicked() {
                self.tracks.join.clear();
            }
        });
        ui.label(RichText::new("Parts of one recording (same codec, size and sound) join instantly without re-encoding. Drop files here; the order below is the order in the new file.").weak());
        ui.add_space(6.0);
        let mut act: Option<(usize, &str)> = None;
        let n = self.tracks.join.len();
        egui::Grid::new("join-grid").striped(true).num_columns(5).spacing([14.0, 4.0]).show(ui, |ui| {
            for h in ["#", "File", "Length", "Tracks", ""] {
                ui.label(RichText::new(h).strong());
            }
            ui.end_row();
            for (i, (p, d)) in self.tracks.join.iter().enumerate() {
                ui.label(format!("{}", i + 1));
                colored(ui, &file_name(p), ui.visuals().text_color());
                match d {
                    Some(d) => {
                        ui.label(engine::fmt_time(d.duration));
                        let sum = d
                            .streams
                            .iter()
                            .filter(|s| matches!(s.kind, Kind::Video | Kind::Audio) && !s.cover)
                            .map(|s| format!("{} {}", s.kind.icon(), s.codec_name()))
                            .collect::<Vec<_>>()
                            .join("  ");
                        let extra = d.video().map(|v| format!("  {}×{}", v.width, v.height)).unwrap_or_default();
                        ui.label(format!("{}{}", sum, extra));
                    }
                    None => {
                        ui.spinner();
                        ui.label("");
                    }
                }
                ui.horizontal(|ui| {
                    if ui.add_enabled(i > 0, egui::Button::new("⏶").small()).clicked() {
                        act = Some((i, "up"));
                    }
                    if ui.add_enabled(i + 1 < n, egui::Button::new("⏷").small()).clicked() {
                        act = Some((i, "down"));
                    }
                    if ui.small_button("🗙").clicked() {
                        act = Some((i, "remove"));
                    }
                });
                ui.end_row();
            }
        });
        if let Some((i, a)) = act {
            match a {
                "up" => self.tracks.join.swap(i, i - 1),
                "down" => self.tracks.join.swap(i, i + 1),
                _ => {
                    self.tracks.join.remove(i);
                }
            }
        }
        ui.add_space(8.0);
        let ready: Vec<(PathBuf, Details)> = self.tracks.join.iter().filter_map(|(p, d)| d.clone().map(|d| (p.clone(), d))).collect();
        let all_read = ready.len() == self.tracks.join.len();
        let problems = if all_read { mux::join_problems(&ready) } else { vec![] };
        if ready.len() >= 2 && all_read {
            if problems.is_empty() {
                colored(ui, &format!("✔ These {} files match: they can be joined without re-encoding ({} in all).", ready.len(), engine::fmt_time(ready.iter().map(|r| r.1.duration).sum())), GOOD);
            } else {
                for p in problems.iter().take(4) {
                    colored(ui, &format!("⚠ {}", p), WARN);
                }
                ui.label(RichText::new("Joining them without re-encoding would give a broken file. Convert can join them by re-encoding.").weak());
            }
        }
        ui.horizontal(|ui| {
            ui.label("Container");
            let first_c = ready.first().and_then(|r| Container::from_path(&r.0)).unwrap_or(Container::Mkv);
            let mut c = self.tracks.join_container.unwrap_or(first_c);
            egui::ComboBox::from_id_salt("join-container").selected_text(c.label()).width(200.0).show_ui(ui, |ui| {
                for k in CONTAINERS {
                    ui.selectable_value(&mut c, k, k.label());
                }
            });
            self.tracks.join_container = Some(c);
            ui.label("Name");
            bidi::text_edit(ui, &mut self.tracks.join_name, 240.0, "name");
            ui.label(format!(".{}", c.ext()));
        });
        ui.horizontal(|ui| {
            let can = ready.len() >= 2 && all_read && problems.is_empty() && !self.tracks.join_name.trim().is_empty();
            let b = egui::Button::new(RichText::new("🔗  Join").size(16.0).strong().color(Color32::WHITE)).fill(ACCENT).min_size(egui::vec2(180.0, 38.0));
            if ui.add_enabled(can, b).clicked() {
                self.tracks_join(&ready);
            }
            if !problems.is_empty() && ui.button("🔄 Join by converting (in Convert)").on_hover_text("Adds the files to Convert with “Merge into one file” ticked").clicked() {
                let files: Vec<PathBuf> = ready.iter().map(|r| r.0.clone()).collect();
                self.add_paths(files);
                self.merge = true;
                self.workspace = Workspace::Convert;
            }
        });
    }

    fn tracks_join(&mut self, ready: &[(PathBuf, Details)]) {
        let c = self.tracks.join_container.or_else(|| Container::from_path(&ready[0].0)).unwrap_or(Container::Mkv);
        let dir = self.tracks.out_dir.clone().or_else(|| ready[0].0.parent().map(|p| p.to_path_buf())).unwrap_or_default();
        let out = dir.join(format!("{}.{}", crate::cut::safe_name(self.tracks.join_name.trim()), c.ext()));
        match mux::plan_join(ready, c, &out, false) {
            Ok((op, notes)) => self.queue_ops(vec![op], &notes),
            Err(e) => self.message = Some((e, WARN)),
        }
    }
}

/// A language from a subtitle file's name: "film.en.srt" → "en", "film.kur.srt" → "kur".
fn guess_lang(p: &Path) -> String {
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let Some((_, last)) = stem.rsplit_once('.') else { return String::new() };
    let l = last.to_lowercase();
    if (2..=3).contains(&l.len()) && l.chars().all(|c| c.is_ascii_alphabetic()) {
        return media::normalize_language(&l);
    }
    if LANGUAGES.iter().any(|(_, n)| n.eq_ignore_ascii_case(&l)) {
        return media::normalize_language(&l);
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitle_file_names_tell_the_language() {
        assert_eq!(guess_lang(Path::new("C:/f/Film.2024.en.srt")), "en");
        assert_eq!(guess_lang(Path::new("C:/f/Film.kur.srt")), "kur");
        assert_eq!(guess_lang(Path::new("C:/f/Film.English.srt")), "eng");
        assert_eq!(guess_lang(Path::new("C:/f/Film.srt")), "");
        assert_eq!(guess_lang(Path::new("C:/f/Film.2024.srt")), "");
    }
}
