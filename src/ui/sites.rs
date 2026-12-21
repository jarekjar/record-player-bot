//! The Online tab: an address bar, room for the site, and what it's playing.

use super::Cx;
use super::widgets::*;
use crate::app::{Source, open_outside};
use crate::online;
use egui::{Align2, Id, Key, Rect, Sense, Ui, UiBuilder, Vec2, pos2, vec2};

const SITES: [(&str, &str); 5] = [
    ("YouTube", "https://www.youtube.com"),
    ("YouTube Music", "https://music.youtube.com"),
    ("SoundCloud", "https://soundcloud.com/discover"),
    ("Spotify", "https://open.spotify.com"),
    ("Bandcamp", "https://bandcamp.com/discover"),
];

/// Where the browser goes.
pub fn spot() -> Id {
    Id::unique("site")
}

#[derive(Default)]
pub struct Sites {
    /// What's typed in the address bar, until it's opened.
    typed: Option<String>,
    opening: Option<String>,
    /// The last address, to bring back if the browser was closed while out of sight.
    last: Option<String>,
}

impl Sites {
    pub fn opened(&mut self) {
        self.opening = None;
    }

    fn go(&mut self, cx: &Cx, address: &str) {
        if !address.trim().is_empty() {
            self.typed = None;
            self.opening = Some(address.to_owned());
            cx.ctx.request_repaint();
        }
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect) {
        // Drawn as "Opening…" once, before the window is busy starting the browser.
        cx.go = self.opening.clone();
        let open = cx.app.online.is_open();
        match online::url() {
            Some(url) => self.last = Some(url),
            None if self.opening.is_none() => {
                if let Some(last) = self.last.take() {
                    self.go(cx, &last);
                }
            }
            None => {}
        }
        let left = Rect::from_min_max(area.min + vec2(20.0, 0.0), area.max - vec2(280.0, 12.0));
        self.address(ui, cx, left, open);
        let site = Rect::from_min_max(left.min + vec2(0.0, 48.0), left.max);
        ui.painter().rect_filled(site, 4.0, cx.theme.deck);
        if open && self.opening.is_none() {
            egui::EmbeddedView::new(spot()).show_in(ui, site);
        } else {
            let (p, c) = (ui.painter(), site.center());
            text(p, c - vec2(0.0, 24.0), Align2::CENTER_CENTER, "Play something online", 28.0, Display, cx.theme.text);
            let words = if self.opening.is_some() {
                "Opening…"
            } else {
                "Pick a site above, or search YouTube. The sound goes through the virtual audio cable to the EQ and Discord."
            };
            let g = paragraph(p, words, 14.0, Regular, cx.theme.soft, 360.0, 1.4, 4);
            p.galley(pos2(c.x - g.size().x / 2.0, c.y + 6.0), g, cx.theme.soft);
        }
        self.side(ui, cx, Rect::from_min_max(pos2(area.right() - 260.0, area.top()), area.max - vec2(20.0, 16.0)), open);
    }

    fn address(&mut self, ui: &mut Ui, cx: &mut Cx, left: Rect, open: bool) {
        let (theme, y) = (cx.theme, left.top() + 18.0);
        let mut x = left.left() + 14.0;
        for (i, label, action) in
            [(Icon::Back, "Back", "back"), (Icon::Forward, "Forward", "forward"), (Icon::Refresh, "Reload", "reload")]
        {
            if icon_button(ui, &theme, Id::unique(action), pos2(x, y), i, 18.0, label, open).clicked() {
                online::run(action);
            }
            x += 34.0;
        }
        let mut right = left.right();
        for (name, address) in SITES.iter().rev() {
            let b = Button::new(name, Look::Quiet);
            let size = vec2(b.size(ui).x, 32.0);
            right -= size.x;
            let rect = Rect::from_min_size(pos2(right, y - 16.0), size);
            if b.show_in(ui, &theme, Id::unique(("go", name)), rect).clicked() {
                self.go(cx, address);
            }
            right -= 6.0;
        }
        let rect = Rect::from_min_max(pos2(x - 8.0, y - 18.0), pos2(right - 6.0, y + 18.0));
        let mut words = self.typed.clone().or_else(online::url).unwrap_or_default();
        let r = search_box(ui, &theme, Id::unique("address"), rect, &mut words, "Search YouTube or paste a link");
        if r.gained_focus() {
            select_all(ui, r.id, &words);
        }
        if r.changed() {
            self.typed = Some(words.clone());
        }
        if r.lost_focus() {
            if ui.input(|i| i.key_pressed(Key::Enter)) {
                self.go(cx, &words);
            } else {
                self.typed = self.typed.take().filter(|t| !t.is_empty());
            }
        }
    }

    fn side(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect, open: bool) {
        let (theme, state) = (cx.theme, cx.state.clone());
        let p = ui.painter().clone();
        let say = |at: &mut f32, words: &str, size: f32, weight: Weight, color| {
            let g = paragraph(&p, words, size, weight, color, area.width(), if size > 16.0 { 1.15 } else { 1.4 }, 8);
            let y = *at;
            *at += g.size().y + 8.0;
            p.galley(pos2(area.left(), y), g, color);
        };
        let press = |ui: &Ui, y: &mut f32, b: Button| {
            let (id, height) = (Id::unique(("online", b.label)), b.size(ui).y);
            let r = b.show(ui, &theme, id, pos2(area.left(), *y));
            *y += height + 8.0;
            r.clicked()
        };

        let mut y = area.top();
        match state.playing.as_ref().filter(|p| !p.title.is_empty()) {
            Some(playing) => {
                if let Some(t) = cx.art.get(&playing.art, area.width()) {
                    let size = t.resolution_vec2();
                    let k = (area.width() / size.x).min(240.0 / size.y);
                    let r = Rect::from_min_size(pos2(area.left(), y), size * k);
                    picture(&p, r, 4.0, t.id(), ALL);
                    y = r.bottom() + 8.0;
                }
                say(&mut y, &playing.title, 20.0, Bold, theme.text);
                say(&mut y, &playing.artist, 14.0, Regular, theme.soft);
                if playing.duration > 0.0 {
                    let at = pos2(area.left(), y + 8.0);
                    let from = text(&p, at, Align2::LEFT_CENTER, &clock(playing.position), 12.0, Regular, theme.soft);
                    let at = pos2(area.right(), y + 8.0);
                    let to = text(&p, at, Align2::RIGHT_CENTER, &clock(playing.duration), 12.0, Regular, theme.soft);
                    let bar = Rect::from_min_max(pos2(from.right() + 8.0, y + 6.0), pos2(to.left() - 8.0, y + 10.0));
                    p.rect_filled(bar, 2.0, theme.line);
                    let done = (playing.position / playing.duration).min(1.0) as f32;
                    let done = Rect::from_min_size(bar.min, vec2(bar.width() * done, 4.0));
                    p.rect_filled(done, 2.0, theme.accent);
                    y += 24.0;
                }
            }
            None => {
                let ad = state.playing.as_ref().is_some_and(|p| p.ad);
                let rest = "What's playing shows up here, and in Discord while you're live.";
                say(&mut y, if ad { "An ad is playing." } else { rest }, 14.0, Regular, theme.soft);
            }
        }
        if open {
            let playing = state.playing.as_ref().is_some_and(|p| p.playing);
            let b = Button::new(if playing { "Pause" } else { "Play" }, Look::Primary);
            let x = area.left() + b.size(ui).x + 8.0;
            if b.show(ui, &theme, Id::unique("pause"), pos2(area.left(), y)).clicked() {
                online::run("toggle");
            }
            let close = Button::new("Close site", Look::Quiet);
            if close.show(ui, &theme, Id::unique("close site"), pos2(x, y)).clicked() {
                self.last = None;
                online::close();
            }
            y += 52.0;
        }

        // Where the sound goes, at the bottom. Measured last time, drawn from there this time.
        let the = state.player.words().the;
        let id = Id::unique("route height");
        let height: f32 = ui.data(|d| d.get_temp(id)).unwrap_or(200.0);
        let top = (area.bottom() - height).max(y);
        let mut y = top;
        if !state.cable {
            let words = "No virtual audio cable is installed, so this sound can't reach Discord yet.";
            say(&mut y, words, 14.0, Regular, theme.problem);
            if press(ui, &mut y, Button::new("Get VB-CABLE (free)", Look::Quiet)) {
                open_outside("https://vb-audio.com/Cable/");
            }
            if press(ui, &mut y, Button::new("I installed it", Look::Quiet)) {
                cx.later(|app| app.refresh());
            }
        } else if state.source == Source::Deck {
            say(&mut y, &format!("{} is the current source.", the.replacen('t', "T", 1)), 14.0, Regular, theme.soft);
            if press(ui, &mut y, Button::new("Switch to online", Look::Primary)) {
                cx.act(|app| async move { app.set_source(Source::Online).await });
            }
        } else {
            if state.bot.since.is_none() && !state.monitor {
                let words = "You won't hear anything until you turn on Listen or go live.";
                say(&mut y, words, 13.0, Regular, theme.problem);
            }
            if press(ui, &mut y, Button::new(&format!("Switch back to {the}"), Look::Quiet)) {
                cx.act(|app| async move { app.set_source(Source::Deck).await });
            }
        }
        if state.cable {
            let words = "To stream another app, such as Spotify for Windows, set its output to CABLE Input in the \
                volume mixer.";
            say(&mut y, words, 12.0, Regular, theme.soft);
            if press(ui, &mut y, Button::new("Open volume mixer", Look::Quiet)) {
                open_outside("ms-settings:apps-volume");
            }
        }
        if (y - top - height).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(id, y - top));
            cx.ctx.request_repaint();
        }
    }
}

/// Selects everything in a text box, ready to be typed over.
pub fn select_all(ui: &Ui, id: Id, words: &str) {
    use egui::text::{CCursor, CCursorRange};
    if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
        let all = CCursorRange::two(CCursor::default(), CCursor::new(words.chars().count()));
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), id);
    }
}

/// A scrolling part of the window.
pub fn scroll<R>(ui: &mut Ui, id: &str, rect: Rect, offset: Option<f32>, add: impl FnOnce(&mut Ui) -> R) -> (R, f32) {
    let mut out = None;
    ui.scope_builder(UiBuilder::new().max_rect(rect).id_salt(id), |ui| {
        ui.set_clip_rect(rect.intersect(ui.clip_rect()));
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let mut area = egui::ScrollArea::vertical().id_salt(id).auto_shrink([false, false]);
        if let Some(y) = offset {
            area = area.vertical_scroll_offset(y);
        }
        let shown = area.show(ui, add);
        out = Some((shown.inner, shown.state.clamped_offset().y));
    });
    // The closure above always runs.
    out.unwrap_or_else(|| unreachable!())
}

/// Space in a scrolling list.
pub fn space(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover()).0
}
