//! The turntable, or what replaces it, and the record that's on it.

use super::{Channel, Cx};
use super::art::{self, Cover};
use super::sites::{scroll, space};
use super::stage::{self, Stage};
use super::theme::fade;
use super::widgets::*;
use crate::app::Source;
use crate::catalog::{Album, Track};
use crate::player::Player;
use eframe::egui_wgpu::RenderState;
use egui::{Align2, Color32, CursorIcon, Id, Painter, Pos2, Rect, Sense, Ui, WidgetInfo, pos2, vec2};
use image::RgbaImage;
use std::sync::mpsc::{Receiver, channel};
use std::time::Instant;

const DEFAULT_SIDE: f64 = 20.0 * 60.0;

/// Which side is playing: how long it is, how far in the track starts, and where its tracks end.
fn side_of(tracks: &[Track], track: Option<usize>) -> (f64, f64, Vec<f32>) {
    let mut at = 0.0;
    let ends: Vec<f64> = tracks
        .iter()
        .map(|t| {
            at += f64::from(t.seconds);
            at
        })
        .collect();
    let side = if at > 0.0 { at / 2.0 } else { DEFAULT_SIDE };
    let before = track.and_then(|t| t.checked_sub(1)).map_or(0.0, |t| ends[t]);
    let flipped = if before >= side - 1.0 { side } else { 0.0 };
    let gaps = ends.iter().map(|e| ((e - flipped) / side) as f32).filter(|g| (0.01..0.99).contains(g)).collect();
    (side, before - flipped, gaps)
}

/// Height of one song in a tracklist, which may need more than one line.
fn track_title(p: &Painter, t: &Track, weight: Weight, color: Color32, width: f32) -> std::sync::Arc<egui::Galley> {
    paragraph(p, &t.title, 14.0, weight, color, width - 90.0, 1.4, 4)
}

/// The songs on a record, with the one that's playing lit up.
pub fn tracks(ui: &mut Ui, cx: &Cx, album: &Album, playing: Option<usize>, follow: bool) {
    let theme = &cx.theme;
    for (i, t) in album.tracks.iter().enumerate() {
        let on = playing == Some(i);
        let ink = if on { theme.accent } else { theme.text };
        let title = track_title(ui.painter(), t, if on { Bold } else { Regular }, ink, ui.available_width());
        let r = space(ui, title.size().y + 6.0);
        let p = ui.painter();
        let y = r.top() + 13.0;
        if on {
            p.rect_filled(r, 6.0, theme.accent.gamma_multiply(0.2));
            icon(p, Icon::Play, pos2(r.left() + 13.0, y), 12.0, ink);
            if follow {
                ui.scroll_to_rect(r, None);
            }
        } else {
            let number = (i + 1).to_string();
            let faint = theme.soft.gamma_multiply(0.6);
            text(p, pos2(r.left() + 18.0, y), Align2::RIGHT_CENTER, &number, 14.0, Regular, faint);
        }
        p.galley(pos2(r.left() + 28.0, r.top() + 3.0), title, ink);
        let length = clock(f64::from(t.seconds));
        text(p, pos2(r.right() - 6.0, y), Align2::RIGHT_CENTER, &length, 14.0, Regular, if on { ink } else { theme.soft });
    }
}

pub struct Platter {
    gpu: Option<RenderState>,
    /// The player that's showing or on its way.
    player: Player,
    stage: Option<Stage>,
    loading: Option<Receiver<anyhow::Result<Stage>>>,
    failed: bool,
    view: [f32; 2],
    from: [f32; 2],
    /// When the 3D view first showed, and when this record arrived.
    since: f64,
    /// Whether the 3D switch was on last frame, so freezing happens once per switch.
    was_live: Option<bool>,
    arrived: f64,
    album: Option<String>,
    /// The cover on the paper label.
    label: Option<(String, String)>,
    labels: Channel<(String, RgbaImage)>,
    /// When the record or track started, to work out where the needle is.
    started: Option<(String, Instant)>,
    height: f32,
    shown_track: Option<usize>,
    /// A search to run in the records list.
    pub look_for: Option<String>,
}

impl Platter {
    pub fn new(gpu: Option<RenderState>) -> Self {
        Self {
            gpu,
            player: Player::default(),
            loading: None,
            failed: false,
            stage: None,
            view: [0.0; 2],
            from: [0.0; 2],
            since: 0.0,
            was_live: None,
            arrived: -10.0,
            album: None,
            label: None,
            labels: channel(),
            started: None,
            height: 0.0,
            shown_track: None,
            look_for: None,
        }
    }

    /// Gets a player ready while the last one stays in view.
    fn load(&mut self, cx: &Cx, player: Player) {
        self.player = player;
        let Some(gpu) = self.gpu.clone() else { return self.failed = true };
        let (send, receive) = channel();
        let ctx = cx.ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(Stage::load(gpu, player));
            ctx.request_repaint();
        });
        (self.loading, self.failed) = (Some(receive), false);
    }

    /// Prepares the paper label for the record that's on.
    fn relabel(&mut self, cx: &Cx, album: Option<&Album>) {
        let Some(album) = album else { return self.label = None };
        let cover = if album.art.is_empty() { &album.thumb } else { &album.art };
        let want = (album.id.clone(), cover.clone());
        if self.label.as_ref() != Some(&want) && self.stage.is_some() {
            let (send, ctx, album, paper) = (self.labels.0.clone(), cx.ctx.clone(), album.clone(), cx.theme.accent);
            let (cover, id) = (cover.clone(), want.0.clone());
            self.label = Some(want);
            cx.rt.spawn(async move {
                let found = if cover.is_empty() { None } else { art::fetch(&cover).await.ok() };
                let make = move || match found {
                    Some(cover) => art::cover_label(&cover),
                    None => art::plain_label(&album.title, &album.artist, paper),
                };
                if let Ok(label) = tokio::task::spawn_blocking(make).await {
                    let _ = send.send((id, label));
                    ctx.request_repaint();
                }
            });
        }
        for (id, label) in self.labels.1.try_iter() {
            if self.album.as_ref() == Some(&id)
                && let Some(stage) = &mut self.stage
            {
                stage.set_label(Some(label));
            }
        }
    }

    /// Draws everything left of the records. Returns whether something is still moving.
    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect) -> bool {
        let state = cx.state.clone();
        let album = state.now.as_ref();
        let id = album.map(|a| a.id.clone());
        if id != self.album {
            (self.album, self.arrived, self.shown_track) = (id.clone(), cx.now, None);
        }
        let live = state.three_d;
        if state.player != self.player || (self.stage.is_none() && self.loading.is_none() && !self.failed) {
            self.load(cx, state.player);
        }
        if self.was_live.is_none() {
            self.was_live = Some(live);
        } else if self.was_live != Some(live)
            && let Some(stage) = &mut self.stage
        {
            self.was_live = Some(live);
            if live {
                stage.thaw();
            } else {
                stage.freeze();
            }
        }
        if let Some(loaded) = self.loading.as_ref().and_then(|l| l.try_recv().ok()) {
            self.loading = None;
            self.since = cx.now;
            match loaded {
                Ok(mut stage) => {
                    if !live {
                        stage.freeze();
                    }
                    self.stage = Some(stage);
                    (self.label, self.view) = (None, [0.0; 2]);
                }
                Err(e) => {
                    log::error!("3D {}: {e:#}", self.player.words().name);
                    (self.stage, self.failed) = (None, true);
                }
            }
        }
        self.relabel(cx, album);

        let spinning = state.source == Source::Deck && (album.is_some() || state.bot.since.is_some() || state.monitor);
        let (side, before, gaps) = side_of(album.map_or(&[], |a| &a.tracks), state.track);
        let key = format!("{spinning}/{id:?}/{:?}", state.track);
        if self.started.as_ref().is_none_or(|(k, _)| *k != key) {
            self.started = Some((key, Instant::now()));
        }
        let passed = self.started.as_ref().map_or(0.0, |(_, at)| at.elapsed().as_secs_f64());
        let progress = if spinning { ((before + passed) / side).min(1.0) as f32 } else { 0.0 };

        let names = state.player.words();
        let p = ui.painter().with_clip_rect(area);
        let glow = cx.theme.glow;
        gradient(&p, area, 28, 28, |u, v| {
            let d = ((u - 0.36) / 0.7).hypot((v - 0.45) / 0.8);
            fade(glow, 1.0 - d)
        });

        // Drag to look around.
        let width = (ui.max_rect().width() * 0.21).clamp(230.0, 380.0);
        let words = Rect::from_min_max(
            pos2(area.right() - 28.0 - width, area.top() + 8.0),
            pos2(area.right() - 28.0, area.bottom() - 24.0),
        );
        let deck = ui.interact(area, Id::unique("deck view"), Sense::click_and_drag());
        deck.widget_info(|| {
            let on = album.map_or("no record", |a| &a.title);
            WidgetInfo::labeled(egui::Role::Image, true, format!("{}, {on}", names.name))
        });
        if deck.is_pointer_button_down_on() && ui.input(|i| i.pointer.any_pressed()) {
            self.from = self.view;
        }
        if let Some(by) = deck.total_drag_delta().filter(|_| deck.dragged()) {
            let to = [self.from[0] - by.x / 420.0, self.from[1] - by.y / 260.0];
            self.view = to.map(|v| v.clamp(-1.0, 1.0));
        }
        if deck.double_clicked() {
            self.view = [0.0; 2];
        }
        deck.on_hover_and_drag_cursor(if ui.input(|i| i.pointer.any_down()) {
            CursorIcon::Grabbing
        } else {
            CursorIcon::Grab
        });

        let mut moving = false;
        if let Some(stage) = &mut self.stage {
            let level = cx.app.levels().map_or(f32::MIN, |l| l.rms[0].max(l.rms[1]));
            stage.hear(level, state.track.filter(|_| spinning), passed);
            stage.set(stage::Look { key: id, spinning, gaps, accent: cx.theme.accent });
            stage.turn(self.view);
            let sharp = cx.ctx.pixels_per_point().max(1.5);
            let size = [area.width(), area.height()].map(|v| (v * sharp).round() as u32);
            let inset = (width + 24.0) * sharp;
            if let Some(texture) = stage.draw(size, inset, progress, cx.dt) {
                let seen = ((cx.now - self.since) / 0.8).min(1.0) as f32;
                p.image(texture, area, ALL, Color32::WHITE.gamma_multiply(seen));
                moving |= seen < 1.0;
            }
            moving |= stage.moving();
        } else if self.failed {
            let words = format!("{} couldn't start in 3D on this graphics card. Everything else still works.", names.name);
            let at = area.left_bottom() + vec2(24.0, -28.0);
            line(&p, at, &words, 13.0, Regular, cx.theme.problem, area.width() - width - 80.0);
        }

        // Shade under the words, so they read on the wood.
        let bg = cx.theme.bg;
        let shade = Rect::from_min_max(pos2(area.right() - area.width() * 0.52, area.top()), area.max);
        gradient(&p, shade, 20, 1, |u, _| fade(bg, 0.88 * (u / 0.45).min(1.0)));
        let spot = Rect::from_min_size(area.min + vec2(20.0, 16.0), vec2(150.0, 34.0));
        let options = Player::ALL.map(|p| p.words().name.to_owned());
        if let Some(i) = select(ui, &cx.theme, Id::unique("player"), spot, "Player", names.name, &options) {
            cx.later(move |app| app.set_player(Player::ALL[i]));
        }
        let switch = toggle(ui, &cx.theme, Id::unique("3d"), pos2(spot.right() + 18.0, spot.center().y), "3D", live);
        let hint = "Draw the player in 3D. Off uses far less GPU and CPU.";
        if switch.on_hover_text(hint).clicked() {
            cx.later(move |app| app.set_option("threeD", !live));
        }
        moving | self.words(ui, cx, words)
    }

    /// The record's cover, names and songs, centred in the height there is.
    fn words(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect) -> bool {
        let (state, theme) = (cx.state.clone(), cx.theme);
        let p = ui.painter().clone();
        let mut y = area.center().y - self.height.min(area.height()) / 2.0;
        let top = y;
        let left = area.left();
        let width = area.width();
        let mut moving = false;
        let song = state.song.as_ref();
        let names = state.player.words();

        if let Some(album) = &state.now {
            let into = ((cx.now - self.arrived) / 0.5).clamp(0.0, 1.0) as f32;
            moving |= into < 1.0;
            let into = 1.0 - (1.0 - into).powi(3);
            let w = width.min(area.height() * 0.35);
            let rect = Rect::from_min_size(pos2(left + 24.0 * (1.0 - into), y), vec2(w, w / 1.3));
            let mut fresh = p.clone();
            fresh.set_opacity(into);
            let address = if album.art.is_empty() { &album.thumb } else { &album.art };
            let cover = Cover { address, title: &album.title, artist: &album.artist, peek: 0.225 };
            cx.art.sleeve(&fresh, &theme, rect, &cover, 0.0);
            y = rect.bottom() + 14.0;

            let screen = ui.max_rect().width();
            let size = if album.title.chars().count() > 30 {
                (screen * 0.015).clamp(18.0, 24.0)
            } else {
                (screen * 0.02).clamp(22.0, 34.0)
            };
            y = put(&p, pos2(left, y), &album.title, size, Display, theme.text, width, 1.08) + 6.0;
            y = put(&p, pos2(left, y), &album.artist, 17.0, Regular, theme.soft, width, 1.4) + 6.0;
            // Nothing on it means the song isn't on this record, and shows up below instead.
            if state.source == Source::Deck && state.song_id && (song.is_none() || state.track.is_some()) {
                y = self.now_playing(&p, cx, Rect::from_min_size(pos2(left, y + 10.0), vec2(width, 0.0))) + 6.0;
            }

            let stray = state.source == Source::Deck && song.is_some() && state.track.is_none();
            let below = 52.0 + if stray { 70.0 } else { 0.0 };
            if !album.tracks.is_empty() {
                let title = |t| track_title(&p, t, Regular, theme.text, width).size().y + 6.0;
                let whole: f32 = album.tracks.iter().map(title).sum();
                let used = y - top + 10.0 + below;
                let list = whole.min((area.height() - used).max(80.0));
                let rect = Rect::from_min_size(pos2(left, y + 10.0), vec2(width, list));
                let follow = self.shown_track != state.track;
                self.shown_track = state.track;
                scroll(ui, &format!("songs {}", album.id), rect, None, |ui| tracks(ui, cx, album, state.track, follow));
                y = rect.bottom() + 6.0;
            }
            y += 10.0;
            let off = Button::new(names.take, Look::Quiet);
            let next = left + off.size(ui).x + 8.0;
            if off.show(ui, &theme, Id::unique("take off"), pos2(left, y)).clicked() {
                cx.act(|app| async move { app.take_off().await });
            }
            let wrong = Button::new("Wrong record", Look::Quiet).show(ui, &theme, Id::unique("wrong"), pos2(next, y));
            let hint = "Takes it off, removes it from My records, and stops it from being picked again";
            if wrong.on_hover_text(hint).clicked() {
                cx.act(|app| async move { app.wrong_record().await });
            }
            y += 36.0;
        } else {
            y = put(&p, pos2(left, y), names.empty, 32.0, Display, theme.text, width, 1.08) + 6.0;
            let hint = "Find a record to play. You can also go live without one.";
            y = put(&p, pos2(left, y), hint, 17.0, Regular, theme.soft, width, 1.4);
        }

        if let Some(song) = song.filter(|_| state.source == Source::Deck && state.track.is_none()) {
            y += 18.0;
            let mut x = left;
            if let Some(t) = cx.art.get(&song.art, 52.0) {
                let rect = Rect::from_min_size(pos2(left, y), vec2(52.0, 52.0));
                picture(&p, rect, 3.0, t.id(), cover_uv(t.resolution_vec2(), rect.size()));
                x += 64.0;
            }
            let room = area.right() - x;
            line(&p, pos2(x, y + 8.0), "Hearing", 12.0, Regular, theme.soft, room);
            line(&p, pos2(x, y + 26.0), &song.title, 14.0, Bold, theme.text, room);
            line(&p, pos2(x, y + 44.0), &song.artist, 14.0, Regular, theme.soft, room);
            y += 52.0;
            if state.now.is_none() {
                let find = Button::new("Find this record", Look::Quiet);
                if find.show(ui, &theme, Id::unique("find"), pos2(left, y + 10.0)).clicked() {
                    let name = if song.album.is_empty() { &song.title } else { &song.album };
                    self.look_for = Some(format!("{} {name}", song.artist));
                }
                y += 46.0;
            }
        }
        if (self.height - (y - top)).abs() > 0.5 {
            self.height = y - top;
            cx.ctx.request_repaint();
        }
        moving
    }

    /// The song, spelled out: a white or grey cover leaves no accent colour to pick it out with.
    fn now_playing(&self, p: &Painter, cx: &Cx, at: Rect) -> f32 {
        let (theme, song) = (&cx.theme, cx.state.song.as_ref());
        let (fill, ink) = if song.is_some() { (theme.accent, theme.on_accent) } else { (theme.raised, theme.soft) };
        let (words, size, weight) =
            song.map_or(("Listening for it…", 15.0, Medium), |s| (s.title.as_str(), 18.0, Bold));
        let title = paragraph(p, words, size, weight, ink, at.width() - 60.0, 1.2, 3);
        let rect = Rect::from_min_size(at.min, vec2(at.width(), title.size().y + 35.0));
        p.rect_filled(rect, 10.0, fill);
        for (i, period) in [0.9, 0.65, 1.1].into_iter().enumerate() {
            let swing = 0.5 - 0.5 * (cx.now * std::f64::consts::PI / period).cos() as f32;
            let height = 20.0 * if song.is_some() { 0.25 + 0.75 * swing } else { 0.25 };
            let base = pos2(rect.left() + 14.0 + i as f32 * 7.0, rect.center().y + 10.0);
            p.rect_filled(Rect::from_min_max(base - vec2(0.0, height), base + vec2(4.0, 0.0)), 2.0, ink);
        }
        let x = rect.left() + 44.0;
        let small = if song.is_some() { "Now playing" } else { "Song" };
        line(p, pos2(x, rect.top() + 17.0), small, 12.0, Regular, fade(ink, 0.8), 200.0);
        p.galley(pos2(x, rect.top() + 26.0), title, ink);
        rect.bottom()
    }
}

/// Draws a paragraph and says where it ends.
fn put(p: &Painter, at: Pos2, words: &str, size: f32, weight: Weight, color: Color32, width: f32, high: f32) -> f32 {
    let g = paragraph(p, words, size, weight, color, width, high, 4);
    let bottom = at.y + g.size().y;
    p.galley(at, g, color);
    bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_has_two_sides() {
        let songs: Vec<Track> = [300, 300, 300, 300].map(|seconds| Track { title: "Song".into(), seconds }).into();
        for (track, before) in [(None, 0.0), (Some(1), 300.0), (Some(2), 0.0), (Some(3), 300.0)] {
            let (side, at, gaps) = side_of(&songs, track);
            assert_eq!((side, at, gaps), (600.0, before, vec![0.5]), "{track:?}");
        }
        assert_eq!(side_of(&[], None), (DEFAULT_SIDE, 0.0, vec![]));
    }
}
