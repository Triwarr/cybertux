//! "This file exists already": asks what should happen, with both files side by side.

use super::*;
use crate::transfers::{Answer, Answers, Looks, Question};

impl CyberTuxApp {
    /// For transfers that are started together: "do this for all" is about all of them.
    pub(super) fn answers(&self, transfers: usize) -> Arc<Answers> {
        let send = self.send();
        Answers::new(Arc::new(move |q| send(Event::Exists(q))), transfers)
    }

    /// Start several transfers together.
    pub(super) fn queue_jobs(&mut self, remote: &SharedRemote, jobs: Vec<Job>) {
        if jobs.is_empty() {
            return;
        }
        let answers = self.answers(jobs.len());
        for job in jobs {
            let req = self.request(remote.clone(), job);
            self.queue.push(&self.rt, Request { answers: answers.clone(), ..req });
        }
        self.transfers_open |= self.settings.open_transfers;
    }

    /// The question to answer now, if any. Those of stopped transfers are forgotten.
    pub(super) fn exists_asked(&mut self, q: Question) {
        self.questions.push_back(q);
        // It can't be seen while the window is minimized.
        if self.ctx.input(|i| i.viewport().minimized) == Some(true) {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational));
        }
    }

    pub(super) fn exists_dialog(&mut self, ctx: &egui::Context) {
        self.questions.retain(|q| !q.answer.is_closed());
        let press = self.press(Dlg::Exists);
        let Some(q) = self.questions.front() else { return };
        let mut clicked = None;
        let all_id = Id::unique("exists_all");
        let mut all = ctx.data(|d| d.get_temp(all_id)).unwrap_or(false);
        if self.settings.ocean() {
            clicked = self.which_one(ctx, q, &mut all);
        } else {
        modal(Id::unique("exists")).show(ctx, |ui| {
            ui.set_width(470.0);
            ui.heading("Replace this file?");
            ui.add_space(2.0);
            ui.label(format!("“{}” exists already {} {}.", q.name, if q.on_server { "on the server, in" } else { "on this computer, in" }, q.folder));
            ui.add_space(8.0);
            let newer = match (q.there.modified, q.new.modified) {
                (Some(a), Some(b)) if (a - b).abs() > 2 => Some(b > a),
                _ => None,
            };
            let same = q.there.size.is_some() && q.there.size == q.new.size && newer.is_none();
            ui.columns(2, |c| {
                let (there, here) = if q.on_server { ("On the server now", if matches!(q.transfer.job, Job::Relay(_)) { "The one that comes" } else { "Yours" }) } else { ("On this computer now", "From the server") };
                looks(&mut c[0], there, &q.there, newer == Some(false));
                looks(&mut c[1], here, &q.new, newer == Some(true));
            });
            if same {
                ui.add_space(4.0);
                ui.label(RichText::new("They have the same size and date, so they're probably identical.").small().color(muted()));
            } else if newer == Some(false) {
                ui.add_space(4.0);
                ui.label(RichText::new("Careful: the one that would be replaced is newer.").small().color(error()));
            }
            ui.add_space(8.0);
            if q.more {
                ui.checkbox(&mut all, "Do this for all files that exist already");
                ui.add_space(4.0);
            }
            ui.separator();
            clicked = super::dialogs::buttons(ui, "Replace", Some(accent_fill()), &["Keep Both", "Skip", "Stop"]);
        });
        }
        ctx.data_mut(|d| d.insert_temp(all_id, all));
        let mode = match clicked {
            Some(0) => OverwriteMode::Overwrite,
            Some(1) => OverwriteMode::Rename,
            Some(2) => OverwriteMode::Skip,
            Some(_) => {
                // Everything that was started together with it.
                let q = self.questions.pop_front().unwrap();
                self.queue.items.iter().filter(|t| Arc::ptr_eq(&t.answers, &q.transfer.answers)).for_each(|t| t.stop());
                return;
            }
            None if press.esc => OverwriteMode::Skip,
            None => return,
        };
        let q = self.questions.pop_front().unwrap();
        let _ = q.answer.send(Answer { mode, all: all && q.more });
        ctx.data_mut(|d| d.insert_temp(all_id, false));
    }
}

pub(super) fn looks(ui: &mut egui::Ui, title: &str, l: &Looks, newer: bool) {
    egui::Frame::new().fill(toolbar_bg()).corner_radius(6).inner_margin(10.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(RichText::new(title).small().color(muted()));
            if newer {
                ui.label(RichText::new("newer").small().strong().color(success()));
            }
        });
        ui.label(RichText::new(l.size.map(fmt_size).unwrap_or_else(|| "Unknown size".into())).strong());
        ui.label(l.modified.map(fmt_time).unwrap_or_else(|| "Unknown date".into()));
    });
}
