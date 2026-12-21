//! Finding records, and the ones that were played before.

use super::art::{Cover, round_photo};
use super::platter::tracks;
use super::sites::{scroll, space};
use super::widgets::*;
use super::{Channel, Cx, split};
use crate::catalog::{self, Album, Artist};
use crate::storage::Entry;
use anyhow::Result;
use egui::{Align2, Color32, CursorIcon, Id, Rect, Sense, Stroke, Ui, UiBuilder, WidgetInfo, pos2, vec2};
use std::sync::Arc;
use std::sync::mpsc::channel;
use std::time::Duration;

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Find,
    Mine,
}

#[derive(Clone, Copy, Default, PartialEq)]
enum Sort {
    #[default]
    Last,
    Plays,
    Artist,
}

const SORTS: [(&str, Sort); 3] =
    [("Last played", Sort::Last), ("Most played", Sort::Plays), ("Artist", Sort::Artist)];

/// What the list is showing. Each page remembers the one before it.
#[derive(Clone)]
enum Page {
    List,
    Artist { artist: Artist, albums: Option<Arc<Vec<Album>>> },
    Album { album: Box<Album>, from: Box<Page> },
}

type Found = (Vec<Artist>, Vec<Album>);

enum Answer {
    Found(u64, Result<Found>),
    Artist(String, Result<Vec<Album>>),
    Album(Box<Album>),
    PutOn,
}

enum Click {
    Open(Album),
    PutOn(Album),
    Remove(String),
    Artist(Artist),
    Manual,
    Back,
}

pub struct Crate {
    tab: Tab,
    query: String,
    filter: String,
    sort: Sort,
    found: Option<Arc<Found>>,
    mine: Arc<Vec<Entry>>,
    /// The record on the platter when `mine` was read.
    read_for: Option<Option<String>>,
    /// When to search for what's typed.
    search_at: Option<f64>,
    search: u64,
    busy: bool,
    putting: bool,
    problem: Option<String>,
    page: Page,
    /// Where the list was scrolled to, and where to scroll next.
    offset: f32,
    list_offset: f32,
    jump: Option<f32>,
    /// The record to remove if the button is pressed again.
    asking: Option<String>,
    focus: bool,
    answers: Channel<Answer>,
}

impl Crate {
    pub fn new() -> Self {
        Self {
            tab: Tab::Find,
            query: String::new(),
            filter: String::new(),
            sort: Sort::Last,
            found: None,
            mine: Arc::default(),
            read_for: None,
            search_at: None,
            search: 0,
            busy: false,
            putting: false,
            problem: None,
            page: Page::List,
            offset: 0.0,
            list_offset: 0.0,
            jump: None,
            asking: None,
            focus: true,
            answers: channel(),
        }
    }

    /// Starts a search from elsewhere in the app.
    pub fn search_for(&mut self, words: String) {
        (self.tab, self.query) = (Tab::Find, words);
        self.search_at = Some(0.0);
        self.back_to_list();
    }

    fn back_to_list(&mut self) {
        (self.page, self.problem, self.jump, self.asking) = (Page::List, None, Some(0.0), None);
    }

    fn open(&mut self, page: Page) {
        if matches!(self.page, Page::List) {
            self.list_offset = self.offset;
        }
        (self.page, self.problem, self.jump, self.asking) = (page, None, Some(0.0), None);
    }

    fn ask<F>(&self, cx: &Cx, work: F)
    where
        F: Future<Output = Answer> + Send + 'static,
    {
        let (send, ctx) = (self.answers.0.clone(), cx.ctx.clone());
        cx.rt.spawn(async move {
            let _ = send.send(work.await);
            ctx.request_repaint();
        });
    }

    fn listen(&mut self) {
        while let Ok(answer) = self.answers.1.try_recv() {
            match answer {
                Answer::Found(n, _) if n != self.search => {}
                Answer::Found(_, result) => {
                    self.busy = false;
                    match result {
                        Ok(found) => (self.found, self.problem) = (Some(Arc::new(found)), None),
                        Err(e) => {
                            let words = format!("Search didn't work. Check your internet connection. ({e})");
                            self.problem = Some(words);
                        }
                    }
                }
                Answer::Artist(id, result) => {
                    if let Page::Artist { artist, albums } = &mut self.page
                        && artist.id == id
                    {
                        match result {
                            Ok(found) => *albums = Some(Arc::new(found)),
                            Err(e) => self.problem = Some(format!("Couldn't load this artist. ({e})")),
                        }
                    }
                }
                Answer::Album(detail) => {
                    if let Page::Album { album, .. } = &mut self.page
                        && album.id == detail.id
                    {
                        *album = detail;
                    }
                }
                Answer::PutOn => (self.putting, self.read_for) = (false, None),
            }
        }
    }

    fn look_up(&mut self, cx: &Cx) {
        let Some(at) = self.search_at else { return };
        if cx.now < at {
            return cx.ctx.request_repaint_after(Duration::from_secs_f64(at - cx.now));
        }
        (self.search_at, self.problem) = (None, None);
        self.search += 1;
        let words = self.query.trim().to_owned();
        self.busy = words.chars().count() > 1;
        if !self.busy {
            self.found = None;
            return;
        }
        let (app, n) = (cx.app.clone(), self.search);
        self.ask(cx, async move { Answer::Found(n, app.search(&words).await) });
    }

    pub fn show(&mut self, ui: &mut Ui, cx: &mut Cx, area: Rect) {
        let theme = cx.theme;
        self.listen();
        self.look_up(cx);
        let now = cx.state.now.as_ref().map(|a| a.id.clone());
        if self.read_for.as_ref() != Some(&now) {
            // Changes whenever a record goes on, from here or from chat.
            self.mine = Arc::new(cx.app.records());
            self.read_for = Some(now.clone());
        }

        let [top, list] = split(area, 110.0);
        let mut x = top.left() + 20.0;
        for (tab, name) in [(Tab::Find, "Find a record"), (Tab::Mine, "My records")] {
            let on = self.tab == tab;
            let words = text(ui.painter(), pos2(x, top.top() + 21.0), Align2::LEFT_CENTER, name, 16.0, Bold, theme.bg);
            let mut width = words.width();
            if tab == Tab::Mine && !self.mine.is_empty() {
                let (at, count) = (pos2(words.right() + 5.0, top.top() + 22.0), self.mine.len().to_string());
                width += 5.0 + text(ui.painter(), at, Align2::LEFT_CENTER, &count, 12.0, Bold, theme.soft).width();
            }
            let rect = Rect::from_min_size(pos2(x, top.top() + 2.0), vec2(width, 40.0));
            let r = ui.interact(rect, Id::unique(("records tab", name)), Sense::click());
            r.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, on, name));
            let ink = if on || r.hovered() { theme.text } else { theme.soft };
            text(ui.painter(), pos2(x, top.top() + 21.0), Align2::LEFT_CENTER, name, 16.0, Bold, ink);
            if on {
                ui.painter().hline(rect.x_range(), rect.bottom() - 1.0, Stroke::new(2.0, theme.accent));
            }
            focus_ring(ui, &r, 4.0, &theme);
            if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                (self.tab, self.focus) = (tab, true);
                self.back_to_list();
            }
            x += width + 22.0;
        }

        let mut bar = Rect::from_min_max(pos2(top.left() + 20.0, top.top() + 54.0), top.max - vec2(20.0, 14.0));
        if self.tab == Tab::Mine {
            let rect = Rect::from_min_max(pos2(bar.right() - 114.0, bar.top()), bar.max);
            bar.set_right(rect.left() - 8.0);
            let names = SORTS.map(|s| s.0.to_owned());
            let shown = SORTS.iter().find(|s| s.1 == self.sort).map_or("", |s| s.0);
            if let Some(i) = select(ui, &theme, Id::unique("sort"), rect, "Sort by", shown, &names) {
                self.sort = SORTS[i].1;
            }
        }
        let (id, words, hint) = match self.tab {
            Tab::Find => ("query", &mut self.query, "Artist or album"),
            Tab::Mine => ("filter", &mut self.filter, "Filter my records"),
        };
        let typed = search_box(ui, &theme, Id::unique(id), bar, words, hint);
        if std::mem::take(&mut self.focus) {
            typed.request_focus();
        }
        if typed.changed() {
            if self.tab == Tab::Find {
                self.search_at = Some(cx.now + 0.35);
                self.busy = true;
            }
            self.back_to_list();
        }

        let jump = self.jump.take();
        let mut click = None;
        let (_, offset) = scroll(ui, "records", list, jump, |ui| {
            egui::Frame::new().inner_margin(egui::Margin { left: 20, right: 20, top: 4, bottom: 20 }).show(ui, |ui| {
                self.contents(ui, cx, now.as_deref(), &mut click);
            });
        });
        self.offset = offset;
        if let Some(click) = click {
            self.clicked(cx, click);
        }
    }

    fn clicked(&mut self, cx: &Cx, click: Click) {
        match click {
            Click::Open(album) => {
                let (app, id) = (cx.app.clone(), album.id.clone());
                let blank = album.clone();
                self.open(Page::Album { album: Box::new(album), from: Box::new(self.page.clone()) });
                // A missing tracklist isn't worth an error; the record can still go on.
                self.ask(cx, async move { Answer::Album(Box::new(app.album(&id).await.unwrap_or(blank))) });
            }
            Click::Artist(artist) => {
                let id = artist.id.clone();
                self.open(Page::Artist { artist, albums: None });
                self.ask(cx, async move {
                    let albums = catalog::artist_albums(&id).await;
                    Answer::Artist(id, albums)
                });
            }
            Click::PutOn(album) => {
                self.putting = true;
                let done = self.answers.0.clone();
                cx.act(|app| async move {
                    let result = match app.album(&album.id).await {
                        Ok(whole) => app.put_on(whole).await,
                        Err(e) => Err(e),
                    };
                    let _ = done.send(Answer::PutOn);
                    result
                });
            }
            Click::Remove(id) => {
                if let Page::Album { from, .. } = &self.page {
                    self.page = *from.clone();
                }
                self.asking = None;
                let done = self.answers.0.clone();
                cx.act(|app| async move {
                    let result = app.remove_record(&id).await;
                    let _ = done.send(Answer::PutOn);
                    result
                });
            }
            Click::Manual => {
                let words = self.query.clone();
                cx.act(|app| async move { app.put_on_manual(&words).await });
            }
            Click::Back => {
                self.problem = None;
                self.page = match &self.page {
                    Page::Album { from, .. } => *from.clone(),
                    _ => Page::List,
                };
                self.jump = Some(if matches!(self.page, Page::List) { self.list_offset } else { 0.0 });
            }
        }
        cx.ctx.request_repaint();
    }

    fn contents(&mut self, ui: &mut Ui, cx: &mut Cx, now: Option<&str>, click: &mut Option<Click>) {
        let theme = cx.theme;
        if let Some(problem) = &self.problem {
            words(ui, problem, 13.0, theme.problem, 400.0);
        }
        if !matches!(self.page, Page::List) {
            let row = space(ui, 32.0);
            let rect = Rect::from_min_size(row.min, vec2(64.0, 22.0));
            let r = press(ui, rect, Id::unique("back"), "Back", true);
            let ink = if r.hovered() { theme.text } else { theme.soft };
            icon(ui.painter(), Icon::Back, pos2(rect.left() + 4.0, rect.center().y), 16.0, ink);
            text(ui.painter(), pos2(rect.left() + 16.0, rect.center().y), Align2::LEFT_CENTER, "Back", 14.0, Regular, ink);
            focus_ring(ui, &r, 6.0, &theme);
            if r.clicked() {
                *click = Some(Click::Back);
            }
        }
        match self.page.clone() {
            Page::List if self.tab == Tab::Mine => self.my_records(ui, cx, now, click),
            Page::List => self.results(ui, cx, now, click),
            Page::Artist { artist, albums } => {
                let row = space(ui, 104.0);
                let photo = cx.art.get(&artist.photo, 84.0);
                round_photo(ui.painter(), &theme, row.min + vec2(42.0, 42.0), 42.0, photo, &artist.name);
                let name = paragraph(ui.painter(), &artist.name, 24.0, Display, theme.text, row.width() - 100.0, 1.1, 3);
                ui.painter().galley(pos2(row.left() + 100.0, row.top() + 42.0 - name.size().y / 2.0), name, theme.text);
                match albums {
                    Some(albums) => self.grid(ui, cx, &albums, now, |_| None, false, click),
                    None if self.problem.is_none() => words(ui, "Loading records…", 14.0, theme.soft, 280.0),
                    None => {}
                }
            }
            Page::Album { album, .. } => self.detail(ui, cx, &album, now, click),
        }
    }

    fn my_records(&mut self, ui: &mut Ui, cx: &mut Cx, now: Option<&str>, click: &mut Option<Click>) {
        let wanted = self.filter.trim().to_lowercase();
        let mine = self.mine.clone();
        let mut shown: Vec<&Entry> = mine
            .iter()
            .filter(|r| format!("{} {}", r.album.artist, r.album.title).to_lowercase().contains(&wanted))
            .collect();
        match self.sort {
            Sort::Last => shown.sort_by(|a, b| b.last.total_cmp(&a.last)),
            Sort::Plays => shown.sort_by(|a, b| b.plays.cmp(&a.plays).then(b.last.total_cmp(&a.last))),
            Sort::Artist => shown.sort_by_key(|r| (r.album.artist.to_lowercase(), r.album.title.to_lowercase())),
        }
        if shown.is_empty() {
            let empty = "Every record you put on is saved here, ready to pick again.";
            let hint = if mine.is_empty() { empty } else { "No records match that filter." };
            return words(ui, hint, 14.0, cx.theme.soft, 280.0);
        }
        let albums: Vec<Album> = shown.iter().map(|r| r.album.clone()).collect();
        let plays = |i: usize| {
            Some(match shown[i].plays {
                1 => "Played once".to_owned(),
                n => format!("Played {n} times"),
            })
        };
        self.grid(ui, cx, &albums, now, plays, true, click);
    }

    fn results(&mut self, ui: &mut Ui, cx: &mut Cx, now: Option<&str>, click: &mut Option<Click>) {
        let theme = cx.theme;
        let Some(found) = self.found.clone() else {
            if self.problem.is_none() {
                let hint = "Search for an artist or album, then pick the right record.";
                let hint = if self.busy { "Flipping through the bins…" } else { hint };
                words(ui, hint, 14.0, theme.soft, 280.0);
            }
            return;
        };
        if self.busy {
            ui.multiply_opacity(0.55);
        }
        let (artists, albums) = &*found;
        if !artists.is_empty() {
            let row = space(ui, 134.0);
            ui.scope_builder(UiBuilder::new().max_rect(row).id_salt("artists"), |ui| {
                let area = egui::ScrollArea::horizontal()
                    .id_salt("artists")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .auto_shrink([false, false]);
                area.show(ui, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        for artist in artists {
                            let (rect, r) = ui.allocate_exact_size(vec2(72.0, 116.0), Sense::click());
                            r.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &artist.name));
                            let center = pos2(rect.center().x, rect.top() + 40.0);
                            let photo = cx.art.get(&artist.photo, 72.0);
                            round_photo(ui.painter(), &theme, center, 36.0, photo, &artist.name);
                            if r.hovered() || r.has_focus() {
                                ui.painter().circle_stroke(center, 38.5, Stroke::new(2.0, theme.accent));
                            }
                            let name = paragraph(ui.painter(), &artist.name, 13.0, Regular, theme.text, 72.0, 1.25, 2);
                            let mut y = rect.top() + 82.0;
                            for placed in &name.rows {
                                let line = placed.row.text();
                                let at = pos2(center.x, y);
                                text(ui.painter(), at, Align2::CENTER_TOP, line.trim(), 13.0, Regular, theme.text);
                                y += 16.0;
                            }
                            if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                                *click = Some(Click::Artist(artist.clone()));
                            }
                        }
                    });
                });
            });
        }
        self.grid(ui, cx, albums, now, |_| None, false, click);

        space(ui, 28.0);
        let start = if albums.is_empty() { "No records found." } else { "Not here?" };
        let hint = format!("{start} Type it as Artist - Album to play it without artwork.");
        words(ui, &hint, 14.0, theme.soft, ui.available_width());
        let label = format!("Put on “{}”", self.query.trim());
        let b = Button::new(&label, Look::Quiet);
        let row = space(ui, 46.0);
        let rect = Rect::from_min_size(row.min + vec2(0.0, 10.0), vec2(b.size(ui).x.min(row.width()), 36.0));
        if b.show_in(ui, &theme, Id::unique("manual"), rect).clicked() {
            *click = Some(Click::Manual);
        }
    }

    fn detail(&mut self, ui: &mut Ui, cx: &mut Cx, album: &Album, now: Option<&str>, click: &mut Option<Click>) {
        let theme = cx.theme;
        let width = ui.available_width().min(380.0);
        let row = space(ui, width / 1.36 + 18.0);
        let address = if album.art.is_empty() { &album.thumb } else { &album.art };
        let cover = Cover { address, title: &album.title, artist: &album.artist, peek: 0.25 };
        cx.art.sleeve(ui.painter(), &theme, Rect::from_min_size(row.min, vec2(width, width / 1.36)), &cover, 0.0);
        let title = paragraph(ui.painter(), &album.title, 24.0, Display, theme.text, row.width(), 1.1, 4);
        let row = space(ui, title.size().y + 4.0);
        ui.painter().galley(row.min, title, theme.text);
        words(ui, &album.artist, 16.0, theme.soft, row.width());
        let about: Vec<String> = [
            Some(album.year.clone()),
            album.track_count.map(|n| if n == 1 { "1 track".into() } else { format!("{n} tracks") }),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
        words(ui, &about.join(", "), 12.0, theme.soft, row.width());

        let row = space(ui, 54.0);
        let on = Some(album.id.as_str()) == now;
        let names = cx.state.player.words();
        let put = Button::new(if on { names.on } else { names.put }, Look::Primary);
        let next = row.left() + put.size(ui).x + 8.0;
        let put = put.enabled(!on && !self.putting);
        if put.show(ui, &theme, Id::unique("put on"), row.min + vec2(0.0, 8.0)).clicked() {
            *click = Some(Click::PutOn(album.clone()));
        }
        if self.mine.iter().any(|r| r.album.id == album.id) {
            let remove = Button::new("Remove from my records", Look::Quiet);
            if remove.show(ui, &theme, Id::unique("remove"), pos2(next, row.top() + 8.0)).clicked() {
                *click = Some(Click::Remove(album.id.clone()));
            }
        }
        space(ui, 14.0);
        tracks(ui, cx, album, None, false);
    }

    fn grid(
        &mut self, ui: &mut Ui, cx: &mut Cx, albums: &[Album], now: Option<&str>, note: impl Fn(usize) -> Option<String>,
        mine: bool, click: &mut Option<Click>,
    ) {
        const GAP: f32 = 16.0;
        let theme = cx.theme;
        let width = ui.available_width();
        let columns = ((width + GAP) / (132.0 + GAP)).floor().max(1.0);
        let cell = (width - GAP * (columns - 1.0)) / columns;
        let side = cell / 1.22;
        let height = side + if mine { 69.0 } else { 50.0 };
        let mut asking_seen = false;
        for (first, row) in albums.chunks(columns as usize).enumerate() {
            let area = space(ui, height + 18.0);
            if !ui.is_rect_visible(area) {
                continue;
            }
            for (i, album) in row.iter().enumerate() {
                let at = pos2(area.left() + i as f32 * (cell + GAP), area.top());
                let rect = Rect::from_min_size(at, vec2(cell, height));
                let id = Id::unique(("record", mine, &album.id));
                let open = ui.interact(rect, id, Sense::click()).on_hover_cursor(CursorIcon::PointingHand);
                open.widget_info(|| WidgetInfo::labeled(egui::Role::Button, true, &album.title));
                let over = ui.rect_contains_pointer(rect);
                let playing = Some(album.id.as_str()) == now;
                let out = ui.ctx().animate_bool_with_time(id, over || playing || open.has_focus(), 0.25);
                let sleeve = Rect::from_min_size(at, vec2(cell, side));
                let cover = Cover { address: &album.thumb, title: &album.title, artist: &album.artist, peek: 0.18 };
                let p = ui.painter().clone();
                cx.art.sleeve(&p, &theme, sleeve, &cover, out);
                let mut y = sleeve.bottom() + 19.0;
                line(&p, pos2(at.x, y), &album.title, 14.0, Bold, if playing { theme.accent } else { theme.text }, cell);
                y += 19.0;
                let artist = if album.artist.is_empty() { "Unknown artist" } else { &album.artist };
                line(&p, pos2(at.x, y), artist, 14.0, Regular, theme.soft, cell);
                if let Some(note) = note(first * columns as usize + i) {
                    line(&p, pos2(at.x, y + 18.0), &note, 12.0, Regular, theme.soft, cell);
                }
                focus_ring(ui, &open, 4.0, &theme);

                let play_id = id.with("play");
                let play = ui.memory(|m| m.has_focus(play_id));
                if !playing && (over || play) {
                    let c = pos2(at.x + 27.0, sleeve.bottom() - 27.0);
                    let spot = Rect::from_center_size(c, vec2(38.0, 38.0));
                    let r = press(ui, spot, play_id, &format!("Put on {}", album.title), true);
                    shadow(&p, spot, 19.0, [0, 4], 12, 150);
                    p.circle_filled(c, if r.hovered() { 21.0 } else { 19.0 }, theme.accent);
                    icon(&p, Icon::Play, c, 20.0, theme.on_accent);
                    if r.on_hover_text(cx.state.player.words().put).clicked() {
                        *click = Some(Click::PutOn(album.clone()));
                    }
                }
                let sure = self.asking.as_ref() == Some(&album.id);
                if mine && (over || sure) {
                    asking_seen |= sure;
                    let size = vec2(if sure { 72.0 } else { 30.0 }, 30.0);
                    let corner = pos2(at.x + cell - 6.0 - size.x, at.y + 6.0);
                    let spot = Rect::from_min_size(corner, size);
                    let label = format!("Remove {} from my records", album.title);
                    let r = press(ui, spot, id.with("remove"), &label, true);
                    let dark = Color32::from_rgba_unmultiplied(11, 11, 13, 217);
                    p.rect_filled(spot, 15.0, if sure || r.hovered() { theme.red } else { dark });
                    if sure {
                        text(&p, spot.center(), Align2::CENTER_CENTER, "Remove?", 12.0, Bold, Color32::WHITE);
                    } else {
                        icon(&p, Icon::Trash, spot.center(), 16.0, Color32::WHITE);
                    }
                    if r.clicked() {
                        if sure {
                            *click = Some(Click::Remove(album.id.clone()));
                        } else {
                            self.asking = Some(album.id.clone());
                            asking_seen = true;
                        }
                    } else if sure && ui.input(|i| i.pointer.any_pressed()) && !r.is_pointer_button_down_on() {
                        self.asking = None;
                    }
                    r.on_hover_text("Remove from my records");
                }
                if open.clicked() && click.is_none() {
                    *click = Some(Click::Open(album.clone()));
                }
            }
        }
        if mine && !asking_seen {
            self.asking = None;
        }
    }
}

fn words(ui: &mut Ui, words: &str, size: f32, color: Color32, width: f32) {
    let g = paragraph(ui.painter(), words, size, Regular, color, width.min(ui.available_width()), 1.4, 6);
    let row = space(ui, g.size().y + 8.0);
    ui.painter().galley(row.min + vec2(0.0, 4.0), g, color);
}
