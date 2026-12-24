//! Somebody else changed a file on the server while it was being edited here. Nothing is
//! overwritten until the user has chosen.

use super::dialogs::buttons;
use super::edit::{Fetch, For};
use super::*;
use crate::remote::Version;
use crate::transfers::Looks;
use similar::{ChangeTag, TextDiff};
use std::path::Path;

pub(super) struct Conflict {
    /// What's on the server now. None: it was deleted there.
    pub now: Option<Version>,
    /// The user wants to think about it.
    pub later: bool,
    compare: Compare,
}

enum Compare {
    No,
    Loading,
    Lines(Vec<Row>),
    /// Why there's nothing to see.
    Cannot(String),
}

/// A line of both versions together.
#[derive(Debug, PartialEq)]
enum Row {
    Same(usize, usize, String),
    There(usize, String),
    Here(usize, String),
    /// So many lines are the same.
    Gap(usize),
}

impl Conflict {
    pub fn new(now: Option<Version>) -> Conflict {
        Conflict { now, later: false, compare: Compare::No }
    }
}

/// Files with more than this aren't compared line by line.
const COMPARE_MAX: u64 = 4_000_000;

/// The differences, with a few lines around each.
fn rows(there: &str, here: &str) -> Vec<Row> {
    let mut c = TextDiff::configure();
    c.timeout(Duration::from_secs(3));
    let d = c.diff_lines(there, here);
    let mut out = Vec::new();
    let mut at = 0;
    for group in d.grouped_ops(3) {
        let from = group.first().map_or(0, |o| o.old_range().start);
        if from > at {
            out.push(Row::Gap(from - at));
        }
        for op in &group {
            for ch in d.iter_changes(op) {
                let line: String = ch.value().trim_end_matches(['\n', '\r']).replace('\t', "    ").chars().take(2000).collect();
                out.push(match (ch.tag(), ch.old_index(), ch.new_index()) {
                    (ChangeTag::Delete, Some(a), _) => Row::There(a + 1, line),
                    (ChangeTag::Insert, _, Some(b)) => Row::Here(b + 1, line),
                    (_, a, b) => Row::Same(a.unwrap_or(0) + 1, b.unwrap_or(0) + 1, line),
                });
            }
        }
        at = group.last().map_or(at, |o| o.old_range().end);
    }
    let all = d.old_slices().len();
    if !out.is_empty() && all > at {
        out.push(Row::Gap(all - at));
    }
    out
}

fn compare_files(there: &Path, here: &Path) -> Compare {
    let big = [there, here].iter().any(|p| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0) > COMPARE_MAX);
    if big {
        return Compare::Cannot("They're too big to compare line by line.".into());
    }
    let (Ok(a), Ok(b)) = (std::fs::read(there), std::fs::read(here)) else { return Compare::Cannot("They can't be read.".into()) };
    if a == b {
        return Compare::Cannot("Both are exactly the same.".into());
    }
    if a.contains(&0) || b.contains(&0) {
        return Compare::Cannot("They aren't text, so there are no lines to compare.".into());
    }
    let r = rows(&String::from_utf8_lossy(&a), &String::from_utf8_lossy(&b));
    if r.is_empty() { Compare::Cannot("Only the ends of the lines are different.".into()) } else { Compare::Lines(r) }
}

fn draw(ui: &mut egui::Ui, rows: &[Row]) {
    let font = egui::FontId::monospace(12.5);
    let high = 17.0;
    ui.horizontal(|ui| {
        for (c, t) in [(error(), "− only on the server"), (success(), "+ only in yours")] {
            ui.label(RichText::new(t).size(12.0).color(c));
            ui.add_space(8.0);
        }
    });
    ui.add_space(2.0);
    egui::Frame::new().stroke(Stroke::new(1.0, border())).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        egui::ScrollArea::both().auto_shrink([false, true]).max_height(320.0).show_rows(ui, high, rows.len(), |ui, range| {
            for r in &rows[range] {
                let n = |n: Option<usize>| n.map_or("     ".to_string(), |n| format!("{n:>5}"));
                let (nums, sign, line, col) = match r {
                    Row::Same(a, b, l) => (format!("{}{}", n(Some(*a)), n(Some(*b))), ' ', l.as_str(), None),
                    Row::There(a, l) => (format!("{}{}", n(Some(*a)), n(None)), '-', l.as_str(), Some(error())),
                    Row::Here(b, l) => (format!("{}{}", n(None), n(Some(*b))), '+', l.as_str(), Some(success())),
                    Row::Gap(k) => (format!("      ⋯ {} the same", if *k == 1 { "1 line is".to_string() } else { format!("{k} lines are") }), ' ', "", None),
                };
                let mut job = egui::text::LayoutJob::default();
                let f = |c: Color32| egui::TextFormat::simple(font.clone(), c);
                job.append(&nums, 0.0, f(muted()));
                job.append(&format!("  {sign} "), 0.0, f(col.unwrap_or(muted())));
                job.append(line, 0.0, f(text()));
                job.wrap.max_width = f32::INFINITY;
                let g = ui.painter().layout_job(job);
                let (rect, _) = ui.allocate_exact_size(Vec2::new(g.size().x.max(ui.available_width()), high), Sense::hover());
                if let Some(c) = col {
                    ui.painter().rect_filled(rect, 0.0, c.gamma_multiply(0.14));
                }
                ui.painter().galley(rect.min + Vec2::new(0.0, (high - g.size().y) / 2.0), g, text());
            }
        });
    });
}

impl CyberTuxApp {
    pub(super) fn conflict_open(&self) -> bool {
        self.edits.iter().any(|w| w.conflict.as_ref().is_some_and(|c| !c.later))
    }

    pub(super) fn conflict_dialog(&mut self, ctx: &egui::Context) {
        let press = self.press(Dlg::Conflict);
        let Some(i) = self.edits.iter().position(|w| w.conflict.as_ref().is_some_and(|c| !c.later)) else { return };
        let w = &self.edits[i];
        let Some(c) = &w.conflict else { return };
        let name = file_name(&w.remote_path);
        let here = std::fs::metadata(&w.local).ok();
        let yours = Looks { size: here.as_ref().map(|m| m.len()), modified: here.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64) };
        let comparing = !matches!(c.compare, Compare::No);
        let mut clicked = None;
        let room = ctx.content_rect().width() - 80.0;
        modal(Id::unique("conflict")).show(ctx, |ui| {
            ui.set_width(if comparing { room.min(820.0) } else { 480.0 });
            ui.heading(if c.now.is_some() { "Someone else changed this file" } else { "This file is gone from the server" });
            ui.add_space(2.0);
            ui.label(match &c.now {
                Some(_) => format!("“{name}” on the server isn't the version you opened anymore. Your changes haven't been uploaded, and nothing was overwritten."),
                None => format!("“{name}” was deleted or renamed on the server while you were editing it. Your changes are still here."),
            });
            ui.add_space(8.0);
            if let Some(v) = &c.now {
                ui.columns(2, |col| {
                    exists_ui::looks(&mut col[0], "On the server now", &Looks { size: v.size, modified: v.modified }, false);
                    exists_ui::looks(&mut col[1], "Yours", &yours, false);
                });
                ui.add_space(6.0);
            }
            match &c.compare {
                Compare::No => {}
                Compare::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Getting the version on the server…");
                    });
                }
                Compare::Lines(r) => draw(ui, r),
                Compare::Cannot(why) => {
                    ui.label(RichText::new(why).color(muted()));
                }
            }
            ui.add_space(4.0);
            ui.label(RichText::new("Press Esc to decide later. Until then your changes stay on this computer.").small().color(muted()));
            ui.add_space(4.0);
            ui.separator();
            clicked = match (&c.now, comparing) {
                (None, _) => buttons(ui, "Upload It Again", Some(accent_fill()), &["Save as Copy"]),
                (_, false) => buttons(ui, "Compare", Some(accent_fill()), &["Overwrite", "Save as Copy", "Reload"]).map(|n| if n == 0 { 3 } else { n - 1 }),
                (_, true) => buttons(ui, "Overwrite", None, &["Save as Copy", "Reload"]),
            };
        });
        let send = self.send();
        let w = &mut self.edits[i];
        let c = w.conflict.as_mut().unwrap();
        match clicked {
            Some(0) => {
                // What was shown may go. If it changed again since, there's another question.
                w.base.set(c.now.clone());
                w.conflict = None;
                self.send_edit(i);
            }
            Some(1) => {
                c.later = true;
                let (remote, path, local) = (w.remote.clone(), w.remote_path.clone(), w.local.clone());
                self.rt.spawn(async move {
                    let dir = parent_path(&path);
                    let free = async {
                        let used: HashSet<String> = remote.fresh(false).await?.list(&dir).await?.into_iter().map(|e| e.name).collect();
                        anyhow::Ok(crate::model::unique_name(&file_name(&path), |n| n == file_name(&path) || used.contains(n)))
                    };
                    match free.await {
                        Ok(n) => send(Event::EditRenamed { local, path: join_path(&dir, &n) }),
                        Err(e) => send(Event::Tell(crate::net::plain(&e.context(format!("Can't look into {dir}"))), true)),
                    }
                });
            }
            Some(2) => {
                c.later = true;
                let (remote, e, local) = (w.remote.clone(), entry_of(&w.remote_path, c.now.as_ref()), w.local.clone());
                self.fetch(remote, e, local, For::Reload);
            }
            Some(_) => {
                c.compare = Compare::Loading;
                let (remote, e) = (w.remote.clone(), entry_of(&w.remote_path, c.now.as_ref()));
                let dir = w.local.with_file_name("on the server");
                let _ = std::fs::create_dir_all(&dir);
                let to = dir.join(w.local.file_name().unwrap_or_default());
                self.fetch(remote, e, to, For::Compare);
            }
            None if press.esc => {
                c.later = true;
                self.status = "Not uploaded. Click “Editing” below to decide".into();
            }
            None => {}
        }
    }

    /// The version on the server is here too.
    pub(super) fn compare_ready(&mut self, f: &Fetch) {
        let Some(w) = self.edits.iter_mut().find(|w| w.local.parent() == f.local.parent().and_then(Path::parent)) else { return };
        let Some(c) = &mut w.conflict else { return };
        // This is what the user sees, so this is what they decide about.
        c.now = Some(f.base.clone());
        c.compare = compare_files(&f.local, &w.local);
    }

    /// "Save as Copy": from now on the user edits the copy.
    pub(super) fn edit_renamed(&mut self, local: PathBuf, path: String) {
        let Some(i) = self.edits.iter().position(|w| w.local == local) else { return };
        let w = &mut self.edits[i];
        w.base.set(None);
        w.conflict = None;
        w.remote_path = path;
        let name = file_name(&w.remote_path);
        self.send_edit(i);
        self.renote_edit(&local);
        self.look_renamed(&local, &name);
        self.say(format!("Your version is called “{name}”"));
    }
}

fn entry_of(path: &str, v: Option<&Version>) -> RemoteEntry {
    RemoteEntry { name: file_name(path), path: path.to_string(), is_dir: false, size: v.and_then(|v| v.size), modified: v.and_then(|v| v.modified), permissions: None, is_link: false, prec: v.map_or(1, |v| v.prec.max(1)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn differences() {
        let a: String = (1..=30).map(|i| format!("line {i}\n")).collect();
        let b = a.replace("line 15\n", "line fifteen\nand more\n");
        let r = rows(&a, &b);
        assert_eq!(r[0], Row::Gap(11));
        assert_eq!(r[1], Row::Same(12, 12, "line 12".into()));
        assert_eq!(r[4], Row::There(15, "line 15".into()));
        assert_eq!(r[5], Row::Here(15, "line fifteen".into()));
        assert_eq!(r[6], Row::Here(16, "and more".into()));
        assert_eq!(r[7], Row::Same(16, 17, "line 16".into()));
        assert_eq!(r.last(), Some(&Row::Gap(12)));
        assert!(rows("a\n", "a\n").is_empty());
    }
}
