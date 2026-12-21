//! The settings boxes: one for Discord, and one for everything else.

use super::Cx;
use super::widgets::*;
use crate::discord::Status;
use egui::{Color32, Id, Key, Sense, Stroke, StrokeKind, Ui, vec2};

const CREDITS: &str = "Turntable: “Pioneer PLX-1000 Turntable Ltd. (Remastered)” by mateuszkolakowski. Record: \
    “12\" Vinyl Record” by AleixoAlonso. CD player: “Discman D150” by mittelwerk. All from Sketchfab, CC BY 4.0, \
    modified. Walkman by Mateusz Sadek, boombox by Thomas Paul Mouilleron, wood and lighting: from Poly Haven, CC0. \
    Font: Archivo by Omnibus-Type, OFL.";

#[derive(Clone, Copy, PartialEq)]
pub enum Page {
    Discord,
    General,
}

#[derive(Default)]
pub struct Settings {
    pub open: Option<Page>,
    token: String,
}

fn say(ui: &mut Ui, words: &str, size: f32, weight: Weight, color: Color32) {
    let width = ui.available_width();
    let g = paragraph(ui.painter(), words, size, weight, color, width, 1.4, 20);
    let (rect, _) = ui.allocate_exact_size(vec2(width, g.size().y), Sense::hover());
    ui.painter().galley(rect.min, g, color);
}

fn option(ui: &mut Ui, cx: &Cx, key: &'static str, label: &str, on: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
    if toggle(ui, &cx.theme, Id::unique(key), rect.left_center(), label, on).clicked() {
        cx.later(move |app| app.set_option(key, !on));
    }
}

fn button(ui: &mut Ui, cx: &Cx, b: Button) -> bool {
    let id = Id::unique(("settings", b.label));
    let (rect, _) = ui.allocate_exact_size(b.size(ui), Sense::hover());
    b.show_in(ui, &cx.theme, id, rect).clicked()
}

impl Settings {
    pub fn show(&mut self, cx: &Cx) {
        let Some(page) = self.open else { return };
        let theme = cx.theme;
        let frame = egui::Frame::new()
            .fill(theme.bg)
            .stroke(Stroke::new(1.0, theme.line))
            .corner_radius(16)
            .inner_margin(24)
            .shadow(egui::Shadow { offset: [0, 24], blur: 60, spread: 0, color: Color32::from_black_alpha(200) });
        let modal = egui::Modal::new(Id::unique("settings")).frame(frame).backdrop_color(Color32::from_black_alpha(150));
        let tall = cx.ctx.content_rect().height() - 100.0;
        let mut done = false;
        let shown = modal.show(&cx.ctx, |ui| {
            ui.set_width(432.0);
            egui::ScrollArea::vertical().max_height(tall).min_scrolled_height(tall).show(ui, |ui| {
                match page {
                    Page::Discord => self.discord(ui, cx),
                    Page::General => general(ui, cx),
                }
                ui.add_space(16.0);
                done = button(ui, cx, Button::new("Done", Look::Quiet));
                if page == Page::General {
                    ui.add_space(16.0);
                    say(ui, CREDITS, 12.0, Regular, theme.soft);
                }
            });
        });
        if done || shown.should_close() {
            self.open = None;
            self.token.clear();
        }
    }

    fn discord(&mut self, ui: &mut Ui, cx: &Cx) {
        let (theme, state) = (cx.theme, &cx.state);
        let bot = &state.bot;
        say(ui, "Discord", 22.0, Bold, theme.text);
        let words = match bot.status {
            Status::Online => format!("Signed in as {}.", bot.name.as_deref().unwrap_or_default()),
            Status::Connecting => "Connecting…".into(),
            _ => bot.error.clone().unwrap_or("No bot is connected.".into()),
        };
        say(ui, &words, 14.0, Regular, theme.text);
        if !bot.chat_commands {
            let words = "Chat commands are off. To use !spin and !nospin, turn on Message Content Intent for the bot \
                in the Discord Developer Portal, then reconnect.";
            say(ui, words, 13.0, Regular, theme.problem);
        }
        ui.add_space(10.0);
        say(ui, "Bot token", 14.0, Medium, theme.text);
        let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
        ui.painter().rect_filled(rect, 8.0, theme.raised);
        let inner = rect.shrink2(vec2(12.0, 0.0));
        let typed = text_box(ui, &theme, Id::unique("token"), inner, &mut self.token, "", 14.0, true);
        typed.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, "Bot token"));
        let edge = if typed.has_focus() { Stroke::new(2.0, theme.accent) } else { Stroke::new(1.0, theme.line) };
        ui.painter().rect_stroke(rect, 8.0, edge, StrokeKind::Inside);
        let words = "A new token replaces the current one. It's kept in Windows Credential Manager.";
        say(ui, words, 12.0, Regular, theme.soft);
        ui.horizontal(|ui| {
            let ready = !self.token.trim().is_empty();
            let enter = typed.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            let save = Button::new("Save and connect", Look::Primary).enabled(ready);
            if button(ui, cx, save) || (enter && ready) {
                let token = std::mem::take(&mut self.token);
                cx.act(|app| async move { app.save_token(&token).await });
            }
            if button(ui, cx, Button::new("Reconnect", Look::Quiet)) {
                cx.act(|app| async move { app.reconnect().await });
            }
        });
        ui.add_space(20.0);
        say(ui, "Posts", 22.0, Bold, theme.text);
        ui.add_space(6.0);
        let words = "Start a new post for each song instead of updating the last one";
        option(ui, cx, "postSongs", words, state.post_songs);
    }
}

fn general(ui: &mut Ui, cx: &Cx) {
    let (theme, state) = (cx.theme, &cx.state);
    say(ui, "Song recognition", 22.0, Bold, theme.text);
    let words = "While a record plays, the app sends audio fingerprints to Shazam to find out which song it is.";
    say(ui, words, 14.0, Regular, theme.text);
    ui.add_space(6.0);
    option(ui, cx, "songId", "Recognize songs", state.song_id);
    if state.song_id {
        let words = "Change the record when a different one is playing";
        option(ui, cx, "autoRecord", words, state.auto_record);
    }

    ui.add_space(20.0);
    say(ui, "Camera", 22.0, Bold, theme.text);
    let words = "Discord mirrors your own preview. Everyone else sees it the right way round, so only flip it if \
        they say it's backwards.";
    say(ui, words, 14.0, Regular, theme.text);
    ui.add_space(6.0);
    option(ui, cx, "flipCamera", "Flip the picture", state.flip_camera);
}
