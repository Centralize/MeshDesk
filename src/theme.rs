//! Colours, fonts and small drawing helpers.

use eframe::egui::{
    self, text::LayoutJob, text::TextWrapping, Align2, Color32, CornerRadius, FontId, Margin, Pos2, Rect,
    Response, RichText, Sense, Stroke, TextFormat, Ui, Vec2,
};

pub const BG: Color32 = Color32::from_rgb(14, 17, 23);
pub const PANEL: Color32 = Color32::from_rgb(20, 24, 32);
pub const CARD: Color32 = Color32::from_rgb(27, 32, 42);
pub const CARD2: Color32 = Color32::from_rgb(35, 41, 54);
pub const BORDER: Color32 = Color32::from_rgb(44, 51, 65);
pub const TEXT: Color32 = Color32::from_rgb(226, 231, 238);
pub const WEAK: Color32 = Color32::from_rgb(134, 144, 162);
pub const ACCENT: Color32 = Color32::from_rgb(46, 196, 152);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(22, 88, 72);
pub const OWN_BUBBLE: Color32 = Color32::from_rgb(24, 84, 70);
pub const OTHER_BUBBLE: Color32 = Color32::from_rgb(36, 42, 55);
pub const WARN: Color32 = Color32::from_rgb(240, 172, 64);
pub const BAD: Color32 = Color32::from_rgb(232, 90, 90);
pub const BLUE: Color32 = Color32::from_rgb(84, 156, 255);

const PALETTE: [Color32; 8] = [
    Color32::from_rgb(232, 116, 80),
    Color32::from_rgb(86, 156, 240),
    Color32::from_rgb(160, 110, 230),
    Color32::from_rgb(46, 176, 140),
    Color32::from_rgb(222, 170, 60),
    Color32::from_rgb(220, 96, 150),
    Color32::from_rgb(70, 180, 200),
    Color32::from_rgb(130, 170, 80),
];

pub fn color_for(seed: &[u8]) -> Color32 {
    let mut h: u32 = 2166136261;
    for b in seed {
        h ^= *b as u32;
        h = h.wrapping_mul(16777619);
    }
    PALETTE[(h as usize) % PALETTE.len()]
}

pub fn initials(name: &str) -> String {
    let mut out = String::new();
    for w in name.split_whitespace().filter(|w| w.chars().next().is_some_and(|c| c.is_alphanumeric())) {
        if let Some(c) = w.chars().next() {
            out.extend(c.to_uppercase());
        }
        if out.chars().count() >= 2 {
            break;
        }
    }
    if out.is_empty() {
        out.push('?');
    }
    out
}

pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(egui::ThemePreference::Dark);
    ctx.all_styles_mut(|s| {
        use egui::{FontFamily, TextStyle};
        s.text_styles = [
            (TextStyle::Small, FontId::new(11.5, FontFamily::Proportional)),
            (TextStyle::Body, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Button, FontId::new(14.0, FontFamily::Proportional)),
            (TextStyle::Heading, FontId::new(20.0, FontFamily::Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, FontFamily::Monospace)),
        ]
        .into();
        s.spacing.item_spacing = Vec2::new(8.0, 6.0);
        s.spacing.button_padding = Vec2::new(12.0, 6.0);
        s.spacing.interact_size.y = 28.0;
        s.spacing.combo_width = 160.0;
        let v = &mut s.visuals;
        v.dark_mode = true;
        v.override_text_color = Some(TEXT);
        v.panel_fill = PANEL;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0_f32,BORDER);
        v.window_corner_radius = CornerRadius::same(12);
        v.extreme_bg_color = Color32::from_rgb(16, 19, 26);
        v.faint_bg_color = Color32::from_rgb(24, 29, 38);
        v.selection.bg_fill = ACCENT_DIM;
        v.selection.stroke = Stroke::new(1.0_f32,ACCENT);
        v.hyperlink_color = ACCENT;
        v.widgets.noninteractive.bg_fill = CARD;
        v.widgets.noninteractive.weak_bg_fill = CARD;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32,BORDER);
        v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32,TEXT);
        v.widgets.inactive.bg_fill = CARD2;
        v.widgets.inactive.weak_bg_fill = CARD2;
        v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32,BORDER);
        v.widgets.inactive.corner_radius = CornerRadius::same(7);
        v.widgets.hovered.bg_fill = Color32::from_rgb(44, 52, 68);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(44, 52, 68);
        v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32,Color32::from_rgb(70, 82, 104));
        v.widgets.hovered.corner_radius = CornerRadius::same(7);
        v.widgets.active.bg_fill = ACCENT_DIM;
        v.widgets.active.weak_bg_fill = ACCENT_DIM;
        v.widgets.active.corner_radius = CornerRadius::same(7);
        v.widgets.open.corner_radius = CornerRadius::same(7);
    });
}

pub fn card() -> egui::Frame {
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32,BORDER))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(16))
}

pub fn section_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(16.0).strong().color(TEXT));
    ui.add_space(4.0);
}

pub fn caps(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text.to_uppercase()).size(11.0).color(WEAK).strong());
}

pub fn accent_button(ui: &mut Ui, text: &str, enabled: bool) -> Response {
    let b = egui::Button::new(RichText::new(text).color(if enabled { Color32::from_rgb(8, 30, 24) } else { WEAK }).strong())
        .fill(if enabled { ACCENT } else { CARD2 })
        .corner_radius(CornerRadius::same(8))
        .min_size(Vec2::new(0.0, 32.0));
    ui.add_enabled(enabled, b)
}

pub fn plain_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(egui::Button::new(RichText::new(text)).corner_radius(CornerRadius::same(8)).min_size(Vec2::new(0.0, 30.0)))
}

pub fn danger_button(ui: &mut Ui, text: &str) -> Response {
    ui.add(
        egui::Button::new(RichText::new(text).color(BAD))
            .fill(Color32::from_rgb(52, 30, 34))
            .stroke(Stroke::new(1.0_f32,Color32::from_rgb(98, 46, 50)))
            .corner_radius(CornerRadius::same(8))
            .min_size(Vec2::new(0.0, 30.0)),
    )
}

pub fn paint_avatar(ui: &Ui, center: Pos2, radius: f32, label: &str, color: Color32) {
    let p = ui.painter();
    p.circle_filled(center, radius, color);
    p.text(center, Align2::CENTER_CENTER, label, FontId::proportional(radius * 0.85), Color32::WHITE);
}

pub fn avatar(ui: &mut Ui, size: f32, label: &str, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    paint_avatar(ui, rect.center(), size / 2.0, label, color);
    resp
}

/// Single-line text cut with an ellipsis to fit `max_width`.
pub fn paint_elided(ui: &Ui, pos: Pos2, text: &str, font: FontId, color: Color32, max_width: f32) -> Rect {
    let mut job = LayoutJob::single_section(text.replace('\n', " "), TextFormat { font_id: font, color, ..Default::default() });
    job.wrap = TextWrapping { max_width: max_width.max(10.0), max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    let galley = ui.painter().layout_job(job);
    let rect = Rect::from_min_size(pos, galley.size());
    ui.painter().galley(pos, galley, color);
    rect
}

pub fn pill(ui: &mut Ui, text: &str, fg: Color32, bg: Color32) -> Response {
    let galley = ui.painter().layout_no_wrap(text.to_string(), FontId::proportional(12.0), fg);
    let size = galley.size() + Vec2::new(18.0, 8.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(11), bg);
    ui.painter().galley(rect.min + Vec2::new(9.0, 4.0), galley, fg);
    resp
}

pub fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.5, color);
    ui.painter().circle_stroke(rect.center(), 6.5, Stroke::new(1.5_f32,color.gamma_multiply(0.35)));
}

pub fn kv(ui: &mut Ui, key: &str, value: impl Into<String>) {
    ui.horizontal(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(118.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(118.0);
            ui.label(RichText::new(key).color(WEAK));
        });
        ui.label(RichText::new(value.into()).color(TEXT));
    });
}

pub fn ago(ts: u32) -> String {
    if ts == 0 {
        return "never".into();
    }
    let now = crate::protocol::now_unix() as i64;
    let d = now - ts as i64;
    if d < 45 {
        "just now".into()
    } else if d < 3600 {
        format!("{} min ago", (d + 30) / 60)
    } else if d < 86400 {
        format!("{} h ago", d / 3600)
    } else {
        format!("{} d ago", d / 86400)
    }
}

/// "Last heard" in words; 0 means we don't know when.
pub fn heard_ago(ts: u32) -> String {
    if ts == 0 {
        "unknown".into()
    } else {
        ago(ts)
    }
}

/// Hover text for a "last heard" time; points out a node whose own clock is off.
pub fn heard_hint(own_clock: u32, heard: u32) -> String {
    let mut t = if heard == 0 {
        "Not heard while your radio was connected to this app, so the time isn't known yet.".to_string()
    } else {
        format!("Heard by your radio or this PC on {}.", local_time(heard, "%Y-%m-%d %H:%M"))
    };
    if crate::protocol::clock_looks_wrong(own_clock, heard, crate::protocol::now_unix()) {
        t.push_str(&format!(
            "\nThis node's own clock looks wrong: its adverts say {}. That clock is set on the node itself, so it isn't used here.",
            local_time(own_clock, "%Y-%m-%d")
        ));
    }
    t
}

pub fn local_time(ts: u32, fmt: &str) -> String {
    chrono::DateTime::from_timestamp(ts as i64, 0)
        .map(|d| d.with_timezone(&chrono::Local).format(fmt).to_string())
        .unwrap_or_default()
}

pub fn day_label(ts: u32) -> String {
    let Some(d) = chrono::DateTime::from_timestamp(ts as i64, 0) else { return String::new() };
    let d = d.with_timezone(&chrono::Local).date_naive();
    let today = chrono::Local::now().date_naive();
    if d == today {
        "Today".into()
    } else if Some(d) == today.pred_opt() {
        "Yesterday".into()
    } else {
        d.format("%a %d %b %Y").to_string()
    }
}

/// A 64x64 window icon: a radio-wave mark on a teal disc.
pub fn icon() -> egui::IconData {
    let n = 64usize;
    let mut rgba = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let dx = x as f32 - 31.5;
            let dy = y as f32 - 31.5;
            let r = (dx * dx + dy * dy).sqrt();
            let i = (y * n + x) * 4;
            if r < 31.0 {
                let ring = (r > 20.0 && r < 24.0) || (r > 11.0 && r < 15.0) || r < 5.5;
                let (cr, cg, cb) = if ring { (240, 255, 250) } else { (34, 170, 132) };
                rgba[i..i + 4].copy_from_slice(&[cr, cg, cb, 255]);
            }
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}
