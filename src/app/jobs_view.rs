//! What the Cut and Tracks workspaces share: the workspace tabs, the job
//! list, and the "this file already exists" question.

use super::*;
use crate::ops::{same_file, Finish, Op, OpStatus};

/// Jobs that wait for an answer: these outputs exist already.
pub(super) struct Confirm {
    pub ops: Vec<Op>,
    pub existing: Vec<PathBuf>,
    /// What to say once the jobs are started.
    pub notes: Vec<String>,
    /// Some outputs are already planned by a waiting job: replacing is not offered.
    pub queued_clash: bool,
}

/// `name (2).ext`, `name (3).ext`… the first that is free.
pub(super) fn free_name(p: &Path, taken: &dyn Fn(&Path) -> bool) -> PathBuf {
    if !taken(p) {
        return p.to_path_buf();
    }
    let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let dir = p.parent().map(|d| d.to_path_buf()).unwrap_or_default();
    for n in 2..10_000 {
        let c = dir.join(format!("{} ({}){}", stem, n, ext));
        if !taken(&c) {
            return c;
        }
    }
    p.to_path_buf()
}

/// Gives every output of a job a free name.
pub(super) fn rename_outputs(op: &mut Op, taken: &dyn Fn(&Path) -> bool) {
    match &mut op.finish {
        Finish::Files(list) => {
            let mut chosen: Vec<PathBuf> = Vec::new();
            for (_, p) in list.iter_mut() {
                let t = |c: &Path| taken(c) || chosen.iter().any(|x| same_file(x, c));
                *p = free_name(p, &t);
                chosen.push(p.clone());
            }
        }
        Finish::Parts { dir, stem, ext } => {
            let first = crate::ops::part_name(dir, stem, ext, 1);
            if taken(&first) {
                for n in 2..10_000 {
                    let s = format!("{} ({})", stem, n);
                    if !taken(&crate::ops::part_name(dir, &s, ext, 1)) {
                        *stem = s;
                        break;
                    }
                }
            }
        }
    }
}

fn op_outputs(op: &Op) -> Vec<PathBuf> {
    match &op.finish {
        Finish::Files(f) => f.iter().map(|(_, p)| p.clone()).collect(),
        Finish::Parts { dir, stem, ext } => {
            (1..=99).map(|n| crate::ops::part_name(dir, stem, ext, n)).take_while(|p| p.exists()).chain(std::iter::once(crate::ops::part_name(dir, stem, ext, 1))).collect()
        }
    }
}

impl App {
    pub(super) fn workspace_tabs(&mut self, ui: &mut egui::Ui) {
        for (w, label, tip) in [
            (Workspace::Convert, "🔄 Convert", "Convert files to another format"),
            (Workspace::Cut, "✂ Cut", "Cut parts out of a video without re-encoding"),
            (Workspace::Tracks, "🎞 Tracks", "Tracks, languages, chapters; save tracks, split and join files"),
        ] {
            let on = self.workspace == w;
            let text = RichText::new(label).size(14.0).strong();
            let b = egui::Button::new(if on { text.color(Color32::WHITE) } else { text }).fill(if on { ACCENT } else { ui.visuals().widgets.inactive.weak_bg_fill }).min_size(egui::vec2(0.0, 30.0));
            if ui.add(b).on_hover_text(tip).clicked() && !on {
                if self.workspace == Workspace::Cut {
                    self.cut_pause();
                }
                self.workspace = w;
            }
        }
    }

    /// Background results of every workspace, and the next job.
    pub(super) fn poll_work(&mut self) {
        if self.live {
            let ctx = self.ctx.clone();
            self.ops.pump(move || ctx.request_repaint());
        }
        self.cut_poll();
        self.tracks_poll();
    }

    /// For `--screenshot`: the open workspace has everything it shows.
    pub(super) fn view_ready(&self) -> bool {
        match self.workspace {
            Workspace::Convert => true,
            Workspace::Cut => self.cut_ready(),
            Workspace::Tracks => self.tracks_ready(),
        }
    }

    /// `--demo`: the invented sample clip in Cut and its many-track copy in Tracks.
    pub(super) fn load_demo(&mut self) {
        let Some((clip, tracks, parts)) = crate::demo::files() else {
            self.message = Some(("The demo needs FFmpeg to make its sample clip".into(), WARN));
            return;
        };
        self.open_cut(clip.clone());
        self.cut.demo_parts = true;
        self.tracks_open_main(tracks.clone());
        self.tracks.join = parts.into_iter().map(|p| (p, None)).collect();
        self.tracks.join_name = "Harbour at dusk – all cameras".into();
        self.tracks.split_kind = tracks_view::SplitKind::Size;
        self.tracks.size_mb = 1.0;
        self.tracks_probe_join();
    }

    /// Adds jobs, first asking when their files exist already.
    pub(super) fn queue_ops(&mut self, ops: Vec<Op>, notes: &[String]) {
        let planned = self.ops.planned_outputs();
        let mut existing = Vec::new();
        let mut queued_clash = false;
        for op in &ops {
            for p in op_outputs(op) {
                let queued = planned.iter().any(|q| same_file(q, &p));
                if p.exists() || queued {
                    queued_clash |= queued;
                    if !existing.iter().any(|e: &PathBuf| same_file(e, &p)) {
                        existing.push(p);
                    }
                }
            }
        }
        if !existing.is_empty() {
            self.confirm = Some(Confirm { ops, existing, notes: notes.to_vec(), queued_clash });
            return;
        }
        self.push_ops(ops, notes);
    }

    fn push_ops(&mut self, ops: Vec<Op>, notes: &[String]) {
        if engine::ffmpeg_path().is_none() {
            self.message = Some(("FFmpeg was not found: put ffmpeg.exe and ffprobe.exe next to ReelForge.exe".into(), BAD));
            return;
        }
        let n = ops.len();
        for op in ops {
            self.ops.push(op);
        }
        let mut msg = if n == 1 { "Started: the job is in the list below".to_string() } else { format!("Started {} jobs: they are in the list below", n) };
        if let Some(first) = notes.first() {
            msg = format!("{} · {}", msg, first);
            if notes.len() > 1 {
                msg.push_str(&format!(" (+{} more notes)", notes.len() - 1));
            }
        }
        self.message = Some((msg, GOOD));
        let ctx = self.ctx.clone();
        self.ops.pump(move || ctx.request_repaint());
    }

    /// Asks before closing while something is still being written.
    pub(super) fn closing_window(&mut self, ctx: &egui::Context) {
        let busy = self.converting || self.ops.busy();
        if ctx.input(|i| i.viewport().close_requested()) && busy && !self.close_anyway {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.ask_close = true;
        }
        if !self.ask_close {
            return;
        }
        if !busy {
            // Everything finished while the question was open: close as asked.
            self.ask_close = false;
            self.close_anyway = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let mut choice = 0; // 1 stop and close, 2 stay
        let modal = egui::Modal::new(egui::Id::new("closing")).show(ctx, |ui| {
            ui.set_max_width(460.0);
            ui.label(RichText::new("Files are still being written").size(16.0).strong());
            ui.add_space(4.0);
            ui.label("Closing now stops them. Unfinished files are removed; your originals are not touched. Without an answer, ReelForge closes when everything is done.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Keep working").strong().color(Color32::WHITE)).fill(ACCENT)).clicked() {
                    choice = 2;
                }
                if ui.button("Stop and close").clicked() {
                    choice = 1;
                }
            });
        });
        if modal.should_close() && choice == 0 {
            choice = 2;
        }
        match choice {
            1 => {
                self.ask_close = false;
                self.close_anyway = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            2 => self.ask_close = false,
            _ => {}
        }
    }

    pub(super) fn confirm_window(&mut self, ctx: &egui::Context) {
        let Some(c) = &self.confirm else { return };
        let mut choice = 0; // 1 replace, 2 new names, 3 cancel
        let modal = egui::Modal::new(egui::Id::new("exists")).show(ctx, |ui| {
            ui.set_max_width(520.0);
            ui.label(RichText::new("These files already exist").size(16.0).strong());
            ui.add_space(4.0);
            for p in c.existing.iter().take(8) {
                colored(ui, &file_name(p), ui.visuals().text_color());
            }
            if c.existing.len() > 8 {
                ui.label(format!("… and {} more", c.existing.len() - 8));
            }
            ui.add_space(6.0);
            if c.queued_clash {
                ui.label(RichText::new("A job in the list is about to write some of them, so they get new names.").weak());
            } else {
                ui.label(RichText::new("Replacing happens only when the new file is complete; until then the old one stays.").weak());
            }
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Save with new names").strong().color(Color32::WHITE)).fill(ACCENT)).clicked() {
                    choice = 2;
                }
                if !c.queued_clash && ui.button("Replace them").clicked() {
                    choice = 1;
                }
                if ui.button("Cancel").clicked() {
                    choice = 3;
                }
            });
        });
        if modal.should_close() && choice == 0 {
            choice = 3;
        }
        if choice == 0 {
            return;
        }
        let Some(mut c) = self.confirm.take() else { return };
        match choice {
            1 => {
                for op in c.ops.iter_mut() {
                    op.replace = true;
                }
                self.push_ops(c.ops, &c.notes);
            }
            2 => {
                let planned = self.ops.planned_outputs();
                let mut chosen: Vec<PathBuf> = Vec::new();
                for op in c.ops.iter_mut() {
                    let taken = |p: &Path| p.exists() || planned.iter().any(|q| same_file(q, p)) || chosen.iter().any(|q| same_file(q, p));
                    rename_outputs(op, &taken);
                    chosen.extend(op_outputs(op));
                }
                self.push_ops(c.ops, &c.notes);
            }
            _ => self.message = Some(("Nothing was written".into(), WARN)),
        }
    }

    /// The job list under the Cut and Tracks workspaces.
    pub(super) fn jobs_panel(&mut self, ctx: &egui::Context) {
        egui::TopBottomPanel::bottom("jobs").frame(egui::Frame::side_top_panel(&ctx.style()).inner_margin(egui::Margin::symmetric(10, 6))).show(ctx, |ui| {
            if self.ops.entries.is_empty() {
                ui.horizontal(|ui| match &self.message {
                    Some((m, c)) => {
                        colored(ui, &m.clone(), *c);
                    }
                    None => {
                        ui.label(RichText::new("Nothing is ever written over: every job makes new files, next to the original unless you choose a folder.").weak());
                    }
                });
                return;
            }
            ui.horizontal(|ui| {
                ui.label(RichText::new("Jobs").strong());
                if let Some((m, c)) = &self.message {
                    colored(ui, &m.clone(), *c);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.add_enabled(self.ops.entries.iter().any(|e| !matches!(e.snapshot().status, OpStatus::Waiting | OpStatus::Running)), egui::Button::new("Clear finished")).clicked() {
                        self.ops.clear_finished();
                    }
                });
            });
            let mut cancel = None;
            let mut log = None;
            egui::ScrollArea::vertical().max_height(118.0).auto_shrink([false, true]).show(ui, |ui| {
                for e in self.ops.entries.iter().rev() {
                    let st = e.snapshot();
                    ui.horizontal(|ui| {
                        let (txt, col) = match st.status {
                            OpStatus::Waiting => ("Waiting", Color32::GRAY),
                            OpStatus::Running => ("Working", ACCENT),
                            OpStatus::Done => ("Done", GOOD),
                            OpStatus::Failed => ("Failed", BAD),
                            OpStatus::Cancelled => ("Stopped", WARN),
                        };
                        ui.add_sized([70.0, 18.0], egui::Label::new(RichText::new(txt).color(col).strong()));
                        ui.add_sized([300.0, 18.0], egui::Label::new(&e.op.title).truncate());
                        match st.status {
                            OpStatus::Running | OpStatus::Waiting => {
                                let label = if st.steps > 1 { format!("{} ({}/{})", st.step_label, st.step, st.steps) } else { st.step_label.clone() };
                                ui.add(egui::ProgressBar::new(st.progress).desired_width((ui.available_width() - 160.0).max(120.0)).text(label));
                                if ui.button("⏹ Stop").clicked() {
                                    cancel = Some(e.id);
                                }
                            }
                            OpStatus::Done => {
                                let what = if st.outputs.len() == 1 { file_name(&st.outputs[0]) } else { format!("{} files", st.outputs.len()) };
                                let size: u64 = st.outputs.iter().filter_map(|p| std::fs::metadata(p).ok()).map(|m| m.len()).sum();
                                colored(ui, &format!("{} · {}", what, engine::fmt_bytes(size)), ui.visuals().text_color());
                                if let Some(first) = st.outputs.first() {
                                    if ui.small_button("Show").on_hover_text("Show in its folder").clicked() {
                                        reveal(first);
                                    }
                                    if st.outputs.len() == 1 && ui.small_button("Play").clicked() {
                                        open_path(first);
                                    }
                                }
                            }
                            OpStatus::Failed => {
                                let short: String = st.error.chars().take(140).collect();
                                colored(ui, &short, BAD);
                            }
                            OpStatus::Cancelled => {
                                ui.label(RichText::new("nothing was written").weak());
                            }
                        }
                        if !st.log.is_empty() && ui.small_button("Log").clicked() {
                            log = Some(e.id);
                        }
                    });
                }
            });
            if let Some(id) = cancel {
                if let Some(e) = self.ops.entries.iter().find(|e| e.id == id) {
                    e.cancel();
                }
            }
            if log.is_some() {
                self.op_log = log;
            }
        });
    }

    pub(super) fn op_log_window(&mut self, ctx: &egui::Context) {
        let Some(id) = self.op_log else { return };
        let Some(e) = self.ops.entries.iter().find(|e| e.id == id) else {
            self.op_log = None;
            return;
        };
        let st = e.snapshot();
        let mut open = true;
        egui::Window::new(format!("Log – {}", e.op.title)).open(&mut open).default_size([760.0, 380.0]).show(ctx, |ui| {
            egui::ScrollArea::both().stick_to_bottom(true).show(ui, |ui| {
                for l in &st.log {
                    bidi::body(ui, l);
                }
            });
        });
        if !open || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.op_log = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ops::Step;

    #[test]
    fn taken_names_get_numbers() {
        let taken = |p: &Path| ["C:/o/a.mkv", "C:/o/a (2).mkv", "C:/o/clip - part 001.mkv"].iter().any(|t| same_file(Path::new(t), p));
        assert_eq!(free_name(Path::new("C:/o/a.mkv"), &taken), PathBuf::from("C:/o/a (3).mkv"));
        assert_eq!(free_name(Path::new("C:/o/b.mkv"), &taken), PathBuf::from("C:/o/b.mkv"));
        let mut op = Op {
            title: "t".into(),
            steps: vec![Step::default()],
            finish: Finish::Files(vec![("1".into(), "C:/o/a.mkv".into()), ("2".into(), "C:/o/a.mkv".into())]),
            out_dir: "C:/o".into(),
            replace: false,
        };
        rename_outputs(&mut op, &taken);
        assert_eq!(op.finish, Finish::Files(vec![("1".into(), "C:/o/a (3).mkv".into()), ("2".into(), "C:/o/a (4).mkv".into())]));
        let mut op = Op { finish: Finish::Parts { dir: "C:/o".into(), stem: "clip".into(), ext: "mkv".into() }, ..op };
        rename_outputs(&mut op, &taken);
        assert_eq!(op.finish, Finish::Parts { dir: "C:/o".into(), stem: "clip (2)".into(), ext: "mkv".into() });
    }
}
