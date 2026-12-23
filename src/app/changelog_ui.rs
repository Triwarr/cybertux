//! What changed in each version, to read in CyberTux itself.

use super::*;
use crate::update::{self, is_newer};
use egui::text::{LayoutJob, TextFormat};

/// The changes up to this version. Those of a newer one come from GitHub.
const OURS: &str = include_str!("../../CHANGELOG.md");

#[derive(Debug, Clone, PartialEq)]
enum Line {
    Version { number: String, date: String },
    Heading(String),
    Text(String),
    Point(String),
}

#[derive(Default)]
pub(super) struct Changelog {
    pub open: bool,
    /// The answer that's still wanted.
    id: u64,
    /// The newer version it's about, if any.
    newer: Option<String>,
    state: State,
    /// Show it from the top.
    top: bool,
}

#[derive(Default)]
enum State {
    #[default]
    Empty,
    Loading,
    Read(Vec<Line>),
    /// Couldn't get that of the newer version.
    Failed(String),
}

/// The Markdown that's used in CHANGELOG.md: `## 1.2.3 (date)`, `**Heading**`, text and
/// lists. Lines that belong together are joined.
fn parse(text: &str) -> Vec<Line> {
    let mut out: Vec<Line> = Vec::new();
    let mut goes_on = false;
    for l in text.lines() {
        let t = l.trim();
        if let Some(v) = t.strip_prefix("## ") {
            let (number, date) = v.split_once(' ').unwrap_or((v, ""));
            out.push(Line::Version { number: number.into(), date: date.trim_matches(['(', ')', ' ']).into() });
        } else if let Some(p) = t.strip_prefix("- ") {
            out.push(Line::Point(p.into()));
        } else if let (true, Some(Line::Text(s) | Line::Point(s))) = (goes_on && !t.is_empty(), out.last_mut()) {
            s.push(' ');
            s.push_str(t);
            continue;
        } else if !t.is_empty() && !t.starts_with('#') {
            out.push(Line::Text(t.into()));
        }
        goes_on = !t.is_empty() && !t.starts_with('#');
    }
    // A line that's bold as a whole, or up to a remark in brackets, is a heading.
    for l in &mut out {
        if let Line::Text(t) = l {
            let bold = t.strip_prefix("**").and_then(|t| t.split_once("**"));
            if let Some((h, rest)) = bold.filter(|(_, r)| r.is_empty() || r.starts_with(" (") && r.ends_with(')')) {
                *l = Line::Heading(format!("{h}{rest}"));
            }
        }
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Style {
    Plain,
    Strong,
    Code,
}

/// Text with **bold**, `code` and [links](…), of which only the words are shown.
fn styled(text: &str) -> Vec<(String, Style)> {
    let mut out: Vec<(String, Style)> = Vec::new();
    let mut plain = String::new();
    let mut rest = text;
    while let Some(c) = rest.chars().next() {
        let marked = |mark: &str| rest.strip_prefix(mark).and_then(|r| r.split_once(mark)).filter(|(t, _)| !t.is_empty());
        let link = || rest.strip_prefix('[')?.split_once("](").and_then(|(t, r)| Some((t, r.split_once(')')?.1))).filter(|(t, _)| !t.contains([']', '[']));
        let found = marked("**").map(|f| (f, Style::Strong)).or_else(|| marked("`").map(|f| (f, Style::Code)));
        if let Some(((t, after), style)) = found {
            if !plain.is_empty() {
                out.push((std::mem::take(&mut plain), Style::Plain));
            }
            out.push((t.into(), style));
            rest = after;
        } else if let Some((t, after)) = link() {
            plain.push_str(t);
            rest = after;
        } else {
            plain.push(c);
            rest = &rest[c.len_utf8()..];
        }
    }
    if !plain.is_empty() {
        out.push((plain, Style::Plain));
    }
    out
}

fn rich(ui: &egui::Ui, text: &str) -> LayoutJob {
    let (v, size) = (ui.visuals(), egui::TextStyle::Body.resolve(ui.style()).size);
    let mut job = LayoutJob::default();
    for (t, style) in styled(text) {
        let format = match style {
            Style::Plain => TextFormat::simple(egui::FontId::proportional(size), v.text_color()),
            Style::Strong => TextFormat::simple(egui::FontId::proportional(size), v.strong_text_color()),
            Style::Code => TextFormat { background: v.extreme_bg_color, ..TextFormat::simple(egui::FontId::monospace(size - 1.0), v.text_color()) },
        };
        job.append(&t, 0.0, format);
    }
    job
}

fn show(ui: &mut egui::Ui, lines: &[Line]) {
    let current = env!("CARGO_PKG_VERSION");
    for (i, l) in lines.iter().enumerate() {
        match l {
            Line::Version { number, date } => {
                if i > 0 {
                    ui.add_space(10.0);
                    ui.separator();
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.heading(number);
                    if is_newer(number, current) {
                        ui.label(RichText::new("new").small().color(accent()));
                    } else if number == current {
                        ui.label(RichText::new("the version you have").small().color(muted()));
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(date).small().color(muted())));
                });
            }
            Line::Heading(t) => {
                ui.add_space(6.0);
                ui.label(RichText::new(t).strong());
            }
            Line::Text(t) => {
                ui.add_space(2.0);
                ui.add(egui::Label::new(rich(ui, t)).wrap());
            }
            Line::Point(t) => {
                ui.horizontal_top(|ui| {
                    ui.add_space(6.0);
                    ui.label("•");
                    ui.add(egui::Label::new(rich(ui, t)).wrap());
                });
            }
        }
    }
}

impl CyberTuxApp {
    /// Open the changelog; `newer` is a version that can be downloaded.
    pub(super) fn show_changelog(&mut self, newer: Option<String>) {
        let id = self.new_id();
        let c = &mut self.changelog;
        c.top = !c.open || c.newer != newer;
        c.open = true;
        ctx_to_front(&self.ctx);
        if c.newer == newer && matches!(c.state, State::Read(_) | State::Loading) {
            return;
        }
        (c.newer, c.id) = (newer.clone(), id);
        let Some(version) = newer else {
            c.state = State::Read(parse(OURS));
            return;
        };
        c.state = State::Loading;
        let send = self.send();
        self.rt.spawn(async move {
            let r = update::changelog(&version).await.map_err(|e| crate::net::plain(&e));
            send(Event::Changelog(id, r));
        });
    }

    pub(super) fn got_changelog(&mut self, id: u64, r: Result<String, String>) {
        if id != self.changelog.id {
            return;
        }
        self.changelog.state = match r.map(|t| parse(&t)) {
            Ok(l) if l.iter().any(|l| matches!(l, Line::Version { .. })) => State::Read(l),
            Ok(_) => State::Failed("there's nothing in it".into()),
            Err(e) => State::Failed(e),
        };
    }

    pub(super) fn changelog_window(&mut self, ctx: &egui::Context) {
        if !self.changelog.open {
            return;
        }
        let press = self.press(Dlg::Changelog);
        let c = &mut self.changelog;
        let (mut open, mut again) = (true, false);
        let mut close = false;
        let room = ctx.content_rect().size();
        egui::Window::new("What's New in CyberTux")
            .id(window_id(Dlg::Changelog))
            .pivot(egui::Align2::CENTER_CENTER)
            .default_pos(ctx.content_rect().center())
            .open(&mut open)
            .collapsible(false)
            .default_size([(room.x - 80.0).min(560.0), (room.y - 120.0).min(440.0)])
            .min_size([320.0, 200.0])
            .show(ctx, |ui| {
                egui::Panel::bottom("changelog_buttons").show_separator_line(false).frame(egui::Frame::new().inner_margin(egui::Margin { top: 8, ..Default::default() })).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.hyperlink_to("All releases on GitHub", update::RELEASES);
                        close = super::dialogs::buttons(ui, "Close", None, &[]).is_some();
                    });
                });
                let mut area = egui::ScrollArea::vertical().auto_shrink([false, false]);
                if std::mem::take(&mut c.top) {
                    area = area.vertical_scroll_offset(0.0);
                }
                // (Room for the scroll bar.)
                let room = egui::Frame::new().inner_margin(egui::Margin { right: 12, ..Default::default() });
                area.show(ui, |ui| room.show(ui, |ui| match &c.state {
                    State::Read(lines) => show(ui, lines),
                    State::Loading | State::Empty => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Getting the list of changes…");
                        });
                    }
                    State::Failed(e) => {
                        let v = c.newer.as_deref().unwrap_or_default();
                        ui.label(format!("Couldn't get the changes of version {v}: {e}"));
                        again = ui.button("  Try Again  ").clicked();
                        ui.add_space(6.0);
                        show(ui, &parse(OURS));
                    }
                }));
            });
        if again {
            let v = c.newer.clone();
            self.show_changelog(v);
        }
        if !open || close || press.esc {
            self.changelog.open = false;
        }
    }
}

/// Windows can be behind each other: show this one in front.
fn ctx_to_front(ctx: &egui::Context) {
    ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, window_id(Dlg::Changelog)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_own_changelog() {
        let l = parse(OURS);
        // The version that's being built has to be in it, on top.
        assert!(matches!(&l[0], Line::Version { number, date } if number == env!("CARGO_PKG_VERSION") && !date.is_empty()), "{:?}", l[0]);
        let versions: Vec<&String> = l.iter().filter_map(|l| if let Line::Version { number, .. } = l { Some(number) } else { None }).collect();
        assert!(versions.windows(2).all(|v| is_newer(v[0], v[1])), "{versions:?}");
        assert!(l.iter().filter(|l| matches!(l, Line::Heading(_))).count() > 5);
        // No marks are left over.
        for l in &l {
            let (Line::Text(t) | Line::Point(t)) = l else { continue };
            let shown: String = styled(t).into_iter().map(|s| s.0).collect();
            assert!(!shown.contains("**") && !shown.contains('`') && !shown.contains("]("), "{shown}");
        }
    }

    #[test]
    fn lines_and_marks() {
        let l = parse("# Changelog\n\n## 1.2.0 (1 May 2027)\n\n**New** (File menu)\n- one\n  goes on\n- two\n\n**Bold** starts a\nsentence.\n\nLast\n## 1.1.0\n");
        let v = |n: &str, d: &str| Line::Version { number: n.into(), date: d.into() };
        assert_eq!(
            l,
            [v("1.2.0", "1 May 2027"), Line::Heading("New (File menu)".into()), Line::Point("one goes on".into()), Line::Point("two".into()), Line::Text("**Bold** starts a sentence.".into()), Line::Text("Last".into()), v("1.1.0", "")]
        );
        let s = |t: &str| styled(t).into_iter().map(|(t, s)| format!("{}{t}", match s { Style::Plain => "", Style::Strong => "B:", Style::Code => "C:" })).collect::<Vec<_>>();
        assert_eq!(s("a **b** `c` [d](http://e) f"), ["a ", "B:b", " ", "C:c", " d f"]);
        assert_eq!(s("2 * 3 ** [x] ` é"), ["2 * 3 ** [x] ` é"]);
        assert!(s("").is_empty());
    }
}
