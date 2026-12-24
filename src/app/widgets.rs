//! Small widgets, and how things are shown: sizes, dates, names.

use super::*;
use icons::pal::Look;

/// A Windows-ribbon-style toolbar button: big icon above a small label.
/// A label ending in " ▾" gets a drop-down caret instead.
pub(super) fn tool_button(ui: &mut egui::Ui, icon: Icon, label: &str, enabled: bool) -> egui::Response {
    let (label, dropdown) = match label.strip_suffix(" ▾") {
        Some(l) => (l, true),
        None => (label, false),
    };
    let font = egui::FontId::proportional(11.5);
    let label_w = ui.fonts_mut(|f| f.layout_no_wrap(label.to_string(), font.clone(), Color32::BLACK).size().x) + if dropdown { 10.0 } else { 0.0 };
    let size = Vec2::new((label_w + 16.0).max(58.0), 52.0);
    let (rect, resp) = ui.allocate_exact_size(size, if enabled { Sense::click() } else { Sense::hover() });
    let p = ui.painter();
    if enabled && resp.hovered() {
        p.rect(rect, CornerRadius::same(3), hover_bg(), Stroke::new(1.0, hover_stroke()), egui::StrokeKind::Inside);
    }
    let col = if enabled { text() } else { disabled() };
    let icol = if enabled { accent() } else { disabled() };
    let ir = egui::Rect::from_center_size(rect.center_top() + Vec2::new(0.0, 18.0), Vec2::splat(24.0));
    icons::paint(p, ir, icon, icol);
    let lc = rect.center_bottom() - Vec2::new(if dropdown { 5.0 } else { 0.0 }, 10.0);
    let galley = p.layout_no_wrap(label.to_string(), font, col);
    let lr = egui::Rect::from_center_size(lc, galley.size());
    p.galley(lr.min, galley, col);
    if dropdown {
        let cr = egui::Rect::from_center_size(egui::pos2(lr.max.x + 6.0, lc.y), Vec2::splat(9.0));
        icons::paint(p, cr, Icon::Caret, col);
    }
    resp
}

/// The little arrow of something that opens a menu. Drawn, since not every computer has a letter for it.
pub(super) fn caret(ui: &egui::Ui, x: f32, y: f32, col: Color32) {
    icons::paint(ui.painter(), egui::Rect::from_center_size(egui::pos2(x, y), Vec2::splat(11.0)), Icon::Caret, col);
}

/// Behind a list: nothing, when it's on glass.
pub(super) fn list_bg(usual: Color32) -> Color32 {
    if icons::pal::look() == Look::Hall { Color32::TRANSPARENT } else { usual }
}

/// A question in front of everything else.
pub(super) fn modal(id: Id) -> Modal {
    let m = Modal::new(id);
    if icons::pal::look() == Look::Classic {
        return m;
    }
    let shadow = egui::Shadow { offset: [0, 8], blur: 30, spread: 0, color: Color32::from_black_alpha(60) };
    m.frame(egui::Frame::new().fill(bg()).corner_radius(24).inner_margin(22).shadow(shadow)).backdrop_color(Color32::from_black_alpha(60))
}

pub(super) fn apply_style(ctx: &egui::Context, pref: store::Appearance, look: Look) {
    icons::pal::set_look(look);
    for theme in [egui::Theme::Light, egui::Theme::Dark] {
        let dark = theme == egui::Theme::Dark;
        icons::pal::set_dark(dark);
        ctx.style_mut_of(theme, |s| {
            *s = egui::Style { visuals: if dark { egui::Visuals::dark() } else { egui::Visuals::light() }, ..Default::default() };
            s.visuals.selection.bg_fill = select_bg();
            s.visuals.selection.stroke = Stroke::new(1.0, text());
            s.visuals.hyperlink_color = accent();
            s.visuals.panel_fill = bg();
            s.visuals.window_fill = if dark { Color32::from_rgb(0x2b, 0x2b, 0x2b) } else { Color32::from_rgb(0xf9, 0xf9, 0xf9) };
            s.visuals.extreme_bg_color = if dark { Color32::from_rgb(0x18, 0x18, 0x18) } else { Color32::WHITE };
            s.visuals.faint_bg_color = if dark { Color32::from_gray(0x26) } else { Color32::from_gray(248) };
            s.visuals.widgets.hovered.weak_bg_fill = hover_bg();
            s.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, hover_stroke());
            s.visuals.widgets.inactive.weak_bg_fill = if dark { Color32::from_gray(0x37) } else { Color32::from_rgb(0xfd, 0xfd, 0xfd) };
            s.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, if dark { Color32::from_gray(0x50) } else { Color32::from_gray(205) });
            s.visuals.widgets.active.weak_bg_fill = select_bg();
            if dark {
                // egui's dark text is quite dim; file names should read clearly.
                s.visuals.widgets.noninteractive.fg_stroke.color = Color32::from_gray(0xdc);
                s.visuals.widgets.inactive.fg_stroke.color = Color32::from_gray(0xe6);
            }
            s.visuals.window_corner_radius = CornerRadius::same(6);
            s.visuals.menu_corner_radius = CornerRadius::same(4);
            for w in [&mut s.visuals.widgets.inactive, &mut s.visuals.widgets.hovered, &mut s.visuals.widgets.active, &mut s.visuals.widgets.noninteractive] {
                w.corner_radius = CornerRadius::same(3);
            }
            // The default small text is hard to read.
            s.text_styles.insert(egui::TextStyle::Small, egui::FontId::proportional(10.5));
            s.spacing.button_padding = Vec2::new(8.0, 4.0);
            s.spacing.interact_size.y = 24.0;
            // File-manager behaviour: clicks on rows select rows, not label text.
            s.interaction.selectable_labels = false;
            match look {
                Look::Classic => {}
                Look::Ocean => super::future::look::style(s, &super::future::look::Pal::new(dark)),
                Look::Hall => super::warehouse::style(s),
            }
        });
    }
    ctx.set_theme(match pref {
        // It's night in there.
        _ if look == Look::Hall => egui::ThemePreference::Dark,
        store::Appearance::System => egui::ThemePreference::System,
        store::Appearance::Light => egui::ThemePreference::Light,
        store::Appearance::Dark => egui::ThemePreference::Dark,
    });
    icons::pal::set_dark(ctx.theme() == egui::Theme::Dark);
}

/// The address of an item, as it can be used elsewhere.
pub(super) fn entry_url(bm: &Bookmark, path: &str) -> String {
    let mut b = bm.clone();
    b.path = String::new();
    let path: Vec<String> = path.split('/').map(pct_encode).collect();
    format!("{}{}", b.url().trim_end_matches('/'), path.join("/"))
}

pub(super) fn protocol_color(p: Protocol) -> Color32 {
    match p {
        Protocol::Sftp => Color32::from_rgb(0x3b, 0x4a, 0x63),
        Protocol::Ftp | Protocol::Ftps => Color32::from_rgb(0x2b, 0x6c, 0xb0),
        Protocol::WebDav | Protocol::WebDavs => Color32::from_rgb(0x6b, 0x46, 0xc1),
        Protocol::S3 => Color32::from_rgb(0xdd, 0x6b, 0x20),
        Protocol::AzureBlob => Color32::from_rgb(0x00, 0x78, 0xd4),
        Protocol::Gcs => Color32::from_rgb(0x34, 0xa8, 0x53),
        Protocol::B2 => Color32::from_rgb(0xe5, 0x3e, 0x3e),
    }
}

pub(super) const CTRL: egui::Modifiers = egui::Modifiers::COMMAND;

pub(super) const CTRL_SHIFT: egui::Modifiers = egui::Modifiers { shift: true, ..egui::Modifiers::COMMAND };

/// Was this key combination pressed? Looks at the modifier keys at the moment of the key
/// press, so quick presses aren't missed. Holding the key down doesn't count again.
pub(super) fn pressed(i: &egui::InputState, mods: egui::Modifiers, key: Key) -> bool {
    i.events.iter().any(|e| matches!(e, egui::Event::Key { key: k, pressed: true, repeat: false, modifiers, .. } if *k == key && modifiers.matches_exact(mods)))
}

/// The same for a key without Ctrl, Alt or Shift.
pub(super) fn key(i: &egui::InputState, key: Key) -> bool {
    pressed(i, egui::Modifiers::NONE, key)
}

/// How a key combination is called on this computer: on a Mac "Ctrl+Shift+N" is ⇧⌘N.
pub(super) fn keys(k: &'static str) -> std::borrow::Cow<'static, str> {
    if cfg!(target_os = "macos") { mac_keys(k).into() } else { k.into() }
}

fn mac_keys(k: &str) -> String {
    // Some are other keys on a Mac.
    let k = match k {
        "Ctrl+H" => "Ctrl+Shift+.",
        "Alt+Enter" => "Ctrl+I",
        "Alt+Left" => "Ctrl+[",
        "Alt+Right" => "Ctrl+]",
        "Del" => "Ctrl+Del",
        k => k,
    };
    let mut parts: Vec<&str> = k.split('+').collect();
    let last = match parts.pop().unwrap_or_default() {
        "Up" => "↑",
        "Down" => "↓",
        "Del" => "⌫",
        k => k,
    };
    let has = |m, sign| if parts.contains(&m) { sign } else { "" };
    format!("{}{}{}{last}", has("Alt", "⌥"), has("Shift", "⇧"), has("Ctrl", "⌘"))
}

/// Delete the selection. A Mac's keyboard has only the key that others call Backspace, and
/// there it needs ⌘ (as in Finder).
pub(super) fn delete_key(i: &egui::InputState) -> bool {
    key(i, Key::Delete) || cfg!(target_os = "macos") && pressed(i, CTRL, Key::Backspace)
}

/// To the enclosing folder.
pub(super) fn up_key(i: &egui::InputState) -> bool {
    !cfg!(target_os = "macos") && key(i, Key::Backspace)
}

/// Show or hide hidden files: as in Finder on a Mac, where ⌘H hides the program.
pub(super) fn hidden_key(i: &egui::InputState) -> bool {
    pressed(i, CTRL, Key::H) || cfg!(target_os = "macos") && pressed(i, CTRL_SHIFT, Key::Period)
}

/// Column widths that fill exactly `avail`: the first column (the filename) gets what the
/// others leave, and the others shrink when there isn't enough room.
pub(super) fn fit_columns(ui: &egui::Ui, avail: f32, others: &[f32]) -> Vec<f32> {
    // Every cell has a margin on both sides. A pixel too many here would make a side panel grow
    // every time it's drawn.
    let gaps = ui.visuals().table.cell_margin.sum().x * (others.len() + 1) as f32 + ui.spacing().scroll.allocated_width();
    let least = 120.0_f32.min(avail * 0.4);
    let total: f32 = others.iter().sum();
    let room = (avail - gaps - least).max(1.0);
    let k = (room / total).min(1.0);
    let mut v: Vec<f32> = others.iter().map(|w| (w * k).floor()).collect();
    v.insert(0, (avail - gaps - v.iter().sum::<f32>()).max(1.0));
    v
}

/// The title of a column, with an arrow when the list is sorted by it. True: it was clicked.
pub(super) fn column_title(ui: &mut egui::Ui, label: &str, c: SortCol, sort: SortCol, asc: bool) -> bool {
    let draw = |ui: &mut egui::Ui| {
        let r = ui.add(egui::Label::new(RichText::new(label).strong()).sense(Sense::click()));
        if sort == c {
            let (ar, _) = ui.allocate_exact_size(Vec2::splat(12.0), Sense::hover());
            icons::paint(ui.painter(), ar, if asc { Icon::SortUp } else { Icon::SortDown }, muted());
        }
        r.clicked()
    };
    if c == SortCol::Size { right(ui, draw) } else { draw(ui) }
}

/// The line on the left of a column title, which can be dragged to change the column's width.
/// Returns true when dragging has ended.
pub(super) fn column_edge(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, width: &mut f32, shown: f32) -> bool {
    let r = ui.max_rect();
    let x = r.left() - f32::from(ui.visuals().table.cell_margin.left);
    // Titles are clipped to their column, but the line lies just before it.
    let old = ui.clip_rect();
    ui.set_clip_rect(old.expand2(Vec2::new(8.0, 0.0)));
    let resp = ui.interact(egui::Rect::from_x_y_ranges(x - 4.0..=x + 4.0, r.y_range()), ui.scope_id().with(id), Sense::drag());
    let hot = resp.hovered() || resp.dragged();
    ui.painter().vline(x, r.shrink2(Vec2::new(0.0, if hot { 0.0 } else { 3.0 })).y_range(), Stroke::new(if hot { 2.0 } else { 1.0 }, if hot { accent() } else { border() }));
    ui.set_clip_rect(old);
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if resp.dragged() {
        *width = (shown - resp.drag_delta().x).clamp(40.0, 800.0);
    }
    resp.drag_stopped()
}

/// Background of a row that's selected in the pane that isn't active.
pub(super) fn shade(ui: &egui::Ui, on: bool) {
    if on {
        ui.painter().rect_filled(ui.max_rect().expand(4.0), CornerRadius::ZERO, hover_bg());
    }
}

/// Something on the right of its column, like a size: then the digits stand below each other.
pub(super) fn right<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        ui.add_space(6.0);
        add(ui)
    })
    .inner
}

/// The strip above one of the two panes: whose files these are. The one that's in use has a line below it.
pub(super) fn pane_title(ui: &mut egui::Ui, icon: Icon, name: &str, about: &str, active: bool) {
    let f = egui::Frame::new().fill(toolbar_bg()).inner_margin(egui::Margin::symmetric(8, 4));
    let r = egui::Panel::top(ui.scope_id().with("pane title")).frame(f).show_separator_line(false).show(ui, |ui| {
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
            icons::paint(ui.painter(), r, icon, if active { accent() } else { muted() });
            ui.add(egui::Label::new(RichText::new(name).strong().color(if active { text() } else { muted() })).truncate());
            ui.add(egui::Label::new(RichText::new(about).size(12.0).color(muted())).truncate());
        });
    });
    let r = r.response.rect;
    ui.painter().hline(r.x_range(), r.bottom() - 1.0, Stroke::new(if active { 2.0 } else { 1.0 }, if active { accent() } else { border() }));
}

/// The strip below one of the two panes: what's in it.
pub(super) fn pane_count(ui: &mut egui::Ui, says: &str) {
    let f = egui::Frame::new().fill(toolbar_bg()).inner_margin(egui::Margin::symmetric(8, 3));
    egui::Panel::bottom(ui.scope_id().with("pane count")).frame(f).show(ui, |ui| {
        ui.add(egui::Label::new(RichText::new(says).size(12.0).color(muted())).truncate());
    });
}

/// "2 folders, 11 files · 24 MB", or how much of it is selected.
pub(super) fn counted(all: impl Iterator<Item = (bool, u64, bool)>) -> String {
    let (mut dirs, mut files, mut bytes, mut picked, mut picked_bytes, mut picked_files) = (0, 0, 0, 0, 0, 0);
    for (dir, size, sel) in all {
        if dir { dirs += 1 } else { files += 1 }
        bytes += size;
        if sel {
            picked += 1;
            picked_bytes += size;
            picked_files += usize::from(!dir);
        }
    }
    let size = |n: usize, b: u64| if n > 0 { format!(" · {}", fmt_size(b)) } else { String::new() };
    if picked > 0 {
        return format!("{picked} of {} selected{}", dirs + files, size(picked_files, picked_bytes));
    }
    let what: Vec<String> = [(dirs, "folder"), (files, "file")].iter().filter(|(n, _)| *n > 0).map(|(n, w)| plural(*n, w)).collect();
    if what.is_empty() { "Empty folder".into() } else { format!("{}{}", what.join(", "), size(files, bytes)) }
}

/// "1 file", "3 files"
pub(super) fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// “name” or "3 items".
pub(super) fn count_label(names: &[&str]) -> String {
    match names {
        [one] => format!("“{one}”"),
        many => format!("{} items", many.len()),
    }
}

/// The text that follows the pointer while dragging.
pub(super) fn drag_label(ctx: &egui::Context, pos: Option<egui::Pos2>, text: String, ok: bool) {
    if let Some(p) = pos {
        let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("cybertux_drag")));
        let galley = painter.layout_no_wrap(text, egui::FontId::proportional(13.0), Color32::WHITE);
        let size = galley.size() + Vec2::new(20.0, 10.0);
        // Keep it inside the window.
        let screen = ctx.content_rect();
        let min = (p + Vec2::new(16.0, 14.0)).min(screen.max - size).max(screen.min);
        painter.rect_filled(egui::Rect::from_min_size(min, size), CornerRadius::same(5), if ok { accent_fill() } else { Color32::from_gray(90) });
        painter.galley(min + Vec2::new(10.0, 5.0), galley, Color32::WHITE);
    }
    ctx.set_cursor_icon(if ok { egui::CursorIcon::Grabbing } else { egui::CursorIcon::NoDrop });
}

/// A drop-down with speed limits. Returns true when changed.
pub(super) fn bandwidth_combo(ui: &mut egui::Ui, id: &str, rate: &mut u64) -> bool {
    let before = *rate;
    egui::ComboBox::from_id_salt(id).width(92.0).selected_text(limits::label(*rate)).show_ui(ui, |ui| {
        for r in limits::CHOICES {
            ui.selectable_value(rate, r, limits::label(r));
        }
    });
    *rate != before
}

pub(super) fn check_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        Err("Enter a name.".into())
    } else if name == "." || name == ".." || name.contains('/') {
        Err(format!("“{name}” isn't a valid name."))
    } else {
        Ok(())
    }
}

/// "3 selected · 1.2 MB"
pub(super) fn selection_summary(sel: &[RemoteEntry]) -> Option<String> {
    if sel.is_empty() {
        return None;
    }
    let files: Vec<u64> = sel.iter().filter(|e| !e.is_dir).map(|e| e.size.unwrap_or(0)).collect();
    let size = if files.is_empty() { String::new() } else { format!(" · {}", fmt_size(files.iter().sum())) };
    Some(format!("{} selected{size}", sel.len()))
}

pub(super) fn fmt_duration(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs} s"),
        60..=3599 => format!("{} min", secs.div_ceil(60)),
        3600..=86_399 => format!("{} h {} min", secs / 3600, secs % 3600 / 60),
        _ => format!("{} days", secs / 86_400),
    }
}

pub(super) fn first_line(s: &str) -> String {
    let l = s.lines().next().unwrap_or("");
    if l.chars().count() > 140 { format!("{}…", l.chars().take(140).collect::<String>()) } else { l.to_string() }
}

pub(super) fn fmt_size(n: u64) -> String {
    humansize::format_size(n, humansize::DECIMAL)
}

pub(super) fn fmt_time(t: i64) -> String {
    use chrono::{Local, TimeZone};
    match Local.timestamp_opt(t, 0) {
        chrono::LocalResult::Single(d) => d.format("%d/%m/%Y %H:%M").to_string(),
        _ => String::new(),
    }
}

/// "drwxr-xr-x"
pub(super) fn fmt_perms(p: u32, dir: bool) -> String {
    let mut s = String::from(if dir { "d" } else { "-" });
    for (shift, special, letter) in [(6, 0o4000, 's'), (3, 0o2000, 's'), (0, 0o1000, 't')] {
        let b = (p >> shift) & 7;
        s.push(if b & 4 != 0 { 'r' } else { '-' });
        s.push(if b & 2 != 0 { 'w' } else { '-' });
        s.push(match (b & 1 != 0, p & special != 0) {
            (true, false) => 'x',
            (false, false) => '-',
            (true, true) => letter,
            (false, true) => letter.to_ascii_uppercase(),
        });
    }
    s
}

/// Only shown together with hidden files.
pub(super) fn hidden_name(name: &str) -> bool {
    name.starts_with('.') || crate::files::is_temp_name(name)
}

pub(super) fn ext(name: &str) -> String {
    name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default()
}

pub(super) fn kind_of(name: &str) -> String {
    let e = ext(name);
    if e.is_empty() { "Document".into() } else { format!("{} file", e.to_uppercase()) }
}

/// Natural sort: "file2" before "file10", case-insensitive.
pub(super) fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return std::cmp::Ordering::Equal,
            (None, _) => return std::cmp::Ordering::Less,
            (_, None) => return std::cmp::Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                    na.push(c);
                    ai.next();
                }
                let mut nb = String::new();
                while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                    nb.push(c);
                    bi.next();
                }
                let o = na.trim_start_matches('0').len().cmp(&nb.trim_start_matches('0').len()).then(na.trim_start_matches('0').cmp(nb.trim_start_matches('0')));
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            (Some(x), Some(y)) => {
                let o = x.to_lowercase().cmp(y.to_lowercase());
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_of_a_mac() {
        let k = ["Ctrl+N", "Ctrl+Shift+N", "Alt+Down", "Ctrl+Up", "Alt+Enter", "Alt+Left", "Del", "F2", "Ctrl+H", "Ctrl+,"].map(mac_keys);
        assert_eq!(k, ["⌘N", "⇧⌘N", "⌥↓", "⌘↑", "⌘I", "⌘[", "⌘⌫", "F2", "⇧⌘.", "⌘,"]);
    }
}
