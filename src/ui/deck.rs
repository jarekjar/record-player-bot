//! The bottom row: input, meters, equalizer and listening.

use super::sites::select_all;
use super::theme::{Theme, fade};
use super::widgets::*;
use super::{Cx, Live};
use crate::app::{Audio, Source};
use crate::audio::Levels;
use crate::dsp::{Band, EQ_RANGE, MAX_BANDS, Shape as Kind, octave_bands, response};
use egui::epaint::Mesh;
use egui::{Align2, Color32, CursorIcon, Id, Key, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, WidgetInfo, pos2, vec2};
use std::sync::LazyLock;

const FMIN: f64 = 20.0;
const FMAX: f64 = 20_000.0;
const LINES: [f64; 9] = [30.0, 50.0, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0];
const KINDS: [(&str, Kind); 5] = [
    ("Bell", Kind::Bell),
    ("Low shelf", Kind::LowShelf),
    ("High shelf", Kind::HighShelf),
    ("Low cut", Kind::LowCut),
    ("High cut", Kind::HighCut),
];

const PRESETS: [(&str, [f64; 10]); 7] = [
    ("Flat", [0.0; 10]),
    ("Warm", [1.0, 2.5, 3.0, 2.0, 1.0, 0.0, -0.5, -1.0, -1.5, -2.0]),
    ("Deep bass", [5.0, 5.5, 4.0, 1.5, 0.0, -0.5, 0.0, 0.0, 0.0, 0.0]),
    ("Bright", [0.0, 0.0, 0.0, -0.5, -0.5, 0.0, 1.5, 2.5, 3.5, 4.0]),
    ("Vocal forward", [-2.0, -1.5, -1.0, 0.0, 1.5, 3.0, 3.0, 1.5, 0.0, -0.5]),
    ("Worn record", [-2.0, 0.0, 1.0, 1.0, 0.5, 0.0, 0.0, -2.0, -5.0, -8.0]),
    ("Late night", [-5.0, -3.0, -1.0, 0.5, 1.0, 1.0, 1.0, 0.0, -1.5, -3.0]),
];

/// The frequencies the curve is worked out at.
static CURVE: LazyLock<Vec<f64>> =
    LazyLock::new(|| (0..=240).map(|i| FMIN * (FMAX / FMIN).powf(f64::from(i) / 240.0)).collect());

fn hz(f: f64) -> String {
    if f < 1000.0 {
        return format!("{f:.0}");
    }
    let k = format!("{:.*}", if f < 10_000.0 { 2 } else { 1 }, f / 1000.0);
    format!("{}k", k.trim_end_matches('0').trim_end_matches('.'))
}

/// Three significant digits are plenty for a frequency.
fn round_freq(f: f64) -> f64 {
    let f = f.clamp(FMIN, FMAX);
    let unit = 10f64.powf(f.log10().floor() - 2.0);
    ((f / unit).round() * unit * 10.0).round() / 10.0
}

fn half(db: f64) -> f64 {
    ((db * 2.0).round() / 2.0).clamp(-EQ_RANGE, EQ_RANGE)
}

fn round_q(q: f64) -> f64 {
    (q.clamp(0.1, 12.0) * 100.0).round() / 100.0
}

fn is_cut(k: Kind) -> bool {
    matches!(k, Kind::LowCut | Kind::HighCut)
}

fn same(a: &[Band], b: &[Band]) -> bool {
    let near = |x: f64, y: f64| (x - y).abs() < 0.02;
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| {
            a.shape == b.shape && near(a.freq, b.freq) && near(a.gain, b.gain) && near(a.q, b.q)
        })
}

/// The middle of the widest stretch without a band.
fn emptiest(bands: &[Band]) -> f64 {
    let mut at: Vec<f64> = [FMIN, FMAX].into_iter().chain(bands.iter().map(|b| b.freq)).map(f64::ln).collect();
    at.sort_by(f64::total_cmp);
    let widest = at.windows(2).max_by(|a, b| (a[1] - a[0]).total_cmp(&(b[1] - b[0])));
    round_freq(widest.map_or(1000.0, |w| ((w[0] + w[1]) / 2.0).exp()))
}

#[derive(Default)]
pub struct Deck {
    gain: Live<f64>,
    volume: Live<f64>,
    bands: Live<Vec<Band>>,
    picked: Option<u32>,
    dragged: Option<u32>,
    /// A number being typed over: which box, and what's in it.
    typed: Option<(Id, String)>,
    spectrum: Vec<f32>,
    /// Where each needle is, and how fast it moves.
    needles: [[f32; 2]; 2],
    peak: f32,
    peak_age: f32,
    since_clip: f32,
    since_limit: f32,
}

impl Deck {
    /// Returns whether the needles or the spectrum are still moving.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect) -> bool {
        let theme = cx.theme;
        let levels = cx.app.levels();
        let p = ui.painter().clone();
        gradient(&p, area, 1, 12, |_, v| theme.deck_top.lerp_to_gamma(theme.deck, (v / 0.45).min(1.0)));
        p.hline(area.x_range(), area.top(), Stroke::new(1.0, theme.line));
        let meters = (area.width() - 268.0 - 236.0 - 480.0).clamp(290.0, 390.0);
        let edges = [0.0, 268.0, 268.0 + meters, area.width() - 236.0, area.width()].map(|x| area.left() + x);
        let zone = |i: usize| Rect::from_min_max(pos2(edges[i], area.top()), pos2(edges[i + 1], area.bottom()));
        for x in &edges[1..4] {
            p.vline(*x, area.y_range(), Stroke::new(1.0, theme.line));
        }
        self.input(ui, cx, zone(0));
        let moving = self.meters(ui, cx, zone(1), levels.as_ref());
        let rolling = self.equalizer(ui, cx, zone(2), levels.as_ref());
        self.listen(ui, cx, zone(3));
        moving || rolling
    }

    fn input(&mut self, ui: &mut Ui, cx: &Cx, area: Rect) {
        let (theme, state) = (cx.theme, &cx.state);
        let r = area.shrink2(vec2(18.0, 12.0));
        let online = state.source == Source::Online;
        title(ui, &theme, r, if online { "Online input" } else { "Input" });
        let at = pos2(r.right() - 14.0, r.top() + 14.0);
        if icon_button(ui, &theme, Id::unique("rescan"), at, Icon::Refresh, 16.0, "Rescan audio devices", true).clicked() {
            cx.later(|app| app.refresh());
        }
        let rect = Rect::from_min_size(r.min + vec2(0.0, 38.0), vec2(r.width(), 34.0));
        if let Some(name) = devices(ui, &theme, rect, "Input device", state.input.as_ref(), &state.inputs) {
            cx.audio(Audio::Input(name));
        }
        problem(ui, &theme, rect, state.input_error.as_ref());

        let gain = self.gain.get(cx, &state.gain);
        let shown = format!("{}{gain:.1} dB", if gain > 0.0 { "+" } else { "" });
        let knob = Knob { label: "Gain", value: gain, min: -12.0, max: 30.0, step: 0.5, reset: 0.0, shown };
        if let Some(v) = knob.show(ui, &theme, Id::unique("gain"), r.left() + 44.0, area.bottom() - 144.0) {
            self.gain.set(cx, v);
        }
        self.gain.send(cx, Audio::Gain);

        let all = ["Rumble filter", "Mono", "De-click"];
        let labels = if online { &all[1..] } else { &all[..] };
        let left = r.right() - labels.iter().map(|l| toggle_width(ui, l)).fold(0.0, f32::max);
        let middle = area.bottom() - 84.0;
        let step = 26.0; // the switches are 20 px tall, so they need room between them
        let top = middle - step * (labels.len() as f32 - 1.0) / 2.0;
        if !online {
            let t = toggle(ui, &theme, Id::unique("rumble"), pos2(left, top), "Rumble filter", state.rumble);
            if t.on_hover_text("Cuts motor noise and warp wobble below 25 Hz").clicked() {
                cx.audio(Audio::Rumble(!state.rumble));
            }
        }
        let mono = top + step * if online { 0.0 } else { 1.0 };
        let t = toggle(ui, &theme, Id::unique("mono"), pos2(left, mono), "Mono", state.mono);
        if t.on_hover_text("Best for mono pressings").clicked() {
            cx.audio(Audio::Mono(!state.mono));
        }
        let t = toggle(ui, &theme, Id::unique("declick"), pos2(left, mono + step), "De-click", state.declick);
        if t.on_hover_text("Fills in pops and clicks from dust and scratches").clicked() {
            cx.audio(Audio::Declick(!state.declick));
        }
    }

    fn listen(&mut self, ui: &mut Ui, cx: &Cx, area: Rect) {
        let (theme, state) = (cx.theme, &cx.state);
        let r = area.shrink2(vec2(18.0, 12.0));
        title(ui, &theme, r, "Live listen");
        let rect = Rect::from_min_size(r.min + vec2(0.0, 38.0), vec2(r.width(), 34.0));
        if let Some(name) = devices(ui, &theme, rect, "Listen on", state.output.as_ref(), &state.outputs) {
            cx.audio(Audio::Output(name));
        }
        problem(ui, &theme, rect, state.output_error.as_ref());

        let volume = self.volume.get(cx, &state.volume);
        let shown = format!("{:.0}%", volume * 100.0);
        let knob = Knob { label: "Volume", value: volume, min: 0.0, max: 1.0, step: 0.01, reset: 0.7, shown };
        if let Some(v) = knob.show(ui, &theme, Id::unique("volume"), r.left() + 44.0, area.bottom() - 144.0) {
            self.volume.set(cx, v);
        }
        self.volume.send(cx, Audio::Volume);

        let c = pos2(r.right() - 46.0, area.bottom() - 82.0);
        let words = if state.monitor { "Listening" } else { "Listen" };
        let spot = Rect::from_center_size(c, vec2(92.0, 92.0));
        let r = press(ui, spot, Id::unique("listen"), words, true);
        let p = ui.painter();
        shadow(p, spot, 46.0, [0, 4], 10, 130);
        p.circle_filled(c, 46.0, if state.monitor { theme.accent } else { theme.raised });
        p.add(Shape::line(arc(c, 45.5, -1.1, 1.1), Stroke::new(1.0, Color32::from_white_alpha(30))));
        let ink = match (state.monitor, r.hovered()) {
            (true, _) => theme.on_accent,
            (false, true) => theme.text,
            (false, false) => theme.soft,
        };
        icon(p, Icon::Headphones, c - vec2(0.0, 11.0), 26.0, ink);
        let weight = if state.monitor { Bold } else { Regular };
        text(p, c + vec2(0.0, 14.0), Align2::CENTER_CENTER, words, 14.0, weight, ink);
        focus_ring(ui, &r, 46.0, &theme);
        if r.clicked() {
            cx.audio(Audio::Monitor(!state.monitor));
        }
    }

    fn meters(&mut self, ui: &mut Ui, cx: &Cx, area: Rect, levels: Option<&Levels>) -> bool {
        let (theme, dt) = (&cx.theme, cx.dt);
        let r = area.shrink2(vec2(18.0, 14.0));
        let wide = (r.width() - 10.0) / 2.0;
        let high = (wide * 126.0 / 200.0).min(r.height() - 40.0);
        let top = r.top() + (r.height() - 27.0 - high) / 2.0;
        let mut moving = false;
        for (i, name) in ["Left", "Right"].into_iter().enumerate() {
            let target = levels.map_or(0.0, |l| position(l.rms[i] - ZERO_VU));
            // A damped spring that takes about 300 ms to settle, like a real VU movement.
            let [x, v] = &mut self.needles[i];
            let steps = (dt / 0.008).ceil().max(1.0);
            for _ in 0..steps as u32 {
                *v += (260.0 * (target - *x) - 27.0 * *v) * dt / steps;
                *x += *v * dt / steps;
            }
            moving |= v.abs() > 0.002 || (target - *x).abs() > 0.002;
            let face = Rect::from_min_size(pos2(r.left() + i as f32 * (wide + 10.0), top), vec2(wide, high));
            vu(ui.painter(), face, name, *x);
            ui.interact(face, Id::unique(("vu", i)), Sense::hover())
                .widget_info(|| WidgetInfo::labeled(egui::Role::Image, true, format!("{name} channel VU meter")));
        }

        self.peak_age += dt;
        self.since_clip += dt;
        self.since_limit += dt;
        let peak = levels.map_or(-100.0, |l| l.out_peak);
        if peak >= self.peak || self.peak_age > 1.2 {
            (self.peak, self.peak_age) = (peak, 0.0);
        }
        if levels.is_some_and(|l| l.in_peak > 6.0) {
            self.since_clip = 0.0;
        }
        if levels.is_some_and(|l| l.limiting) {
            self.since_limit = 0.0;
        }
        let y = r.bottom() - 9.0;
        let p = ui.painter();
        let label = text(p, pos2(r.left(), y), Align2::LEFT_CENTER, "Peak", 12.0, Regular, theme.soft);
        let words = if self.peak > -90.0 { format!("{:.1} dB", self.peak) } else { "Silent".into() };
        text(p, pos2(label.right() + 4.0, y), Align2::LEFT_CENTER, &words, 12.0, Bold, theme.text);
        let led = |x: f32, words: &str, hint: &str, on: bool, color: Color32| {
            let p = ui.painter();
            let ink = if on { theme.text } else { theme.soft };
            let r = text(p, pos2(x, y), Align2::RIGHT_CENTER, words, 12.0, Regular, ink);
            let c = pos2(r.left() - 10.0, y);
            if on {
                p.circle_filled(c, 7.0, fade(color, 0.3));
            }
            p.circle_filled(c, 4.0, if on { color } else { theme.line });
            ui.interact(r.expand2(vec2(14.0, 4.0)), Id::unique(words), Sense::hover()).on_hover_text(hint);
        };
        let hint = "The signal is far too hot. Turn the gain down.";
        led(r.right(), "Too loud", hint, self.since_clip < 1.0, theme.red);
        led(r.center().x + 38.0, "Limiter", "The limiter is holding peaks back", self.since_limit < 0.25, theme.amber);
        moving || self.since_clip < 1.0 || self.since_limit < 0.25 || levels.is_some_and(|l| l.out_peak > -80.0)
    }

    fn equalizer(&mut self, ui: &mut Ui, cx: &Cx, area: Rect, levels: Option<&Levels>) -> bool {
        let (theme, state) = (cx.theme, &cx.state);
        let r = area.shrink2(vec2(18.0, 12.0));
        let before = self.bands.get(cx, &state.eq);
        let mut bands = before.clone();

        title(ui, &theme, r, "Equalizer");
        let y = r.top() + 14.0;
        let mut x = r.right() - toggle_width(ui, "On");
        if toggle(ui, &theme, Id::unique("eq on"), pos2(x, y), "On", state.eq_on).clicked() {
            cx.audio(Audio::EqOn(!state.eq_on));
        }
        x -= 142.0;
        let names = PRESETS.map(|p| p.0.to_owned());
        let shown = PRESETS.iter().find(|p| same(&octave_bands(&p.1), &bands)).map_or("Custom", |p| p.0);
        let rect = Rect::from_min_size(pos2(x, y - 17.0), vec2(130.0, 34.0));
        if let Some(i) = select(ui, &theme, Id::unique("preset"), rect, "EQ preset", shown, &names) {
            bands = octave_bands(&PRESETS[i].1);
            self.picked = None;
        }
        let full = bands.len() >= MAX_BANDS;
        let add = Button::new(if r.width() < 390.0 { "Add" } else { "Add band" }, Look::Small).enabled(!full).icon(Icon::Plus);
        x -= add.size(ui).x + 12.0;
        let r_add = add.show(ui, &theme, Id::unique("add band"), pos2(x, y - 15.0));
        let hint = if full { format!("{MAX_BANDS} bands is the limit") } else { "Or double-click the graph".into() };
        if r_add.on_hover_text(hint).clicked() {
            let freq = emptiest(&bands);
            self.add(&mut bands, freq, 0.0);
        }

        let graph = Rect::from_min_max(pos2(r.left(), r.top() + 34.0), pos2(r.right(), r.bottom() - 38.0));
        let moving = self.graph(ui, &theme, state.eq_on, cx.dt, graph, &mut bands, levels);
        let row = Rect::from_min_max(pos2(r.left(), r.bottom() - 30.0), r.max);
        self.inspector(ui, &theme, row, &mut bands);
        if bands != before {
            self.bands.set(cx, bands);
        }
        self.bands.send(cx, Audio::Eq);
        moving
    }

    fn add(&mut self, bands: &mut Vec<Band>, freq: f64, gain: f64) {
        if bands.len() < MAX_BANDS {
            let id = bands.iter().map(|b| b.id).max().unwrap_or(0) + 1;
            bands.push(Band { id, shape: Kind::Bell, freq, gain, q: 1.4 });
            self.picked = Some(id);
        }
    }

    fn graph(
        &mut self, ui: &mut Ui, theme: &Theme, eq_on: bool, dt: f32, r: Rect, bands: &mut Vec<Band>,
        levels: Option<&Levels>,
    ) -> bool {
        const PAD: f32 = 14.0;
        let on = if eq_on { 1.0 } else { 0.35 };
        let p = ui.painter().with_clip_rect(r.expand(1.0));
        let octaves = (FMAX / FMIN).ln();
        let x = |f: f64| r.left() + ((f / FMIN).ln() / octaves) as f32 * r.width();
        let reach = r.height() / 2.0 - PAD;
        let y = |db: f64| r.center().y - (db / EQ_RANGE) as f32 * reach;
        let freq_at = |px: f32| round_freq(FMIN * (octaves * f64::from((px - r.left()) / r.width())).exp());
        let gain_at = |py: f32| half(f64::from((r.center().y - py) / reach) * EQ_RANGE);

        // The sound, as one smooth shape. Tilted by 3 dB per octave so music reads level.
        let bars = levels.map(|l| l.spectrum.as_slice()).unwrap_or(&[]);
        self.spectrum.resize(self.spectrum.len().max(bars.len()), 0.0);
        let count = self.spectrum.len().max(1) as f32;
        let mut moving = false;
        for (i, was) in self.spectrum.iter_mut().enumerate() {
            let octave = (i as f32 + 0.5) / count * (FMAX / FMIN).log2() as f32;
            let db = bars.get(i).copied().unwrap_or(-120.0);
            let target = ((db + (octave - 5.0) * 3.0 + 78.0) / 66.0).clamp(0.0, 1.0);
            let next = if target > *was {
                *was + (target - *was) * (dt * 30.0).min(1.0)
            } else {
                target.max(*was - dt * 0.9)
            };
            moving |= (next - *was).abs() > 0.002;
            *was = next;
        }
        let smooth = |t: f32| {
            let at = (t * count - 0.5).clamp(0.0, count - 1.0);
            let (i, f) = (at as usize, at.fract());
            let v = |i: usize| self.spectrum.get(i.min(count as usize - 1)).copied().unwrap_or(0.0);
            v(i) + (v(i + 1) - v(i)) * f * f * (3.0 - 2.0 * f)
        };
        let mut mesh = Mesh::default();
        let steps = (r.width() / 3.0) as u32;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let (at, v) = (r.left() + r.width() * t, smooth(t));
            mesh.colored_vertex(pos2(at, r.bottom() - v * r.height()), fade(theme.spectrum, v));
            mesh.colored_vertex(pos2(at, r.bottom()), Color32::TRANSPARENT);
            if i < steps {
                mesh.add_triangle(i * 2, i * 2 + 1, i * 2 + 2);
                mesh.add_triangle(i * 2 + 1, i * 2 + 3, i * 2 + 2);
            }
        }
        p.add(Shape::mesh(mesh));

        for f in LINES {
            p.vline(x(f), r.y_range(), Stroke::new(1.0, theme.line));
            text(&p, pos2(x(f) + 3.0, r.bottom() - 7.0), Align2::LEFT_CENTER, &hz(f), 10.0, Regular, theme.soft);
        }
        for db in [-12i32, -6, 0, 6, 12] {
            let at = y(f64::from(db));
            let ink = if db == 0 { fade(theme.soft, 0.5) } else { theme.line };
            p.hline(r.x_range(), at, Stroke::new(1.0, ink));
            if db != 0 {
                let sign = if db > 0 { '+' } else { '−' };
                let words = format!("{sign}{}", db.abs());
                text(&p, pos2(r.left() + 3.0, at - 7.0), Align2::LEFT_CENTER, &words, 10.0, Regular, theme.soft);
            }
        }

        let back = ui.interact(r, Id::unique("eq graph"), Sense::click());
        if back.is_pointer_button_down_on() {
            self.picked = None;
        }
        if back.double_clicked()
            && let Some(at) = back.interact_pointer_pos()
        {
            self.add(bands, freq_at(at.x), gain_at(at.y));
        }

        let curve: Vec<Pos2> = CURVE
            .iter()
            .zip(response(bands, &CURVE))
            .map(|(f, db)| pos2(x(*f), y(db.clamp(-EQ_RANGE * 1.5, EQ_RANGE * 1.5))))
            .collect();
        let mut mesh = Mesh::default();
        let tone = fade(theme.accent, 0.14 * on);
        for (i, at) in (0u32..).zip(&curve) {
            mesh.colored_vertex(*at, tone);
            mesh.colored_vertex(pos2(at.x, y(0.0)), tone);
            if i > 0 {
                let i = i * 2;
                mesh.add_triangle(i - 2, i - 1, i);
                mesh.add_triangle(i - 1, i + 1, i);
            }
        }
        p.add(Shape::mesh(mesh));
        p.add(Shape::line(curve, Stroke::new(2.0, fade(theme.accent, on))));

        let mut remove = None;
        for b in bands.iter_mut() {
            // Cuts have no gain, so their handle sits on the zero line and height sets the sharpness.
            let cut = is_cut(b.shape);
            let sharp = |q: f64| (q / 0.707).log2() as f32 * 14.0;
            let at = pos2(x(b.freq), if cut { y(0.0) - sharp(b.q) } else { y(b.gain) });
            let id = Id::unique(("band", b.id));
            let spot = Rect::from_center_size(at, vec2(28.0, 28.0));
            let h = ui.interact(spot, id, Sense::click_and_drag());
            let name = KINDS.iter().find(|k| k.1 == b.shape).map_or("", |k| k.0);
            h.widget_info(|| WidgetInfo::slider(true, b.gain, format!("{name} at {} hertz", hz(b.freq))));
            if h.is_pointer_button_down_on() || h.gained_focus() {
                self.picked = Some(b.id);
            }
            if h.drag_started_by(egui::PointerButton::Primary) {
                self.dragged = Some(b.id);
            }
            if self.dragged == Some(b.id) {
                match h.interact_pointer_pos().filter(|_| h.dragged()) {
                    Some(to) => {
                        b.freq = freq_at(to.x);
                        if cut {
                            b.q = round_q((0.707 * 2f64.powf(f64::from((y(0.0) - to.y) / 14.0))).clamp(0.3, 8.0));
                        } else {
                            b.gain = gain_at(to.y);
                        }
                    }
                    None => self.dragged = None,
                }
            }
            if h.double_clicked() {
                b.gain = 0.0;
            }
            let turned = wheel(ui, &h);
            if turned != 0.0 {
                b.q = round_q(b.q * 1.12f64.powf(turned));
            }
            if h.has_focus() {
                let keep = egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() };
                ui.memory_mut(|m| m.set_focus_lock_filter(id, keep));
                ui.input(|i| {
                    let count = |k| i.num_presses(k) as f64;
                    b.gain = half(
                        b.gain
                            + 0.5 * (count(Key::ArrowUp) - count(Key::ArrowDown))
                            + 3.0 * (count(Key::PageUp) - count(Key::PageDown)),
                    );
                    let along = count(Key::ArrowRight) - count(Key::ArrowLeft);
                    if along != 0.0 {
                        b.freq = round_freq(b.freq * 1.04f64.powf(along));
                    }
                });
                if ui.input(|i| i.key_pressed(Key::Delete) || i.key_pressed(Key::Backspace)) {
                    remove = Some(b.id);
                }
            }
            if h.secondary_clicked() {
                remove = Some(b.id);
            }
            let picked = self.picked == Some(b.id);
            let fill = if picked || h.hovered() { theme.accent } else { theme.deck };
            p.circle_filled(at, 6.5, fade(fill, on.max(0.6)));
            let edge = if picked { theme.text } else { theme.accent };
            p.circle_stroke(at, 6.5, Stroke::new(2.5, fade(edge, on)));
            h.on_hover_and_drag_cursor(CursorIcon::Grab);
        }
        if let Some(id) = remove {
            bands.retain(|b| b.id != id);
            self.picked = None;
        }
        moving
    }

    fn inspector(&mut self, ui: &mut Ui, theme: &Theme, row: Rect, bands: &mut Vec<Band>) {
        let Some(b) = bands.iter_mut().find(|b| Some(b.id) == self.picked) else {
            let hint = "Drag a band to any frequency. Scroll on it to change its width, right-click to remove it.";
            return line(ui.painter(), row.left_center(), hint, 12.0, Regular, theme.soft, row.width());
        };
        let names = KINDS.map(|k| k.0.to_owned());
        let shown = KINDS.iter().find(|k| k.1 == b.shape).map_or("", |k| k.0);
        let rect = Rect::from_min_size(row.min, vec2(108.0, 30.0));
        if let Some(i) = select(ui, theme, Id::unique("shape"), rect, "Shape", shown, &names) {
            b.shape = KINDS[i].1;
        }
        let mut x = rect.right() + 8.0;
        let mut spot = |width: f32| {
            let r = Rect::from_min_size(pos2(x, row.top()), vec2(width, 30.0));
            x = r.right() + 8.0;
            r
        };
        if let Some(v) = self.field(ui, theme, spot(84.0), ("Frequency", b.id), "Hz", b.freq) {
            b.freq = round_freq(v);
        }
        if !is_cut(b.shape)
            && let Some(v) = self.field(ui, theme, spot(84.0), ("Gain", b.id), "dB", b.gain)
        {
            b.gain = half(v);
        }
        if let Some(v) = self.field(ui, theme, spot(76.0), ("Width (Q)", b.id), "Q", b.q) {
            b.q = round_q(v);
        }
        let remove = Button::new("Remove band", Look::Small);
        let rect = spot(remove.size(ui).x);
        if remove.show_in(ui, theme, Id::unique("remove band"), rect).clicked() {
            let id = b.id;
            bands.retain(|b| b.id != id);
            self.picked = None;
        }
    }

    /// A number that can be typed over, applied with Enter or by leaving the box.
    fn field(
        &mut self, ui: &mut Ui, theme: &Theme, rect: Rect, key: (&str, u32), unit: &str, value: f64,
    ) -> Option<f64> {
        let id = Id::unique(key);
        ui.painter().rect_filled(rect, 8.0, theme.raised);
        let end = pos2(rect.right() - 9.0, rect.center().y);
        let unit = text(ui.painter(), end, Align2::RIGHT_CENTER, unit, 12.0, Regular, theme.soft);
        let inner = Rect::from_min_max(rect.min + vec2(9.0, 0.0), pos2(unit.left() - 4.0, rect.bottom()));
        let mut words = match &self.typed {
            Some((typed, words)) if *typed == id => words.clone(),
            _ => value.to_string(),
        };
        let r = ui.put(
            inner,
            egui::TextEdit::singleline(&mut words)
                .id(id)
                .font(super::theme::font(13.0, Regular))
                .text_color(theme.text)
                .frame(egui::Frame::NONE)
                .margin(egui::Margin::ZERO)
                .align(Align2::RIGHT_CENTER)
                .desired_width(inner.width())
                .min_size(inner.size()),
        );
        if r.gained_focus() {
            select_all(ui, id, &words);
        }
        if r.changed() {
            self.typed = Some((id, words.clone()));
        }
        if r.has_focus() {
            ui.painter().rect_stroke(rect, 8.0, Stroke::new(2.0, theme.accent), egui::StrokeKind::Middle);
        }
        let done = r.lost_focus();
        r.on_hover_text(key.0);
        if !done {
            return None;
        }
        let typed = self.typed.take().filter(|(typed, _)| *typed == id)?;
        let cancelled = ui.input(|i| i.key_pressed(Key::Escape));
        typed.1.trim().replace(',', ".").parse().ok().filter(|v: &f64| v.is_finite() && !cancelled)
    }
}

fn title(ui: &Ui, theme: &Theme, r: Rect, words: &str) {
    text(ui.painter(), r.min + vec2(0.0, 14.0), Align2::LEFT_CENTER, words, 15.0, Bold, theme.text);
}

fn problem(ui: &Ui, theme: &Theme, under: Rect, words: Option<&String>) {
    if let Some(words) = words {
        let g = paragraph(ui.painter(), words, 11.0, Regular, theme.problem, under.width(), 1.1, 2);
        ui.painter().galley(under.left_bottom() + vec2(0.0, 2.0), g, theme.problem);
    }
}

fn devices(
    ui: &Ui, theme: &Theme, rect: Rect, label: &str, current: Option<&String>, all: &[String],
) -> Option<String> {
    let shown = current.map_or("No device", String::as_str);
    let i = select(ui, theme, Id::unique(label), rect, label, shown, all)?;
    Some(all[i].clone())
}

const ZERO_VU: f32 = -16.0; // dBFS RMS shown as 0 VU
const SWING: f32 = 46.0;

fn position(vu: f32) -> f32 {
    let amp = |db: f32| 10f32.powf(db / 20.0);
    ((amp(vu) - amp(-20.0)) / (amp(3.0) - amp(-20.0))).clamp(0.0, 1.06)
}

/// A meter face, drawn on a sheet 200 wide whose pivot is at (100, 118).
fn vu(p: &Painter, face: Rect, name: &str, needle: f32) {
    let ink = Color32::from_rgb(0x22, 0x1a, 0x10);
    let hot = Color32::from_rgb(0xb3, 0x26, 0x1a);
    shadow(p, face.expand(4.0), 10.0, [0, 6], 14, 160);
    p.rect_filled(face.expand(4.0), 10.0, Color32::from_rgb(0x36, 0x37, 0x3a));
    p.rect_filled(face.expand(3.0), 9.0, Color32::from_rgb(0x14, 0x15, 0x18));
    let paper = [(0xff, 0xf3, 0xcf), (0xf3, 0xd9, 0x9c), (0xb9, 0x8a, 0x48)].map(|(r, g, b)| Color32::from_rgb(r, g, b));
    gradient(p, face, 36, 24, |u, v| {
        let d = ((u - 0.5) / 0.85).hypot((v - 1.0) / 1.05);
        let lit = if d < 0.45 {
            paper[0].lerp_to_gamma(paper[1], d / 0.45)
        } else {
            paper[1].lerp_to_gamma(paper[2], ((d - 0.45) / 0.55).min(1.0))
        };
        // The case shades the edges of the paper.
        let near = (u.min(1.0 - u) * face.width()).min((1.0 - v) * face.height()).min(v * face.height() - 3.0);
        lit.lerp_to_gamma(Color32::BLACK, 0.4 * (-near.max(0.0) / 5.0).exp())
    });

    let p = &p.with_clip_rect(face);
    let k = face.width() / 200.0;
    let pivot = pos2(face.left() + 100.0 * k, face.bottom() + 10.0 * k);
    let angle = |x: f32| (-SWING + x * SWING * 2.0).to_radians();
    let zero = position(0.0);
    p.add(Shape::line(arc(pivot, 80.0 * k, angle(0.0), angle(zero)), Stroke::new(1.4 * k, ink)));
    p.add(Shape::line(arc(pivot, 80.0 * k, angle(zero), angle(1.0)), Stroke::new(5.0 * k, hot)));
    for mark in [-20i32, -10, -7, -5, -3, -2, -1, 0, 1, 2, 3] {
        let a = angle(position(mark as f32));
        let named = [-20, -10, -5, -3, 0, 3].contains(&mark);
        let color = if mark > 0 { hot } else { ink };
        let ends = [80.0, if named { 89.0 } else { 85.0 }].map(|r| on_circle(pivot, r * k, a));
        p.line_segment(ends, Stroke::new(1.4 * k, color));
        if named {
            let words = if mark > 0 { format!("+{mark}") } else { mark.abs().to_string() };
            tilted_text(p, on_circle(pivot, 98.0 * k, a), &words, 10.0 * k, a, color);
        }
    }
    text(p, pos2(pivot.x, pivot.y - 49.0 * k), Align2::CENTER_CENTER, "VU", 14.0 * k, Bold, ink);
    let corner = pos2(face.left() + 14.0 * k, pivot.y - 23.5 * k);
    text(p, corner, Align2::CENTER_CENTER, &name[..1], 10.0 * k, Bold, ink);
    let a = angle(needle);
    let shade = [0.0, 84.0].map(|r| on_circle(pivot, r * k, a) + vec2(2.5, 1.0) * k);
    p.line_segment(shade, Stroke::new(2.4 * k, Color32::from_rgba_unmultiplied(0x5a, 0x3b, 0x14, 0x55)));
    let dark = Color32::from_rgb(0x15, 0x11, 0x0c);
    p.line_segment([pivot, on_circle(pivot, 87.0 * k, a)], Stroke::new(1.7 * k, dark));
    p.circle_filled(pivot, 17.0 * k, dark);
    let glass = [face.min, face.right_top(), pos2(face.right(), face.top() + face.height() * 0.2)];
    let mut glass = glass.to_vec();
    glass.push(pos2(face.left(), face.top() + face.height() * 0.72));
    p.add(Shape::convex_polygon(glass, Color32::from_white_alpha(22), Stroke::NONE));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frequencies_read_like_an_engineer_writes_them() {
        for (f, words) in [(31.0, "31"), (1000.0, "1k"), (2050.0, "2.05k"), (10_000.0, "10k"), (12_500.0, "12.5k")] {
            assert_eq!(hz(f), words);
        }
        for (f, rounded) in [(31.4159, 31.4), (3014.0, 3010.0), (25_000.0, 20_000.0), (3.0, 20.0)] {
            assert!((round_freq(f) - rounded).abs() < 1e-9, "{f}");
        }
    }

    #[test]
    fn a_new_band_goes_where_there_is_room() {
        let band = |freq| Band { id: 1, shape: Kind::Bell, freq, gain: 0.0, q: 1.4 };
        assert_eq!(emptiest(&[]), 632.0);
        assert!(emptiest(&[band(100.0), band(200.0)]) > 1000.0);
    }

    #[test]
    fn the_meter_reads_zero_vu_before_the_end() {
        assert_eq!(position(-60.0), 0.0);
        assert!((0.6..0.8).contains(&position(0.0)) && (position(3.0) - 1.0).abs() < 1e-6);
    }

    /// Presses the mouse at one place, moves it to another and lets go, one step per frame.
    fn drag(from: Pos2, to: Pos2, mut draw: impl FnMut(&mut Ui)) {
        let ctx = egui::Context::default();
        crate::ui::theme::install_fonts(&ctx);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        let mut steps = vec![vec![], vec![egui::Event::PointerMoved(from)], vec![button(from, true)]];
        steps.extend((1..=10).map(|i| vec![egui::Event::PointerMoved(from.lerp(to, i as f32 / 10.0))]));
        steps.extend([vec![button(to, false)], vec![egui::Event::PointerMoved(to + vec2(50.0, 50.0))], vec![]]);
        for (i, events) in steps.into_iter().enumerate() {
            let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, vec2(800.0, 400.0)));
            let time = Some(i as f64 * 0.05);
            let mut out = ctx.run_ui(egui::RawInput { events, screen_rect, time, ..Default::default() }, &mut draw);
            out.textures_delta.clear();
        }
    }

    #[test]
    fn dragging_moves_a_band_and_turns_a_knob() {
        let theme = Theme::new(Default::default());
        let area = Rect::from_min_size(Pos2::ZERO, vec2(800.0, 228.0));
        let mut deck = Deck::default();
        let mut bands = vec![Band { id: 1, shape: Kind::Bell, freq: 632.0, gain: 0.0, q: 1.4 }];
        drag(area.center(), area.center() + vec2(200.0, -50.0), |ui| {
            deck.graph(ui, &theme, true, 0.05, area, &mut bands, None);
        });
        assert!(bands[0].freq > 2000.0 && (bands[0].gain - EQ_RANGE / 2.0).abs() < 0.6, "{:?}", bands[0]);

        let mut value = 0.0;
        drag(pos2(100.0, 144.0), pos2(100.0, 54.0), |ui| {
            let knob =
                Knob { label: "Gain", value, min: -10.0, max: 10.0, step: 0.5, reset: 0.0, shown: String::new() };
            value = knob.show(ui, &theme, Id::unique("knob"), 100.0, 100.0).unwrap_or(value);
        });
        assert_eq!(value, 10.0);
    }
}
