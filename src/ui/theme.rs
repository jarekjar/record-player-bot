//! Colours that follow the record cover, and the fonts.

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId};
use image::{RgbaImage, imageops};
use std::sync::Arc;

/// The hue of a cover in degrees, and how colourful it is from 0 to 1.
#[derive(Clone, Copy, PartialEq)]
pub struct Tint {
    pub hue: f32,
    pub chroma: f32,
}

impl Default for Tint {
    fn default() -> Self {
        Self { hue: 235.0, chroma: 1.0 }
    }
}

impl Tint {
    /// The main colour of a cover. Black-and-white covers give a neutral theme.
    pub fn of(cover: &RgbaImage) -> Self {
        const SIDE: u32 = 40;
        let small = imageops::thumbnail(cover, SIDE, SIDE);
        let mut bins = [[0f32; 3]; 24];
        let mut total = 0.0;
        for p in small.pixels() {
            let rgb = egui::Rgba::from(Color32::from_rgb(p.0[0], p.0[1], p.0[2]));
            let (r, g, b) = (rgb.r(), rgb.g(), rgb.b());
            let l = (0.4122 * r + 0.5363 * g + 0.0515 * b).cbrt();
            let m = (0.2119 * r + 0.6807 * g + 0.1074 * b).cbrt();
            let s = (0.0883 * r + 0.2817 * g + 0.63 * b).cbrt();
            let (a, b) = (1.978 * l - 2.4286 * m + 0.4506 * s, 0.0259 * l + 0.7828 * m - 0.8087 * s);
            let chroma = a.hypot(b);
            total += chroma;
            let bin = &mut bins[(b.atan2(a).to_degrees().rem_euclid(360.0) / 15.0) as usize % 24];
            *bin = [bin[0] + chroma, bin[1] + a, bin[2] + b];
        }
        let top = bins.into_iter().max_by(|a, b| a[0].total_cmp(&b[0])).unwrap_or_default();
        let hue = top[2].atan2(top[1]).to_degrees().rem_euclid(360.0);
        Self { hue, chroma: (total / (SIDE * SIDE) as f32 / 0.04).min(1.0) }
    }

    /// Fades towards another tint. Returns whether it's still on its way.
    pub fn follow(&mut self, want: Tint, dt: f32) -> bool {
        let k = 1.0 - (-dt / 0.35).exp();
        self.hue += (want.hue - self.hue) * k;
        self.chroma += (want.chroma - self.chroma) * k;
        let close = (want.hue - self.hue).abs() < 0.3 && (want.chroma - self.chroma).abs() < 0.004;
        if close {
            *self = want;
        }
        !close
    }
}

/// A colour as CSS oklch() would give it.
pub fn oklch(l: f32, c: f32, hue: f32) -> Color32 {
    let (sin, cos) = hue.to_radians().sin_cos();
    let (a, b) = (c * cos, c * sin);
    let x = (l + 0.3963 * a + 0.2158 * b).powi(3);
    let y = (l - 0.1056 * a - 0.0639 * b).powi(3);
    let z = (l - 0.0895 * a - 1.2915 * b).powi(3);
    let rgb = [
        4.0767 * x - 3.3077 * y + 0.231 * z,
        -1.2684 * x + 2.6098 * y - 0.3413 * z,
        -0.0042 * x - 0.7034 * y + 1.7076 * z,
    ];
    let [r, g, b] = rgb.map(|v| v.clamp(0.0, 1.0));
    egui::Rgba::from_rgb(r, g, b).into()
}

#[derive(Clone, Copy)]
pub struct Theme {
    pub bg: Color32,
    pub glow: Color32,
    pub deck: Color32,
    pub deck_top: Color32,
    pub raised: Color32,
    pub line: Color32,
    pub text: Color32,
    pub soft: Color32,
    pub accent: Color32,
    pub on_accent: Color32,
    pub spectrum: Color32,
    pub red: Color32,
    pub amber: Color32,
    pub green: Color32,
    pub problem: Color32,
    pub bad: Color32,
}

impl Theme {
    pub fn new(t: Tint) -> Self {
        let c = |l, c: f32| oklch(l, c * t.chroma, t.hue);
        Self {
            bg: c(0.165, 0.022),
            glow: c(0.3, 0.07),
            deck: c(0.13, 0.014),
            deck_top: c(0.2, 0.018),
            raised: c(0.235, 0.022),
            line: c(0.31, 0.02),
            text: c(0.96, 0.008),
            soft: c(0.76, 0.02),
            accent: c(0.82, 0.12),
            on_accent: c(0.18, 0.04),
            spectrum: c(0.62, 0.1),
            red: oklch(0.67, 0.2, 25.0),
            amber: oklch(0.83, 0.16, 80.0),
            green: oklch(0.78, 0.17, 150.0),
            problem: oklch(0.8, 0.12, 45.0),
            bad: oklch(0.36, 0.1, 25.0),
        }
    }

    /// Puts the colours into egui's own widgets: scroll bars, text boxes, menus.
    pub fn apply(&self, ctx: &egui::Context) {
        ctx.all_styles_mut(|style| {
            let v = &mut style.visuals;
            v.override_text_color = None;
            v.panel_fill = self.bg;
            v.window_fill = self.bg;
            v.window_stroke = egui::Stroke::new(1.0, self.line);
            v.window_corner_radius = 12.into();
            v.menu_corner_radius = 10.into();
            v.extreme_bg_color = self.deck;
            v.selection.bg_fill = self.accent.gamma_multiply(0.45);
            v.selection.stroke = egui::Stroke::new(1.0, self.text);
            v.text_cursor.stroke = egui::Stroke::new(1.5, self.accent);
            v.weak_text_color = Some(self.soft);
            for (w, fill) in [
                (&mut v.widgets.noninteractive, self.bg),
                (&mut v.widgets.inactive, self.line),
                (&mut v.widgets.hovered, self.line.lerp_to_gamma(self.soft, 0.3)),
                (&mut v.widgets.active, self.soft),
                (&mut v.widgets.open, self.line),
            ] {
                w.bg_fill = fill;
                w.weak_bg_fill = fill;
                w.bg_stroke = egui::Stroke::NONE;
                w.fg_stroke = egui::Stroke::new(1.0, self.text);
            }
        });
    }
}

/// Mixes a little of a colour into a transparent one.
pub fn fade(color: Color32, alpha: f32) -> Color32 {
    color.gamma_multiply(alpha.clamp(0.0, 1.0))
}

#[derive(Clone, Copy, PartialEq)]
pub enum Weight {
    Regular,
    Medium,
    Bold,
    /// Wide and heavy, for titles.
    Display,
}

pub fn font(size: f32, weight: Weight) -> FontId {
    let family = match weight {
        Weight::Regular => return FontId::proportional(size),
        Weight::Medium => "medium",
        Weight::Bold => "bold",
        Weight::Display => "display",
    };
    FontId::new(size, FontFamily::Name(family.into()))
}

pub const LABEL_FONT: &[u8] = include_bytes!("../../assets/fonts/Archivo-Bold.ttf");

/// Archivo, by Omnibus-Type. Windows' own fonts fill in for scripts it doesn't have.
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    let mut add = |name: &str, family: FontFamily, bytes: &'static [u8]| {
        fonts.font_data.insert(name.into(), Arc::new(FontData::from_static(bytes)));
        fonts.families.entry(family).or_default().insert(0, name.into());
    };
    let regular = include_bytes!("../../assets/fonts/Archivo-Regular.ttf");
    add("regular", FontFamily::Proportional, regular);
    add("mono", FontFamily::Monospace, regular);
    add("medium", FontFamily::Name("medium".into()), include_bytes!("../../assets/fonts/Archivo-Medium.ttf"));
    add("bold", FontFamily::Name("bold".into()), LABEL_FONT);
    add("display", FontFamily::Name("display".into()), include_bytes!("../../assets/fonts/Archivo-Display.ttf"));
    ctx.set_fonts(fonts);
    ctx.all_styles_mut(|style| {
        for (kind, id) in &mut style.text_styles {
            *id = FontId::proportional(if *kind == egui::TextStyle::Small { 12.0 } else { 14.0 });
        }
        style.interaction.selectable_labels = false;
        style.interaction.tooltip_delay = 0.6;
        style.spacing.scroll.bar_width = 6.0;
        style.spacing.scroll.floating = true;
        style.spacing.scroll.floating_width = 4.0;
        style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn covers_set_the_hue() {
        let flat = |rgb: [u8; 3]| RgbaImage::from_pixel(8, 8, image::Rgba([rgb[0], rgb[1], rgb[2], 255]));
        let red = Tint::of(&flat([200, 40, 30]));
        assert!((15.0..45.0).contains(&red.hue) && red.chroma == 1.0, "{}", red.hue);
        assert!(Tint::of(&flat([120, 120, 120])).chroma < 0.05);
        // oklch(0.82 0.12 235), worked out separately.
        let accent = Theme::new(Tint::default()).accent;
        for (a, b) in [(accent.r(), 110), (accent.g(), 208), (accent.b(), 255)] {
            assert!(a.abs_diff(b) < 3, "{accent:?}");
        }
    }
}
