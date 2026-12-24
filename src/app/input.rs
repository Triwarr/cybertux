//! The keyboard, and files dragged in from other programs.

use super::*;

impl CyberTuxApp {
    pub(super) fn keyboard(&mut self, ctx: &egui::Context, acts: &mut Vec<Action>) {
        let paste = ctx.input(|i| self.keys.paste(i));
        if self.modal_open() {
            return;
        }
        // These work everywhere, also while typing in a text field.
        const ALT: egui::Modifiers = egui::Modifiers::ALT;
        let bookmark = self.current_bookmark();
        ctx.input(|i| {
            if pressed(i, CTRL, Key::N) {
                acts.push(Action::NewBrowser);
            }
            if pressed(i, CTRL, Key::O) {
                acts.push(Action::OpenConnection);
            }
            if pressed(i, CTRL, Key::B) {
                acts.push(Action::SetView(View::Bookmarks));
            }
            if pressed(i, CTRL_SHIFT, Key::B) {
                acts.push(Action::NewBookmark);
            }
            if let (Some(id), true) = (bookmark, pressed(i, CTRL, Key::E)) {
                acts.push(Action::EditBookmark(id));
            }
            if pressed(i, CTRL, Key::F) {
                acts.push(Action::FocusSearch);
            }
            if pressed(i, CTRL_SHIFT, Key::T) {
                acts.push(Action::NewTab);
            }
            if pressed(i, CTRL, Key::W) && (self.tabs.len() > 1 || self.session.is_some()) {
                acts.push(Action::CloseTab(self.tab));
            }
            if self.tabs.len() > 1 {
                if pressed(i, CTRL, Key::PageDown) || pressed(i, egui::Modifiers::CTRL, Key::Tab) {
                    acts.push(Action::TurnTab(true));
                }
                if pressed(i, CTRL, Key::PageUp) || pressed(i, egui::Modifiers::CTRL | egui::Modifiers::SHIFT, Key::Tab) {
                    acts.push(Action::TurnTab(false));
                }
            }
            if pressed(i, CTRL, Key::T) {
                acts.push(Action::ShowTransfers);
            }
            if pressed(i, CTRL, Key::Comma) {
                acts.push(Action::Preferences);
            }
        });
        // What's pressed now is meant for the field or button that has the focus, or for the
        // menu that's open. (Esc has already taken the focus away by now.)
        let menu = egui::Popup::is_any_open(ctx);
        if self.focus != Focus::Nowhere || ctx.egui_wants_keyboard_input() || menu {
            return;
        }
        ctx.input(|i| {
            if hidden_key(i) {
                acts.push(Action::ToggleHidden);
            }
            if pressed(i, CTRL, Key::Y) && (self.session.is_some() || self.connecting.is_some()) {
                acts.push(Action::Disconnect);
            }
        });
        if self.on_local() {
            self.local_keyboard(ctx, acts, paste);
            return;
        }
        if self.view == View::Bookmarks {
            self.move_in_bookmarks(ctx, acts);
        }
        if !self.browsing() {
            return;
        }
        self.move_in_list(ctx);
        let mac = cfg!(target_os = "macos");
        let sel = self.selected_entries();
        // Esc closes windows and drags first; only then does it cancel a pending cut.
        let esc_busy = self.drag_items.is_some() || !self.windows_open().is_empty();
        let searching = self.session.as_ref().is_some_and(|s| s.search.is_some());
        ctx.input(|i| {
            if pressed(i, CTRL, Key::G) {
                acts.push(Action::GotoFolder);
            }
            if pressed(i, CTRL_SHIFT, Key::F) {
                acts.push(Action::NewFile);
            }
            if pressed(i, CTRL_SHIFT, Key::N) {
                acts.push(Action::NewFolder);
            }
            if key(i, Key::Escape) && searching && !esc_busy {
                acts.push(Action::CloseSearch);
            }
            if key(i, Key::F5) || pressed(i, CTRL, Key::R) {
                acts.push(Action::Refresh);
            }
            if up_key(i) || pressed(i, CTRL, Key::ArrowUp) {
                acts.push(Action::Up);
            }
            if pressed(i, ALT, Key::ArrowLeft) || mac && pressed(i, CTRL, Key::OpenBracket) {
                acts.push(Action::Back);
            }
            if pressed(i, ALT, Key::ArrowRight) || mac && pressed(i, CTRL, Key::CloseBracket) {
                acts.push(Action::Forward);
            }
            if pressed(i, ALT, Key::ArrowUp) {
                acts.push(Action::Upload { folder: false });
            }
            if pressed(i, CTRL, Key::A) {
                acts.push(Action::SelectAll);
            }
            if paste {
                if let Some(s) = &self.session {
                    acts.push(Action::Paste(s.cwd.clone()));
                }
            }
            let cut_waiting = matches!(self.clipboard, Some(Clip::Remote { cut: true, .. }));
            if key(i, Key::Escape) && cut_waiting && !esc_busy && !searching {
                acts.push(Action::Cut(Vec::new())); // cancel a pending cut
            }
            if sel.is_empty() {
                return;
            }
            if delete_key(i) {
                acts.push(Action::Delete(sel.to_vec()));
            }
            if pressed(i, ALT, Key::ArrowDown) {
                acts.push(Action::Download(sel.to_vec()));
            }
            if pressed(i, CTRL, Key::D) {
                acts.push(Action::Duplicate(sel.to_vec()));
            }
            // Ctrl+X and Ctrl+C arrive as Cut and Copy events, not as key presses.
            if i.events.iter().any(|e| matches!(e, egui::Event::Cut)) {
                acts.push(Action::Cut(sel.to_vec()));
            }
            if i.events.iter().any(|e| matches!(e, egui::Event::Copy)) {
                acts.push(Action::Copy(sel.to_vec()));
            }
            if !sel.is_empty() && (pressed(i, ALT, Key::Enter) || pressed(i, CTRL, Key::I)) {
                acts.push(Action::Info(sel.to_vec()));
            }
            if let [one] = &sel[..] {
                if key(i, Key::Enter) || (one.is_dir && pressed(i, CTRL, Key::ArrowDown)) {
                    acts.push(Action::Open(one.clone()));
                }
                if key(i, Key::F2) {
                    acts.push(Action::Rename(one.clone()));
                }
                if !one.is_dir && self.keys.space(i) {
                    acts.push(Action::QuickView(one.clone()));
                }
            }
        });
    }

    /// Files and folders dragged in from the desktop (Nemo, Dolphin, …): upload into the
    /// folder row under the pointer, or into the current folder.
    pub(super) fn desktop_drops(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let own = |p: &std::path::Path| p.starts_with(out::dragged_dir());
        let hovering = ctx.input(|i| i.raw.hovered_files.iter().any(|f| !f.path.as_deref().is_some_and(own)));
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        if !hovering && dropped.is_empty() {
            self.drop_at = None;
            return;
        }
        if hovering || self.drop_at.is_none() {
            self.drop_at = Some(self.drop_place(ctx, frame));
        }
        if hovering {
            // The pointer doesn't send events during a drag: keep polling it.
            ctx.request_repaint_after(Duration::from_millis(40));
        }
        if dropped.is_empty() {
            return;
        }
        // Where the pointer was last during the drag: it can have moved on since.
        let files: Vec<PathBuf> = dropped.into_iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect();
        // Taken out of this window, and back in.
        if files.iter().any(|f| own(f)) {
            self.drop_at = None;
            self.say("To move things inside CyberTux, keep the pointer in the window".into());
            return;
        }
        match self.drop_at.take() {
            Some(DropAt::Remote(dir)) if !files.is_empty() => {
                self.status = format!("Uploading {} to {dir}", plural(files.len(), "item"));
                self.upload(files, dir);
            }
            Some(DropAt::Local) => self.say("Drop files on the server's side to upload them".into()),
            Some(DropAt::Nowhere) => self.say("Open a folder on a server first, to upload files into it".into()),
            _ => {}
        }
    }

    pub(super) fn drop_place(&self, ctx: &egui::Context, frame: &eframe::Frame) -> DropAt {
        // The dialogs in front are about something else.
        if !self.browsing() || self.modal_open() {
            return DropAt::Nowhere;
        }
        let ppp = ctx.pixels_per_point();
        let pos = crate::dnd::pointer_pos(frame).map(|(x, y)| egui::pos2(x / ppp, y / ppp));
        if pos.is_some_and(|p| self.two_sides() && self.local.rect.contains(p)) {
            return DropAt::Local;
        }
        let folder = pos.and_then(|p| self.drop_targets.iter().find(|(r, _)| r.contains(p)).map(|(_, d)| d.clone()));
        match folder.or_else(|| self.session.as_ref().map(|s| s.cwd.clone())) {
            Some(d) => DropAt::Remote(d),
            None => DropAt::Nowhere,
        }
    }

    /// Show where dragged files would go.
    pub(super) fn drop_hint(&self, ui: &egui::Ui) {
        let Some(DropAt::Remote(dir)) = &self.drop_at else { return };
        let r = ui.max_rect();
        ui.painter().rect_stroke(r.shrink(2.0), CornerRadius::same(4), Stroke::new(2.0, accent()), egui::StrokeKind::Inside);
        let here = self.session.as_ref().is_some_and(|s| s.cwd == *dir);
        let text = if here { format!("Drop to upload to {dir}") } else { format!("Drop to upload into “{}”", file_name(dir)) };
        let galley = ui.painter().layout_no_wrap(text, egui::FontId::proportional(14.0), Color32::WHITE);
        let pill = egui::Rect::from_center_size(egui::pos2(r.center().x, r.max.y - 28.0), galley.size() + Vec2::new(28.0, 14.0));
        ui.painter().rect_filled(pill, CornerRadius::same(14), accent());
        ui.painter().galley(pill.center() - galley.size() / 2.0, galley, Color32::WHITE);
    }
}
