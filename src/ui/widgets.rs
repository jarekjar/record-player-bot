//! Controls and drawing helpers shared by every part of the window.

use super::theme::{Theme, fade, font};
use egui::epaint::{Mesh, PathShape, RectShape, Shadow, TextShape};
use egui::text::{LayoutJob, TextFormat, TextWrapping};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Galley, Id, Key, Painter, Pos2, Rect, Response, Role, Sense, Shape,
    Stroke, StrokeKind, TextureId, Ui, Vec2, WidgetInfo, pos2, vec2,
};
use std::f32::consts::{PI, TAU};
use std::sync::Arc;

pub use super::theme::Weight;
pub use Weight::{Bold, Display, Medium, Regular};

pub const ALL: Rect = Rect { min: Pos2::ZERO, max: pos2(1.0, 1.0) };

// Text

pub fn layout(p: &Painter, text: &str, size: f32, weight: Weight, color: Color32) -> Arc<Galley> {
    p.layout_no_wrap(text.to_owned(), font(size, weight), color)
}

/// Text on as many lines as it needs, or as many as `rows` allows, ending in "…" if cut.
pub fn paragraph(
    p: &Painter, text: &str, size: f32, weight: Weight, color: Color32, width: f32, line: f32, rows: usize,
) -> Arc<Galley> {
    let format = TextFormat { line_height: Some(size * line), ..TextFormat::simple(font(size, weight), color) };
    let mut job = LayoutJob::single_section(text.to_owned(), format);
    job.wrap = TextWrapping { max_width: width, max_rows: rows, break_anywhere: rows == 1, ..Default::default() };
    p.layout_job(job)
}

/// Draws one line of text and says where it went.
pub fn text(p: &Painter, at: Pos2, align: Align2, text: &str, size: f32, weight: Weight, color: Color32) -> Rect {
    p.text(at, align, text, font(size, weight), color)
}

/// One line of text, cut to a width, from its left edge and middle.
pub fn line(p: &Painter, at: Pos2, words: &str, size: f32, weight: Weight, color: Color32, width: f32) {
    let g = paragraph(p, words, size, weight, color, width, 1.2, 1);
    p.galley(pos2(at.x, at.y - g.size().y / 2.0), g, color);
}

pub fn tilted_text(p: &Painter, at: Pos2, words: &str, size: f32, angle: f32, color: Color32) {
    let g = layout(p, words, size, Bold, color);
    let at = at - g.size() / 2.0;
    p.add(TextShape::new(at, g, color).with_angle_and_anchor(angle, Align2::CENTER_CENTER));
}

pub fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as u64;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") }
}

// Shapes

/// Fills a rectangle with any mix of colours, given as a function of the position in it from 0 to 1.
pub fn gradient(p: &Painter, r: Rect, nx: u32, ny: u32, color: impl Fn(f32, f32) -> Color32) {
    let mut mesh = Mesh::default();
    for y in 0..=ny {
        for x in 0..=nx {
            let (u, v) = (x as f32 / nx as f32, y as f32 / ny as f32);
            mesh.colored_vertex(pos2(r.left() + r.width() * u, r.top() + r.height() * v), color(u, v));
            if x < nx && y < ny {
                let i = y * (nx + 1) + x;
                mesh.add_triangle(i, i + 1, i + nx + 1);
                mesh.add_triangle(i + 1, i + nx + 2, i + nx + 1);
            }
        }
    }
    p.add(Shape::mesh(mesh));
}

/// The part of a picture that fills a shape without stretching it.
pub fn cover_uv(size: Vec2, shape: Vec2) -> Rect {
    let (a, b) = (size.x / size.y.max(1.0), shape.x / shape.y.max(1.0));
    let part = if a > b { vec2(b / a, 1.0) } else { vec2(1.0, a / b) };
    Rect::from_center_size(pos2(0.5, 0.5), part)
}

pub fn picture(p: &Painter, r: Rect, radius: f32, texture: TextureId, uv: Rect) {
    p.add(RectShape::filled(r, CornerRadius::same(radius.min(255.0) as u8), Color32::WHITE).with_texture(texture, uv));
}

pub fn shadow(p: &Painter, r: Rect, radius: f32, offset: [i8; 2], blur: u8, alpha: u8) {
    let shadow = Shadow { offset, blur, spread: 0, color: Color32::from_black_alpha(alpha) };
    p.add(shadow.as_shape(r, CornerRadius::same(radius.min(255.0) as u8)));
}

pub fn on_circle(center: Pos2, radius: f32, angle: f32) -> Pos2 {
    center + radius * vec2(angle.sin(), -angle.cos())
}

pub fn arc(center: Pos2, radius: f32, from: f32, to: f32) -> Vec<Pos2> {
    let steps = ((to - from).abs() * radius.max(8.0) / 3.0).ceil().max(6.0) as usize;
    (0..=steps).map(|i| on_circle(center, radius, from + (to - from) * i as f32 / steps as f32)).collect()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Icon {
    Search,
    Back,
    Forward,
    Play,
    Refresh,
    Sliders,
    Headphones,
    Camera,
    Plus,
    Trash,
    Close,
    Down,
}

pub fn icon(p: &Painter, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let k = size / 24.0;
    let at = |x: f32, y: f32| center + vec2(x - 12.0, y - 12.0) * k;
    let stroke = Stroke::new(1.8 * k, color);
    let open = |points: &[(f32, f32)]| {
        p.add(Shape::line(points.iter().map(|(x, y)| at(*x, *y)).collect(), stroke));
    };
    let shut = |points: &[(f32, f32)]| {
        p.add(PathShape::closed_line(points.iter().map(|(x, y)| at(*x, *y)).collect(), stroke));
    };
    match icon {
        Icon::Search => {
            p.circle_stroke(at(11.0, 11.0), 6.5 * k, stroke);
            open(&[(16.0, 16.0), (20.5, 20.5)]);
        }
        Icon::Back => open(&[(15.0, 5.0), (8.0, 12.0), (15.0, 19.0)]),
        Icon::Forward => open(&[(9.0, 5.0), (16.0, 12.0), (9.0, 19.0)]),
        Icon::Down => open(&[(7.0, 9.5), (12.0, 14.5), (17.0, 9.5)]),
        Icon::Play => {
            let points = vec![at(8.0, 5.5), at(18.5, 12.0), at(8.0, 18.5)];
            p.add(Shape::convex_polygon(points, color, Stroke::NONE));
        }
        Icon::Refresh => {
            p.add(Shape::line(arc(at(12.0, 12.0), 7.5 * k, PI / 2.0, PI * 2.0 + 0.78), stroke));
            open(&[(19.5, 3.5), (19.5, 7.5), (15.5, 7.5)]);
        }
        Icon::Sliders => {
            for (x0, x1, y) in [(4.0, 13.0, 7.0), (17.0, 20.0, 7.0), (4.0, 7.0, 17.0), (11.0, 20.0, 17.0)] {
                open(&[(x0, y), (x1, y)]);
            }
            open(&[(15.0, 4.5), (15.0, 9.5)]);
            open(&[(9.0, 14.5), (9.0, 19.5)]);
        }
        Icon::Headphones => {
            let mut band = vec![at(4.0, 17.0)];
            band.extend(arc(at(12.0, 13.0), 8.0 * k, -PI / 2.0, PI / 2.0));
            band.push(at(20.0, 17.0));
            p.add(Shape::line(band, stroke));
            shut(&[(4.0, 15.0), (7.0, 15.0), (7.0, 20.0), (4.0, 20.0)]);
            shut(&[(20.0, 15.0), (17.0, 15.0), (17.0, 20.0), (20.0, 20.0)]);
        }
        Icon::Camera => {
            shut(&[(4.0, 7.0), (14.5, 7.0), (14.5, 17.0), (4.0, 17.0)]);
            open(&[(14.5, 11.0), (20.0, 8.0), (20.0, 16.0), (14.5, 13.0)]);
        }
        Icon::Plus => {
            open(&[(12.0, 5.0), (12.0, 19.0)]);
            open(&[(5.0, 12.0), (19.0, 12.0)]);
        }
        Icon::Trash => {
            open(&[(5.0, 7.0), (19.0, 7.0)]);
            open(&[(10.0, 7.0), (10.0, 4.5), (14.0, 4.5), (14.0, 7.0)]);
            open(&[(7.0, 7.0), (7.8, 19.5), (16.2, 19.5), (17.0, 7.0)]);
            open(&[(10.5, 11.0), (10.5, 16.0)]);
            open(&[(13.5, 11.0), (13.5, 16.0)]);
        }
        Icon::Close => {
            open(&[(6.0, 6.0), (18.0, 18.0)]);
            open(&[(18.0, 6.0), (6.0, 18.0)]);
        }
    }
}

// Controls

/// Marks what the keyboard is on.
pub fn focus_ring(ui: &Ui, r: &Response, radius: f32, theme: &Theme) {
    if r.has_focus() && ui.input(|i| i.pointer.latest_pos().is_none_or(|p| !r.rect.contains(p))) {
        let radius = CornerRadius::same((radius + 2.0) as u8);
        ui.painter().rect_stroke(r.rect.expand(2.0), radius, Stroke::new(2.0, theme.accent), StrokeKind::Middle);
    }
}

pub fn press(ui: &Ui, rect: Rect, id: Id, label: &str, enabled: bool) -> Response {
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let r = ui.interact(rect, id, sense);
    r.widget_info(|| WidgetInfo::labeled(Role::Button, enabled, label));
    if enabled { r.on_hover_cursor(CursorIcon::PointingHand) } else { r }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Look {
    Primary,
    Stop,
    Quiet,
    /// Quiet, for tight places.
    Small,
}

pub struct Button<'a> {
    pub label: &'a str,
    pub look: Look,
    pub enabled: bool,
    pub icon: Option<Icon>,
}

impl<'a> Button<'a> {
    pub fn new(label: &'a str, look: Look) -> Self {
        Self { label, look, enabled: true, icon: None }
    }

    pub fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    pub fn icon(self, icon: Icon) -> Self {
        Self { icon: Some(icon), ..self }
    }

    fn font(&self) -> (f32, Weight, f32, f32) {
        match self.look {
            Look::Primary | Look::Stop => (14.0, Bold, 18.0, 36.0),
            Look::Quiet => (14.0, Medium, 14.0, 36.0),
            Look::Small => (13.0, Medium, 12.0, 30.0),
        }
    }

    pub fn size(&self, ui: &Ui) -> Vec2 {
        let (size, weight, pad, height) = self.font();
        let words = layout(ui.painter(), self.label, size, weight, Color32::WHITE).size().x;
        vec2(words + pad * 2.0 + if self.icon.is_some() { 20.0 } else { 0.0 }, height)
    }

    /// Draws the button from its top left corner.
    pub fn show(self, ui: &Ui, theme: &Theme, id: Id, at: Pos2) -> Response {
        let rect = Rect::from_min_size(at, self.size(ui));
        self.show_in(ui, theme, id, rect)
    }

    pub fn show_in(self, ui: &Ui, theme: &Theme, id: Id, rect: Rect) -> Response {
        let (size, weight, pad, _) = self.font();
        let r = press(ui, rect, id, self.label, self.enabled);
        let hot = r.hovered() && self.enabled;
        let lit = |c: Color32| if hot { c.lerp_to_gamma(Color32::WHITE, 0.14) } else { c };
        let (fill, ink) = match self.look {
            Look::Primary => (lit(theme.accent), theme.on_accent),
            Look::Stop => (lit(theme.red), Color32::WHITE),
            _ => (theme.raised, if hot { theme.text } else { theme.soft }),
        };
        let dim = if self.enabled { 1.0 } else { 0.45 };
        let (fill, ink) = (fade(fill, dim), fade(ink, dim));
        let p = ui.painter();
        p.rect_filled(rect, rect.height() / 2.0, fill);
        let mut x = rect.left() + pad;
        if let Some(i) = self.icon {
            icon(p, i, pos2(x + 6.0, rect.center().y), 14.0, ink);
            x += 20.0;
        }
        line(p, pos2(x, rect.center().y), self.label, size, weight, ink, rect.right() - pad + 1.0 - x);
        focus_ring(ui, &r, rect.height() / 2.0, theme);
        r
    }
}

pub fn icon_button(ui: &Ui, theme: &Theme, id: Id, center: Pos2, i: Icon, size: f32, label: &str, on: bool) -> Response {
    let rect = Rect::from_center_size(center, Vec2::splat(28.0));
    let r = press(ui, rect, id, label, on);
    if r.hovered() && on {
        ui.painter().circle_filled(center, 14.0, theme.raised);
    }
    let ink = if r.hovered() { theme.text } else { theme.soft };
    icon(ui.painter(), i, center, size, fade(ink, if on { 1.0 } else { 0.45 }));
    focus_ring(ui, &r, 14.0, theme);
    r.on_hover_text(label)
}

pub fn toggle_width(ui: &Ui, label: &str) -> f32 {
    38.0 + layout(ui.painter(), label, 14.0, Regular, Color32::WHITE).size().x
}

/// A switch with its label, from its left edge and middle. The click asks for the opposite of `on`.
pub fn toggle(ui: &Ui, theme: &Theme, id: Id, at: Pos2, label: &str, on: bool) -> Response {
    let rect = Rect::from_min_size(pos2(at.x, at.y - 10.0), vec2(toggle_width(ui, label), 20.0));
    let r = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    r.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, label));
    let t = ui.ctx().animate_bool_with_time(id, on, 0.15);
    let p = ui.painter();
    let track = Rect::from_min_size(pos2(at.x, at.y - 9.0), vec2(30.0, 18.0));
    p.rect_filled(track, 9.0, theme.line.lerp_to_gamma(theme.accent, t));
    let knob = theme.soft.lerp_to_gamma(theme.on_accent, t);
    p.circle_filled(pos2(track.left() + 9.0 + 12.0 * t, at.y), 6.0, knob);
    let ink = if on { theme.text } else { theme.soft };
    text(p, pos2(at.x + 38.0, at.y), Align2::LEFT_CENTER, label, 14.0, Regular, ink);
    focus_ring(ui, &r, 8.0, theme);
    r
}

/// A drop-down list. Returns the option that was picked.
pub fn select(
    ui: &Ui, theme: &Theme, id: Id, rect: Rect, label: &str, shown: &str, options: &[String],
) -> Option<usize> {
    let r = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
    r.widget_info(|| WidgetInfo::labeled(Role::ComboBox, true, format!("{label}: {shown}")));
    let p = ui.painter();
    p.rect_filled(rect, 8.0, theme.raised);
    if r.hovered() {
        p.rect_stroke(rect, 8.0, Stroke::new(1.0, theme.line), StrokeKind::Inside);
    }
    line(p, pos2(rect.left() + 12.0, rect.center().y), shown, 14.0, Regular, theme.text, rect.width() - 40.0);
    icon(p, Icon::Down, pos2(rect.right() - 14.0, rect.center().y), 16.0, theme.text);
    focus_ring(ui, &r, 8.0, theme);

    let mut picked = None;
    let menu = egui::Popup::menu(&r).width(rect.width().max(160.0)).gap(4.0);
    menu.show(|ui| {
        egui::ScrollArea::vertical().max_height(340.0).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, option) in options.iter().enumerate() {
                let width = ui.available_width();
                let (rect, item) = ui.allocate_exact_size(vec2(width, 30.0), Sense::click());
                item.widget_info(|| WidgetInfo::selected(Role::Button, true, option == shown, option));
                if item.hovered() || item.has_focus() {
                    ui.painter().rect_filled(rect, 6.0, theme.raised);
                }
                let ink = if option == shown { theme.accent } else { theme.text };
                line(ui.painter(), pos2(rect.left() + 10.0, rect.center().y), option, 14.0, Regular, ink, width - 20.0);
                if item.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                    picked = Some(i);
                    ui.close();
                }
            }
        });
    });
    if !egui::Popup::is_any_open(ui.ctx()) {
        r.on_hover_text(label);
    }
    picked
}

/// Which way the wheel turned over a control: up is 1, down is -1.
pub fn wheel(ui: &Ui, r: &Response) -> f64 {
    if !r.hovered() {
        return 0.0;
    }
    ui.input(|i| {
        i.events
            .iter()
            .map(|e| match e {
                egui::Event::MouseWheel { delta, .. } if delta.y != 0.0 => f64::from(delta.y.signum()),
                _ => 0.0,
            })
            .sum()
    })
}

/// How far the arrow keys ask to move the focused control: single steps and pages.
pub fn arrows(ui: &Ui, r: &Response, page: f64) -> f64 {
    if !r.has_focus() {
        return 0.0;
    }
    let keep = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
    ui.memory_mut(|m| m.set_focus_lock_filter(r.id, keep));
    ui.input(|i| {
        let count = |k| i.num_presses(k) as f64;
        count(Key::ArrowUp) + count(Key::ArrowRight) - count(Key::ArrowDown) - count(Key::ArrowLeft)
            + page * (count(Key::PageUp) - count(Key::PageDown))
    })
}

pub struct Knob<'a> {
    pub label: &'a str,
    pub value: f64,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub reset: f64,
    pub shown: String,
}

impl Knob<'_> {
    /// Draws the knob with its value and label, centred on `x`. Returns a new value if it was turned.
    pub fn show(self, ui: &Ui, theme: &Theme, id: Id, x: f32, top: f32) -> Option<f64> {
        let center = pos2(x, top + 44.0);
        let r = ui.interact(Rect::from_center_size(center, Vec2::splat(88.0)), id, Sense::click_and_drag());
        r.widget_info(|| WidgetInfo::slider(true, self.value, self.label));
        let r = r.on_hover_and_drag_cursor(CursorIcon::ResizeVertical);
        let mut value = self.value;
        if r.drag_started() || (r.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed())) {
            ui.data_mut(|d| d.insert_temp(id, value));
        }
        if r.dragged()
            && let Some(up) = r.total_drag_delta().map(|d| -f64::from(d.y))
        {
            let from = ui.data(|d| d.get_temp(id)).unwrap_or(value);
            value = from + up / 180.0 * (self.max - self.min);
        }
        value += (wheel(ui, &r) * 2.0 + arrows(ui, &r, 5.0)) * self.step;
        if r.double_clicked() {
            value = self.reset;
        }
        value = ((value.clamp(self.min, self.max) / self.step).round() * self.step * 1e4).round() / 1e4;

        let t = ((self.value - self.min) / (self.max - self.min)) as f32;
        let turn = |t: f32| (-135.0 + 270.0 * t).to_radians();
        let p = ui.painter();
        for i in 0..11 {
            let at = i as f32 / 10.0;
            let ink = if at <= t + 0.001 { theme.accent } else { theme.line };
            let points = [41.4, 36.1].map(|r| on_circle(center, r, turn(at)));
            p.line_segment(points, Stroke::new(2.2, ink));
        }
        cap(p, center);
        let points = [27.3, 16.7].map(|r| on_circle(center, r, turn(t)));
        let ink = Color32::from_rgb(0x10, 0x11, 0x14);
        p.line_segment(points, Stroke::new(4.0, ink));
        for at in points {
            p.circle_filled(at, 2.0, ink);
        }
        text(p, pos2(x, top + 96.0), Align2::CENTER_CENTER, &self.shown, 14.0, Bold, theme.text);
        text(p, pos2(x, top + 115.0), Align2::CENTER_CENTER, self.label, 12.0, Regular, theme.soft);
        if r.has_focus() {
            p.circle_stroke(center, 45.0, Stroke::new(2.0, theme.accent));
        }
        (value != self.value).then_some(value)
    }
}

/// Turned aluminium: the shine stays put while the pointer goes round.
fn cap(p: &Painter, center: Pos2) {
    const SHINE: [(f32, u32); 8] = [
        (0.0, 0x5c6067), (0.09, 0xc9ccd1), (0.20, 0x6b6f76), (0.38, 0x3d4046), (0.52, 0xa4a8ae), (0.66, 0x5b5f66),
        (0.82, 0x34373c), (1.0, 0x5c6067),
    ];
    const R: f32 = 31.0;
    shadow(p, Rect::from_center_size(center, Vec2::splat(R * 2.0)), R, [0, 9], 16, 200);
    p.circle_filled(center, R + 4.0, Color32::from_rgb(0x2e, 0x2f, 0x32));
    p.circle_filled(center, R + 3.0, Color32::from_rgb(0x17, 0x18, 0x1b));
    let shine = |t: f32| {
        let i = SHINE.iter().rposition(|(at, _)| *at <= t).unwrap_or(0).min(SHINE.len() - 2);
        let [(a, from), (b, to)] = [SHINE[i], SHINE[i + 1]];
        let rgb = |c: u32| Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
        rgb(from).lerp_to_gamma(rgb(to), (t - a) / (b - a))
    };
    let mut mesh = Mesh::default();
    for i in 0..=96u32 {
        let t = i as f32 / 96.0;
        let angle = t * TAU + 20f32.to_radians();
        mesh.colored_vertex(on_circle(center, 0.5, angle), shine(t));
        mesh.colored_vertex(on_circle(center, R, angle), shine(t));
        if i < 96 {
            mesh.add_triangle(i * 2, i * 2 + 1, i * 2 + 3);
            mesh.add_triangle(i * 2, i * 2 + 3, i * 2 + 2);
        }
    }
    p.add(Shape::mesh(mesh));
    p.circle_stroke(center, R, Stroke::new(1.5, Color32::from_rgb(0x4a, 0x4d, 0x53))); // hides the jagged edge
    for i in 0..9 {
        p.circle_stroke(center, 3.0 + i as f32 * 3.0, Stroke::new(0.6, Color32::from_white_alpha(9)));
    }
    p.circle_stroke(center, R * 0.87, Stroke::new(1.0, Color32::from_black_alpha(100)));
    p.circle_stroke(center, R * 0.92, Stroke::new(0.8, Color32::from_white_alpha(50)));
}

/// A box to type in, with a magnifying glass.
pub fn search_box(ui: &mut Ui, theme: &Theme, id: Id, rect: Rect, words: &mut String, hint: &str) -> Response {
    let p = ui.painter();
    p.rect_filled(rect, rect.height() / 2.0, theme.raised);
    icon(p, Icon::Search, pos2(rect.left() + 23.0, rect.center().y), 18.0, theme.soft);
    let inner = Rect::from_min_max(pos2(rect.left() + 44.0, rect.top()), pos2(rect.right() - 14.0, rect.bottom()));
    let r = text_box(ui, theme, id, inner, words, hint, 15.0, false);
    if r.has_focus() {
        let stroke = Stroke::new(2.0, theme.accent);
        ui.painter().rect_stroke(rect, rect.height() / 2.0, stroke, StrokeKind::Middle);
    }
    r
}

/// Just the words and the cursor; the caller draws the box.
pub fn text_box(
    ui: &mut Ui, theme: &Theme, id: Id, rect: Rect, words: &mut String, hint: &str, size: f32, secret: bool,
) -> Response {
    let hint = egui::RichText::new(hint).color(theme.soft).font(font(size, Regular));
    let edit = egui::TextEdit::singleline(words)
        .id(id)
        .hint_text(hint)
        .password(secret)
        .font(font(size, Regular))
        .text_color(theme.text)
        .frame(egui::Frame::NONE)
        .margin(egui::Margin::ZERO)
        .align(Align2::LEFT_CENTER)
        .desired_width(rect.width())
        .min_size(rect.size());
    ui.put(rect, edit)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Event, PointerButton, RawInput};

    #[test]
    fn a_menu_over_a_draggable_view_opens_and_picks() {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let theme = Theme::new(Default::default());
        let area = Rect::from_min_size(Pos2::ZERO, vec2(600.0, 600.0));
        let menu = Rect::from_min_size(pos2(20.0, 16.0), vec2(150.0, 34.0));
        let options = ["One", "Two", "Three"].map(String::from);
        let (mut shown, mut time) = (0, 0.0);
        let mut frame = |events: Vec<Event>| {
            time += 0.05;
            let input = RawInput { screen_rect: Some(area), time: Some(time), events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                ui.interact(area, Id::unique("view"), Sense::click_and_drag());
                let picked = select(ui, &theme, Id::unique("menu"), menu, "Menu", &options[shown], &options);
                shown = picked.unwrap_or(shown);
            });
            out.textures_delta.clear();
            shown
        };
        let click = |pos, pressed| {
            let button = PointerButton::Primary;
            vec![Event::PointerButton { pos, button, pressed, modifiers: Default::default() }]
        };
        for (y, want) in [(105.0, 1), (137.0, 2), (73.0, 0), (105.0, 1)] {
            for pos in [menu.center(), pos2(60.0, y)] {
                frame(vec![Event::PointerMoved(pos)]);
                frame(vec![]);
                frame(click(pos, true));
                frame(click(pos, false));
                for _ in 0..4 {
                    frame(vec![]);
                }
            }
            assert_eq!(frame(vec![]), want);
        }
    }
}
