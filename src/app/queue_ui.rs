//! The Transfers window.

use super::*;

impl CyberTuxApp {
    pub(super) fn transfers_window(&mut self, ctx: &egui::Context) {
        if !self.transfers_open {
            self.transfers_focused = false;
            return;
        }
        let mut close = false;
        ctx.show_viewport_immediate(
            ViewportId::from_hash_of("transfers"),
            ViewportBuilder::default()
                .with_title("Transfers")
                .with_inner_size([620.0, 380.0])
                .with_min_inner_size([420.0, 200.0])
                .with_icon(Arc::new(icon::icon_data())),
            |ui, _class| {
                if ui.ctx().input(|i| i.viewport().close_requested()) {
                    close = true;
                }
                let focused = ui.ctx().input(|i| i.focused);
                if focused && !self.transfers_focused {
                    self.reload_shared();
                }
                self.transfers_focused = focused;
                self.transfers_ui(ui);
            },
        );
        if close {
            self.transfers_open = false;
        }
    }

    fn transfers_ui(&mut self, ui: &mut egui::Ui) {
        let mut acts: Vec<Action> = Vec::new();
        let sel: Vec<Arc<Transfer>> = self.queue.items.iter().filter(|t| self.selected_transfers.contains(&t.id)).cloned().collect();
        let one = if let [t] = &sel[..] { Some(t.clone()) } else { None };
        let ids = |f: &dyn Fn(&Transfer) -> bool| sel.iter().filter(|t| f(t)).map(|t| t.id).collect::<Vec<u64>>();
        let unfinished = ids(&|t| matches!(t.status(), Status::Failed(_) | Status::Cancelled));
        let finished = ids(&|t| !t.is_active());
        let again = ids(&can_reload);
        let running = ids(&|t| t.is_active());
        egui::Panel::top("ttool").frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(4.0)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if tool_button(ui, Icon::Play, "Resume", !unfinished.is_empty()).on_hover_text("Continue where it stopped").clicked() {
                    acts.push(Action::Retry(unfinished.clone(), false));
                }
                if tool_button(ui, Icon::Refresh, "Reload", !again.is_empty()).on_hover_text("Transfer everything again from the beginning").clicked() {
                    acts.push(Action::Retry(again.clone(), true));
                }
                if tool_button(ui, Icon::Stop, "Stop", !running.is_empty()).clicked() {
                    self.stop_transfers(&running);
                }
                if tool_button(ui, Icon::Remove, "Remove", !finished.is_empty()).on_hover_text("Remove from the list. An unfinished file is deleted.").clicked() {
                    acts.push(Action::RemoveTransfers(finished.clone()));
                }
                let done: Vec<u64> = self.queue.items.iter().filter(|t| !t.is_active()).map(|t| t.id).collect();
                if tool_button(ui, Icon::Broom, "Clean Up", !done.is_empty()).on_hover_text("Remove everything that isn't running from the list. Unfinished files are deleted.").clicked() {
                    acts.push(Action::RemoveTransfers(done));
                }
                let file = one.as_ref().and_then(|t| downloaded(t));
                if tool_button(ui, Icon::OpenFile, "Open", file.is_some()).clicked() {
                    file.iter().for_each(|f| self.open(f));
                }
                let show = one.as_ref().and_then(|t| local_folder(&t.job));
                if tool_button(ui, Icon::ShowFolder, "Show", show.is_some()).clicked() {
                    show.iter().for_each(|d| self.open(d));
                }
            });
        });
        egui::Panel::bottom("tbottom").frame(egui::Frame::new().fill(toolbar_bg()).inner_margin(6.0)).show(ui, |ui| self.transfers_bottom(ui, &mut acts));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(bg())).show(ui, |ui| self.transfer_list(ui, &mut acts));
        self.pending_actions.extend(acts);
        if !self.pending_actions.is_empty() {
            self.ctx.request_repaint();
        }
    }

    fn transfers_bottom(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        for w in &self.watches {
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                icons::paint(ui.painter(), r, Icon::Sync, success());
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Stop").on_hover_text("Stop uploading changes automatically").clicked() {
                        acts.push(Action::StopWatch(w.id));
                    }
                    let text = format!("Keeping {} up to date with {} · {}", w.remote_dir, w.local.display(), w.status.lock().unwrap());
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(egui::Label::new(&text).truncate()).on_hover_text(&text));
                });
            });
        }
        ui.horizontal_wrapped(|ui| {
            let mut changed = false;
            ui.label("Connections:");
            let s = &mut self.settings;
            egui::ComboBox::from_id_salt("conns").width(46.0).selected_text(s.max_parallel_transfers.to_string()).show_ui(ui, |ui| {
                for i in 1..=10 {
                    changed |= ui.selectable_value(&mut s.max_parallel_transfers, i, i.to_string()).changed();
                }
            });
            ui.separator();
            ui.label("Bandwidth:");
            for (id, icon, tip, rate) in [
                ("tdown", Icon::ArrowDown, "Maximum download speed", &mut s.limit_down),
                ("tup", Icon::ArrowUp, "Maximum upload speed", &mut s.limit_up),
            ] {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                icons::paint(ui.painter(), r, icon, muted());
                resp.on_hover_text(tip);
                changed |= bandwidth_combo(ui, id, rate);
            }
            if changed {
                self.save_settings();
                self.use_settings();
            }
            if self.edits.iter().any(|w| !w.quick) {
                ui.separator();
                let names: Vec<String> = self.edits.iter().filter(|w| !w.quick).map(|w| file_name(&w.remote_path)).collect();
                ui.label(format!("Watching {}", plural(names.len(), "edited file"))).on_hover_text(names.join("\n"));
                if ui.button("Stop watching").on_hover_text("Changes that you save from now on aren't uploaded").clicked() {
                    self.stop_editing();
                }
            }
        });
    }

    fn transfer_list(&mut self, ui: &mut egui::Ui, acts: &mut Vec<Action>) {
        self.leftover_list(ui);
        if self.queue.items.is_empty() && !self.leftovers.is_empty() {
            return;
        }
        if self.queue.items.is_empty() {
            ui.centered_and_justified(|ui| ui.label(RichText::new("No transfers").color(muted())));
            return;
        }
        let mut any_active = false;
        let mut click: Option<u64> = None;
        let mut stop: Option<u64> = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            for t in self.queue.items.iter().rev() {
                let status = t.status();
                any_active |= t.is_active();
                let (rect, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 64.0), Sense::hover());
                if !ui.is_rect_visible(rect) {
                    continue;
                }
                // Its menu belongs to the transfer, not to the place in the list: new ones
                // are added at the top.
                let resp = ui.interact(rect, Id::unique(("transfer", t.id)), Sense::click());
                let selected = self.selected_transfers.contains(&t.id);
                transfer_row(ui, rect, t, &status, selected, resp.hovered());
                if resp.clicked() || (resp.secondary_clicked() && !selected) {
                    click = Some(t.id);
                }
                let resp = if let Status::Failed(e) = &status { resp.on_hover_text(e) } else { resp };
                resp.context_menu(|ui| {
                    let left = matches!(status, Status::Failed(_) | Status::Cancelled);
                    if ui.add_enabled(left, egui::Button::new("Resume")).clicked() {
                        acts.push(Action::Retry(vec![t.id], false));
                    }
                    if ui.add_enabled(can_reload(t), egui::Button::new("Reload")).clicked() {
                        acts.push(Action::Retry(vec![t.id], true));
                    }
                    if ui.add_enabled(t.is_active(), egui::Button::new("Stop")).clicked() {
                        stop = Some(t.id);
                    }
                    ui.separator();
                    if let Some(f) = downloaded(t) {
                        if ui.button("Open").clicked() {
                            self.open(&f);
                        }
                    }
                    let folder = local_folder(&t.job);
                    let more = folder.is_some() || matches!(status, Status::Failed(_));
                    if let Some(d) = folder {
                        if ui.button("Show").clicked() {
                            self.open(&d);
                        }
                    }
                    if let Status::Failed(e) = &status {
                        if ui.button("Copy Error").clicked() {
                            ui.ctx().copy_text(e.clone());
                        }
                    }
                    if more {
                        ui.separator();
                    }
                    if ui.add_enabled(!t.is_active(), egui::Button::new("Remove")).clicked() {
                        acts.push(Action::RemoveTransfers(vec![t.id]));
                    }
                });
            }
        });
        if let Some(id) = click {
            // Ctrl adds to the selection.
            if ui.input(|i| i.modifiers.command) {
                if !self.selected_transfers.remove(&id) {
                    self.selected_transfers.insert(id);
                }
            } else {
                self.selected_transfers = HashSet::from([id]);
            }
        }
        if ui.input(|i| pressed(i, CTRL, Key::A)) {
            self.selected_transfers = self.queue.items.iter().map(|t| t.id).collect();
        }
        if let Some(id) = stop {
            self.stop_transfers(&[id]);
        }
        if any_active || !self.watches.is_empty() {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }

    fn stop_transfers(&self, ids: &[u64]) {
        self.queue.items.iter().filter(|t| ids.contains(&t.id)).for_each(|t| t.stop());
    }

    /// Run a transfer again on the same server it originally used (not whatever is connected
    /// now), in the same way: continue where it stopped, or start over.
    pub(super) fn retry(&mut self, id: u64, start_over: bool) {
        let Some(t) = self.queue.items.iter().find(|t| t.id == id && !t.is_active()).cloned() else { return };
        let start_over = start_over || t.status() == Status::Done;
        if start_over && !can_reload(&t) {
            return;
        }
        self.queue.items.retain(|x| x.id != id);
        self.selected_transfers.remove(&id);
        let req = self.request(t.remote.clone(), t.job.clone());
        let done = if start_over { Default::default() } else { t.done() };
        let req = Request { done, start_over, partials: t.partials(), overwrite: t.overwrite, answers: t.answers.clone(), keep_dates: t.keep_dates, base: t.base.clone(), ..req };
        // A file that was being opened still opens when the download completes.
        let new = self.queue.push(&self.rt, Request { on_done: t.take_on_done(), ..req });
        // Changes to a file that's being edited count as uploaded when this one is done.
        for w in self.edits.iter_mut().filter(|w| w.upload.as_ref().is_some_and(|u| u.id == id)) {
            w.upload = Some(new.clone());
        }
        self.selected_transfers.insert(new.id);
    }
}

/// Starting over makes sense. Not for a synchronization: its list of changes was made for how
/// things were back then, and can overwrite or delete what's new since.
fn can_reload(t: &Transfer) -> bool {
    !t.is_active() && t.job.kind() != Kind::Sync
}

fn transfer_row(ui: &egui::Ui, rect: egui::Rect, t: &Transfer, status: &Status, selected: bool, hovered: bool) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if selected {
        p.rect_filled(rect, CornerRadius::ZERO, select_bg());
    } else if hovered {
        p.rect_filled(rect, CornerRadius::ZERO, hover_bg());
    }
    p.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, line()));
    let (icon, acol) = match t.job.kind() {
        Kind::Upload => (Icon::Upload, success()),
        Kind::Download => (Icon::Download, accent()),
        Kind::Copy => (Icon::Copy, accent()),
        Kind::Sync => (Icon::Sync, accent()),
    };
    let ir = egui::Rect::from_center_size(rect.min + Vec2::new(20.0, 32.0), Vec2::splat(24.0));
    icons::paint(&p, ir, icon, acol);
    let x = rect.min.x + 40.0;
    let w = rect.width() - 52.0;
    p.text(egui::pos2(x, rect.min.y + 6.0), egui::Align2::LEFT_TOP, t.job.label(), egui::FontId::proportional(13.5), text());
    p.text(egui::pos2(x, rect.min.y + 23.0), egui::Align2::LEFT_TOP, t.job.detail(), egui::FontId::proportional(10.5), muted());
    let (done, total) = t.bytes();
    let files_total = t.files_total.load(Ordering::Relaxed);
    let files_done = t.files_done.load(Ordering::Relaxed);
    let skipped = t.all_skipped();
    let frac = match status {
        Status::Done => 1.0,
        _ if total > 0 => (done as f32 / total as f32).min(1.0),
        _ if files_total > 0 => files_done as f32 / files_total as f32,
        _ => 0.0,
    };
    let bar = egui::Rect::from_min_size(egui::pos2(x, rect.min.y + 38.0), Vec2::new(w, 6.0));
    p.rect_filled(bar, CornerRadius::same(3), track());
    let col = match status {
        Status::Failed(_) => error(),
        Status::Cancelled => Color32::from_gray(150),
        Status::Done if skipped => Color32::from_gray(150),
        Status::Done => success(),
        _ => accent(),
    };
    let mut fill = bar;
    fill.set_width(bar.width() * frac);
    p.rect_filled(fill, CornerRadius::same(3), col);
    let files = if files_total > 1 { format!(" · {files_done} of {files_total} {}", if t.job.kind() == Kind::Sync { "items" } else { "files" }) } else { String::new() };
    let of_total = format!("{} of {}", fmt_size(done), if total > 0 { fmt_size(total) } else { "?".into() });
    let what = match (status, t.note()) {
        (Status::Queued, _) => "Waiting…".to_string(),
        (Status::Running, Some(n)) => n,
        (Status::Running, None) => {
            let left = t.time_left().map(|s| format!(", {} left", fmt_duration(s))).unwrap_or_default();
            format!("{of_total} ({}/s{left}){files}", fmt_size(t.speed() as u64))
        }
        (Status::Done, n) if skipped => format!("Nothing to do{}", n.map(|n| format!(" · {n}")).unwrap_or_default()),
        (Status::Done, n) => format!("{} complete · {}{files}{}", t.job.noun(), fmt_size(t.moved()), n.map(|n| format!(" · {n}")).unwrap_or_default()),
        (Status::Cancelled, _) => if done > 0 { format!("Stopped at {of_total}{files}") } else { "Stopped".to_string() },
        (Status::Failed(e), _) => format!("Failed: {}", first_line(e)),
    };
    let tcol = if matches!(status, Status::Failed(_)) { error() } else { muted() };
    p.text(egui::pos2(x, rect.min.y + 48.0), egui::Align2::LEFT_TOP, what, egui::FontId::proportional(11.0), tcol);
}

/// The local folder to show for a transfer.
fn local_folder(job: &Job) -> Option<PathBuf> {
    match job {
        Job::Sync(s) => Some(s.local.clone()),
        Job::Copy(_) | Job::Relay(_) => None,
        _ => local_target(job).and_then(|p| p.parent().map(|x| x.to_path_buf())),
    }
}

/// The file or folder that a finished download made.
fn downloaded(t: &Transfer) -> Option<PathBuf> {
    if t.status() != Status::Done || t.job.kind() != Kind::Download {
        return None;
    }
    t.saved_as().or_else(|| local_target(&t.job))
}

fn local_target(job: &Job) -> Option<PathBuf> {
    match job {
        Job::Sync(_) | Job::Copy(_) | Job::Relay(_) => None,
        Job::Download { remote, local_dir, exact, .. } => Some(exact.clone().unwrap_or_else(|| local_dir.join(local_name(&file_name(remote))))),
        Job::Upload { local, .. } => Some(local.clone()),
    }
}
