//! Covers from the web, kept only while they're on screen, and the record sleeves made from them.

use super::theme::{LABEL_FONT, Theme};
use super::widgets::*;
use ab_glyph::{Font, FontRef, PxScale, ScaleFont};
use crate::player::Player;
use anyhow::{Context, Result, bail};
use egui::{Align2, Color32, ColorImage, Painter, Pos2, Rect, Stroke, StrokeKind, TextureHandle, Vec2, pos2, vec2};
use image::{RgbaImage, imageops};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use tokio::sync::Semaphore;
use url::Url;

const BIGGEST: usize = 12_000_000;
/// Seconds a picture stays loaded after it was last on screen.
const KEEP: f64 = 30.0;

/// Downloads a picture. Only over https, and only from real sites.
pub async fn fetch(address: &str) -> Result<RgbaImage> {
    let mut url = Url::parse(address)?;
    if url.scheme() != "https" || !url.domain().is_some_and(|d| d.contains('.')) {
        bail!("Not a picture on the web: {address}");
    }
    if url.host_str() == Some("i.ytimg.com") {
        url.set_query(None); // with its options it can be an AVIF, which image can't read
    }
    let mut reply = crate::catalog::HTTP.get(url).send().await?.error_for_status()?;
    let mut bytes = vec![];
    while let Some(part) = reply.chunk().await? {
        bytes.extend_from_slice(&part);
        if bytes.len() > BIGGEST {
            bail!("That picture is too big.");
        }
    }
    let decode = move || image::load_from_memory(&bytes).map(|i| i.into_rgba8());
    tokio::task::spawn_blocking(decode).await?.context("That picture couldn't be read.")
}

enum Slot {
    Waiting,
    Failed,
    Ready(TextureHandle),
}

type Key = (String, u32);

pub struct Art {
    /// What the records are played on.
    pub player: Player,
    ctx: egui::Context,
    rt: tokio::runtime::Handle,
    slots: HashMap<Key, (Slot, f64)>,
    send: Sender<(Key, Option<RgbaImage>)>,
    receive: Receiver<(Key, Option<RgbaImage>)>,
    few: Arc<Semaphore>,
    pub vinyl: TextureHandle,
}

fn to_egui(i: &RgbaImage) -> ColorImage {
    ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i.as_raw())
}

impl Art {
    pub fn new(ctx: egui::Context, rt: tokio::runtime::Handle) -> Result<Self> {
        let vinyl = image::load_from_memory(include_bytes!("../../assets/vinyl.webp"))?.into_rgba8();
        let smooth = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..Default::default() };
        let vinyl = ctx.load_texture("vinyl", to_egui(&vinyl), smooth);
        let (send, receive) = channel();
        Ok(Self { ctx, rt, slots: HashMap::new(), send, receive, few: Arc::new(Semaphore::new(6)), vinyl, player: Player::default() })
    }

    /// Takes in what has arrived, and lets go of what hasn't been seen for a while.
    pub fn tidy(&mut self, now: f64) {
        for (key, image) in self.receive.try_iter() {
            if let Some((slot, _)) = self.slots.get_mut(&key) {
                *slot = match image {
                    Some(i) => Slot::Ready(self.ctx.load_texture(&key.0, to_egui(&i), Default::default())),
                    None => Slot::Failed,
                };
            }
        }
        self.slots.retain(|_, (slot, seen)| matches!(slot, Slot::Waiting) || now - *seen < KEEP);
    }

    /// The picture at an address, shrunk to `width` points wide, once it's here.
    pub fn get(&mut self, address: &str, width: f32) -> Option<TextureHandle> {
        if address.is_empty() {
            return None;
        }
        let pixels = ((width * self.ctx.pixels_per_point()).ceil() as u32).next_multiple_of(4);
        let key = (address.to_owned(), pixels);
        let now = self.ctx.input(|i| i.time);
        let (slot, seen) = self.slots.entry(key.clone()).or_insert_with(|| {
            let (send, ctx, few) = (self.send.clone(), self.ctx.clone(), self.few.clone());
            self.rt.spawn(async move {
                let _turn = few.acquire().await;
                let image = match fetch(&key.0).await {
                    Ok(i) if i.width() > pixels => {
                        let height = (i.height() * pixels / i.width()).max(1);
                        let shrink = move || imageops::resize(&i, pixels, height, imageops::FilterType::CatmullRom);
                        tokio::task::spawn_blocking(shrink).await.ok()
                    }
                    Ok(i) => Some(i),
                    Err(e) => {
                        log::info!("Picture {}: {e:#}", key.0);
                        None
                    }
                };
                let _ = send.send((key, image));
                ctx.request_repaint();
            });
            (Slot::Waiting, now)
        });
        *seen = now;
        if let Slot::Ready(texture) = slot { Some(texture.clone()) } else { None }
    }

    /// A cover as a cardboard sleeve with its record or CD peeking out. `out` slides them apart, from 0 to 1.
    pub fn sleeve(&mut self, p: &Painter, theme: &Theme, rect: Rect, cover: &Cover, out: f32) {
        let side = rect.height();
        let texture = self.get(cover.address, side);
        let whole = |t: &TextureHandle| cover_uv(t.resolution_vec2(), Vec2::splat(1.0));

        let hole = Color32::from_rgb(8, 8, 10);
        let disc = Rect::from_min_size(rect.min + vec2(rect.width() * cover.peek, side * 0.02), Vec2::splat(side * 0.96));
        let disc = disc.translate(vec2(disc.width() * 0.07 * out, 0.0));
        let print = |part: f32| {
            let label = Rect::from_center_size(disc.center(), disc.size() * part);
            match &texture {
                Some(t) => picture(p, label, label.width() / 2.0, t.id(), whole(t)),
                None => drop(p.circle_filled(label.center(), label.width() / 2.0, theme.accent)),
            }
        };
        match self.player {
            Player::Turntable => {
                shadow(p, disc, side * 0.48, [0, 4], 12, 150);
                picture(p, disc, 0.0, self.vinyl.id(), ALL);
                print(0.332);
                p.circle_filled(disc.center(), disc.width() * 0.01 + 0.5, hole);
            }
            Player::Cd => {
                let silver = Color32::from_rgb(0xc4, 0xc8, 0xcf);
                shadow(p, disc, side * 0.48, [0, 4], 12, 150);
                p.circle_filled(disc.center(), disc.width() / 2.0, silver);
                print(0.97);
                p.circle_filled(disc.center(), disc.width() * 0.17, silver);
                p.circle_filled(disc.center(), disc.width() * 0.065, hole);
            }
            Player::Walkman | Player::Boombox => {}
        }

        let card = Rect::from_min_size(rect.min - vec2(side * 0.02 * out, 0.0), Vec2::splat(side));
        shadow(p, card, 2.0, [3, 3], 12, 150);
        match &texture {
            Some(t) => picture(p, card, 2.0, t.id(), whole(t)),
            None => {
                gradient(p, card, 1, 4, |_, v| theme.glow.lerp_to_gamma(theme.raised, v));
                if cover.address.is_empty() {
                    let (pad, width) = (side * 0.12, side * 0.76);
                    let title = paragraph(p, cover.title, 14.0, Bold, theme.text, width, 1.25, 3);
                    p.galley(card.min + Vec2::splat(pad), title, theme.text);
                    let artist = paragraph(p, cover.artist, 13.0, Regular, theme.soft, width, 1.25, 2);
                    p.galley(pos2(card.left() + pad, card.bottom() - pad - artist.size().y), artist, theme.soft);
                }
            }
        }
        // Cardboard: a lit spine on the left and a dark opening on the right.
        let white = Color32::from_white_alpha;
        let black = Color32::from_black_alpha;
        gradient(p, card, 6, 6, |u, v| white((31.0 * (1.0 - (u + v) / 0.76).max(0.0)) as u8));
        p.vline(card.left() + 0.5, card.y_range(), Stroke::new(1.0, white(56)));
        p.vline(card.left() + 1.5, card.y_range(), Stroke::new(1.0, black(56)));
        let spine = Rect::from_min_size(card.min + vec2(2.0, 0.0), vec2(7.0, side));
        gradient(p, spine, 1, 1, |u, _| white((20.0 * (1.0 - u)) as u8));
        let mouth = Rect::from_min_max(pos2(card.right() - 5.0, card.top()), card.max);
        gradient(p, mouth, 1, 1, |u, _| black((89.0 * u) as u8));
        p.rect_stroke(card, 2.0, Stroke::new(1.0, white(20)), StrokeKind::Inside);
    }
}

pub struct Cover<'a> {
    pub address: &'a str,
    pub title: &'a str,
    pub artist: &'a str,
    /// How far across the record starts.
    pub peek: f32,
}

const LABEL: u32 = 1024;

/// The picture on a paper label: the cover, filling a square.
pub fn cover_label(cover: &RgbaImage) -> RgbaImage {
    let side = cover.width().min(cover.height());
    let (x, y) = ((cover.width() - side) / 2, (cover.height() - side) / 2);
    let square = imageops::crop_imm(cover, x, y, side, side).to_image();
    imageops::resize(&square, LABEL, LABEL, imageops::FilterType::CatmullRom)
}

/// A label for a record without a cover: its names on plain paper.
pub fn plain_label(title: &str, artist: &str, paper: Color32) -> RgbaImage {
    let [r, g, b, _] = paper.to_array();
    let mut label = RgbaImage::from_pixel(LABEL, LABEL, image::Rgba([r, g, b, 255]));
    let Ok(font) = FontRef::try_from_slice(LABEL_FONT) else { return label };
    for (words, middle, size, most) in [(title, 0.25, 92.0, 0.68), (artist, 0.76, 64.0, 0.6)] {
        let width = |size: f32| {
            let f = font.as_scaled(PxScale::from(size));
            words.chars().map(|c| f.h_advance(f.glyph_id(c))).sum::<f32>()
        };
        let size = size * (LABEL as f32 * most / width(size).max(1.0)).min(1.0);
        let f = font.as_scaled(PxScale::from(size));
        let mut x = (LABEL as f32 - width(size)) / 2.0;
        for c in words.chars() {
            let id = f.glyph_id(c);
            let glyph = id.with_scale_and_position(size, ab_glyph::point(x, LABEL as f32 * middle + size * 0.35));
            x += f.h_advance(id);
            let Some(outline) = font.outline_glyph(glyph) else { continue };
            let corner = outline.px_bounds().min;
            outline.draw(|dx, dy, ink| {
                let at = (corner.x as i32 + dx as i32, corner.y as i32 + dy as i32);
                if let (Ok(x), Ok(y)) = (u32::try_from(at.0), u32::try_from(at.1))
                    && let Some(px) = label.get_pixel_mut_checked(x, y)
                {
                    for v in &mut px.0[..3] {
                        *v = (f32::from(*v) * (1.0 - ink.min(1.0)) + 17.0 * ink.min(1.0)) as u8;
                    }
                }
            });
        }
    }
    label
}

/// A round picture, such as an artist's photo.
pub fn round_photo(p: &Painter, theme: &Theme, center: Pos2, radius: f32, photo: Option<TextureHandle>, name: &str) {
    match photo {
        Some(t) => {
            let rect = Rect::from_center_size(center, Vec2::splat(radius * 2.0));
            picture(p, rect, radius, t.id(), cover_uv(t.resolution_vec2(), Vec2::splat(1.0)));
        }
        None => {
            p.circle_filled(center, radius, theme.raised);
            let first = name.chars().next().unwrap_or(' ').to_string();
            text(p, center, Align2::CENTER_CENTER, &first, radius * 0.8, Bold, theme.soft);
        }
    }
}
