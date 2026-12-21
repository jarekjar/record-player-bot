//! The window. Everything is drawn here with egui; only the Online tab ever opens a browser.

#![allow(clippy::too_many_arguments)] // drawing takes a lot of them

mod art;
mod deck;
mod platter;
mod records;
mod settings;
mod sites;
mod stage;
mod theme;
mod widgets;

use crate::app::{App, Audio, Source, State};
use crate::discord::Status;
use crate::online;
use crate::storage;
use anyhow::Result;
use art::Art;
use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew, wgpu};
use egui::{Align2, Color32, CursorIcon, Id, Rect, Sense, Stroke, Ui, WidgetInfo, pos2, vec2};
use parking_lot::Mutex;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::future::Future;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;
use theme::{Theme, Tint, fade};
use widgets::*;

const HEADER: f32 = 60.0;
const DECK: f32 = 246.0;

type Channel<T> = (Sender<T>, Receiver<T>);
type Job = Box<dyn FnOnce(&App) -> Result<()> + Send>;

/// What every part of the window needs.
pub struct Cx {
    pub app: Arc<App>,
    pub ctx: egui::Context,
    pub rt: tokio::runtime::Handle,
    pub state: Arc<State>,
    pub theme: Theme,
    pub art: Art,
    /// Seconds since the window opened, and since the last frame.
    pub now: f64,
    pub dt: f32,
    pub view: Source,
    jobs: Sender<Job>,
    answers: Sender<Result<()>>,
    poke: Sender<()>,
    /// A site to open, once this frame has been drawn.
    pub go: Option<String>,
}

impl Cx {
    /// Runs a quick change away from the window's thread, in order. Some still wait for audio drivers.
    pub fn later(&self, job: impl FnOnce(&App) -> Result<()> + Send + 'static) {
        let _ = self.jobs.send(Box::new(job));
    }

    pub fn audio(&self, change: Audio) {
        self.later(move |app| app.set_audio(change));
    }

    /// Runs something that takes a while, and shows what went wrong if it fails.
    pub fn act<F>(&self, job: impl FnOnce(Arc<App>) -> F)
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        let (work, answers, poke) = (job(self.app.clone()), self.answers.clone(), self.poke.clone());
        self.rt.spawn(async move {
            let _ = answers.send(work.await);
            let _ = poke.send(());
        });
    }
}

/// A control that answers instantly, and tells the rest of the app at most every 60 ms.
#[derive(Default)]
pub struct Live<T> {
    local: Option<(T, f64)>,
    sent: f64,
    waiting: bool,
}

impl<T: Clone> Live<T> {
    /// What to show: what was set here, until the app has caught up.
    pub fn get(&mut self, cx: &Cx, current: &T) -> T {
        if self.local.as_ref().is_some_and(|(_, at)| !self.waiting && cx.now - at > 1.5) {
            self.local = None;
        }
        self.local.as_ref().map_or(current, |(v, _)| v).clone()
    }

    pub fn set(&mut self, cx: &Cx, value: T) {
        self.local = Some((value, cx.now));
        self.waiting = true;
    }

    pub fn send(&mut self, cx: &Cx, change: impl FnOnce(T) -> Audio) {
        let Some((value, _)) = self.local.as_ref().filter(|_| self.waiting) else { return };
        if cx.now - self.sent < 0.06 {
            return cx.ctx.request_repaint_after(Duration::from_millis(60));
        }
        cx.audio(change(value.clone()));
        (self.sent, self.waiting) = (cx.now, false);
    }
}

struct Window {
    cx: Cx,
    latest: Arc<Mutex<Arc<State>>>,
    results: Receiver<Result<()>>,
    /// A message at the bottom, and whether it's bad news.
    toast: Option<(String, bool)>,
    hwnd: isize,
    tint: Tint,
    want_tint: Tint,
    /// The cover the colours come from.
    tinted: Option<String>,
    tints: Channel<(String, Tint)>,
    painted: Option<Tint>,
    joining: bool,
    joined: Channel<()>,
    platter: platter::Platter,
    records: records::Crate,
    deck: deck::Deck,
    sites: sites::Sites,
    settings: settings::Settings,
}

/// Opens the window, and returns when it's closed.
pub fn run(app: Arc<App>, rt: tokio::runtime::Handle) -> eframe::Result {
    let icon = image::load_from_memory(include_bytes!("../../icons/icon.ico")).map(|i| i.into_rgba8());
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Record Player")
        .with_inner_size([1600.0, 1100.0])
        .with_min_inner_size([1180.0, 760.0]);
    if let Ok(i) = icon {
        let (width, height) = i.dimensions();
        viewport = viewport.with_icon(egui::IconData { rgba: i.into_raw(), width, height });
    }
    // Only DirectX, which every copy of Windows has. Starting the others too costs memory.
    let mut gpu = WgpuSetupCreateNew::without_display_handle();
    gpu.instance_descriptor.backends = wgpu::Backends::DX12;
    let describe = gpu.device_descriptor.clone();
    gpu.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..describe(adapter)
    });
    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        renderer: eframe::Renderer::Wgpu,
        persist_window: false,
        wgpu_options: WgpuConfiguration {
            // Menus have to show on top of the music site, which is a window of its own.
            present_above_child_windows: true,
            wgpu_setup: WgpuSetup::CreateNew(gpu),
            ..Default::default()
        },
        ..Default::default()
    };
    eframe::run_native("Record Player", options, Box::new(|cc| Ok(Box::new(Window::new(cc, app, rt)?))))
}

/// Matches the title bar to the window, and what's behind the corners of menus over a music site.
fn dark_title(hwnd: isize) {
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::Graphics::Gdi::{CreateSolidBrush, InvalidateRect};
    use windows::Win32::UI::WindowsAndMessaging::{GCLP_HBRBACKGROUND, SetClassLongPtrW};
    // SAFETY: the brush lasts as long as the window.
    unsafe {
        let brush = CreateSolidBrush(COLORREF(0x0011_0d0b));
        SetClassLongPtrW(HWND(hwnd as _), GCLP_HBRBACKGROUND, brush.0 as isize);
        let _ = InvalidateRect(Some(HWND(hwnd as _)), None, true);
    }
    use windows::Win32::Graphics::Dwm::{
        DWMWA_CAPTION_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
    };
    for (key, value) in [(DWMWA_USE_IMMERSIVE_DARK_MODE, 1u32), (DWMWA_CAPTION_COLOR, 0x0011_0d0b)] {
        // SAFETY: the value is a u32, as both attributes expect, and outlives the call.
        let _ = unsafe { DwmSetWindowAttribute(HWND(hwnd as _), key, (&raw const value).cast(), 4) };
    }
}

impl Window {
    fn new(cc: &eframe::CreationContext, app: Arc<App>, rt: tokio::runtime::Handle) -> Result<Self> {
        let ctx = cc.egui_ctx.clone();
        ctx.set_theme(egui::Theme::Dark);
        theme::install_fonts(&ctx);
        let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
            _ => 0,
        };
        dark_title(hwnd);

        let (jobs, work) = channel::<Job>();
        let (answers, results) = channel();
        let (poke, poked) = channel();
        let latest = Arc::new(Mutex::new(Arc::new(State::default())));
        {
            let (app, answers, poke) = (app.clone(), answers.clone(), poke.clone());
            std::thread::Builder::new().name("changes".into()).spawn(move || {
                for job in work {
                    if let Err(e) = job(&app) {
                        let _ = answers.send(Err(e));
                    }
                    let _ = poke.send(());
                }
            })?;
        }
        {
            // Reading the state can wait for an audio driver, so it never happens on the window's thread.
            let (app, latest, ctx) = (app.clone(), latest.clone(), ctx.clone());
            std::thread::Builder::new().name("state".into()).spawn(move || {
                loop {
                    let next = app.state();
                    if **latest.lock() != next {
                        *latest.lock() = Arc::new(next);
                        ctx.request_repaint();
                    }
                    match poked.recv_timeout(Duration::from_millis(500)) {
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                        _ => while poked.try_recv().is_ok() {},
                    }
                }
            })?;
        }
        let tint = Tint::default();
        let art = Art::new(ctx.clone(), rt.clone())?;
        let gpu = cc.wgpu_render_state.clone();
        let cx = Cx {
            app,
            ctx,
            rt,
            state: Arc::default(),
            theme: Theme::new(tint),
            art,
            now: 0.0,
            dt: 0.0,
            view: Source::Deck,
            jobs,
            answers,
            poke,
            go: None,
        };
        Ok(Self {
            latest,
            results,
            toast: None,
            hwnd,
            tint,
            want_tint: tint,
            tinted: None,
            tints: channel(),
            painted: None,
            joining: false,
            joined: channel(),
            platter: platter::Platter::new(gpu),
            records: records::Crate::new(),
            deck: deck::Deck::default(),
            sites: sites::Sites::default(),
            settings: settings::Settings::default(),
            cx,
        })
    }

    /// The colours follow the cover of whatever is on.
    fn retint(&mut self) -> bool {
        let s = &self.cx.state;
        let cover = match s.source {
            Source::Online => s.song.as_ref().map(|s| s.art.clone()),
            Source::Deck => s.now.as_ref().map(|a| a.thumb.clone()),
        };
        let cover = cover.filter(|c| !c.is_empty());
        if cover != self.tinted {
            self.tinted = cover.clone();
            match cover {
                Some(address) => {
                    let (send, ctx) = (self.tints.0.clone(), self.cx.ctx.clone());
                    self.cx.rt.spawn(async move {
                        // A cover that can't be read keeps the colours as they are.
                        if let Ok(cover) = art::fetch(&address).await {
                            let _ = send.send((address, Tint::of(&cover)));
                            ctx.request_repaint();
                        }
                    });
                }
                None => self.want_tint = Tint::default(),
            }
        }
        for (address, tint) in self.tints.1.try_iter() {
            if self.tinted.as_ref() == Some(&address) {
                self.want_tint = tint;
            }
        }
        let fading = self.tint.follow(self.want_tint, self.cx.dt);
        if self.painted != Some(self.tint) {
            self.painted = Some(self.tint);
            self.cx.theme = Theme::new(self.tint);
            self.cx.theme.apply(&self.cx.ctx);
        }
        fading
    }

    fn header(&mut self, ui: &mut Ui, area: Rect) {
        let (state, theme) = (self.cx.state.clone(), self.cx.theme);
        let (bot, y, p) = (&state.bot, area.center().y, ui.painter().clone());
        let narrow = area.width() < 1400.0;
        let gap = if narrow { 12.0 } else { 20.0 };

        let name = text(&p, pos2(20.0, y), Align2::LEFT_CENTER, "Record Player", 18.0, Display, theme.text);
        let mut x = name.right() + gap;
        if !narrow {
            let by = pos2(name.right() + 8.0, y + 1.0);
            x = text(&p, by, Align2::LEFT_CENTER, "by Jared Nimbus", 14.0, Regular, theme.accent).right() + gap;
        }

        // The player or Online
        let tabs = [(state.player.words().name, Source::Deck), ("Online", Source::Online)];
        let widths = tabs.map(|(name, source)| {
            let dot = if state.source == source { 14.0 } else { 0.0 };
            layout(&p, name, 14.0, Medium, theme.text).size().x + 28.0 + dot
        });
        let pill = Rect::from_min_size(pos2(x, y - 18.0), vec2(widths[0] + widths[1] + 6.0, 36.0));
        p.rect_filled(pill, 18.0, theme.deck);
        x += 3.0;
        for ((name, source), width) in tabs.into_iter().zip(widths) {
            let rect = Rect::from_min_size(pos2(x, y - 15.0), vec2(width, 30.0));
            let r = ui.interact(rect, Id::unique(("view", name)), Sense::click());
            let on = self.cx.view == source;
            r.widget_info(|| WidgetInfo::selected(egui::Role::Button, true, on, name));
            if on {
                p.rect_filled(rect, 15.0, theme.raised);
            }
            let ink = if on || r.hovered() { theme.text } else { theme.soft };
            text(&p, pos2(x + 14.0, y), Align2::LEFT_CENTER, name, 14.0, Medium, ink);
            if state.source == source {
                p.circle_filled(pos2(rect.right() - 17.5, y), 3.5, theme.accent);
            }
            focus_ring(ui, &r, 15.0, &theme);
            if r.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                self.cx.view = source;
            }
            x += width;
        }
        x += 3.0 + gap;

        // Discord
        let (light, words) = match bot.status {
            Status::Online => (theme.green, "Discord settings"),
            Status::Connecting => (theme.soft, "Connecting to Discord…"),
            Status::Error => (theme.red, "Discord isn't connected"),
            Status::Offline => (theme.soft, "Discord isn't connected"),
        };
        let width = layout(&p, words, 14.0, Regular, theme.soft).size().x + 40.0;
        let rect = Rect::from_min_size(pos2(x, y - 16.0), vec2(width, 32.0));
        let r = press(ui, rect, Id::unique("discord settings"), "Discord settings", true);
        if r.hovered() {
            p.rect_filled(rect, 16.0, theme.raised);
        }
        let ink = if r.hovered() { theme.text } else { theme.soft };
        p.circle_filled(pos2(x + 14.0, y), 4.0, light);
        text(&p, pos2(x + 26.0, y), Align2::LEFT_CENTER, words, 14.0, Regular, ink);
        focus_ring(ui, &r, 16.0, &theme);
        let hint = bot.name.as_ref().map_or("Discord settings".into(), |n| format!("Discord settings for {n}"));
        if r.on_hover_text(hint).clicked() {
            self.settings.open = Some(settings::Page::Discord);
        }
        x = rect.right() + if narrow { 2.0 } else { 6.0 };

        // Everything else
        let width = if narrow { 42.0 } else { layout(&p, "Settings", 14.0, Regular, theme.soft).size().x + 50.0 };
        let rect = Rect::from_min_size(pos2(x, y - 16.0), vec2(width, 32.0));
        let r = press(ui, rect, Id::unique("settings button"), "Settings", true);
        if r.hovered() {
            p.rect_filled(rect, 16.0, theme.raised);
        }
        let ink = if r.hovered() { theme.text } else { theme.soft };
        icon(&p, Icon::Sliders, pos2(x + 21.0, y), 16.0, ink);
        if !narrow {
            text(&p, pos2(x + 38.0, y), Align2::LEFT_CENTER, "Settings", 14.0, Regular, ink);
        }
        focus_ring(ui, &r, 16.0, &theme);
        if r.on_hover_text("Song recognition and camera").clicked() {
            self.settings.open = Some(settings::Page::General);
        }
        x = rect.right() + if narrow { 2.0 } else { 6.0 };

        // Camera
        let words = if state.camera { "Camera on" } else { "Camera" };
        let weight = if state.camera { Bold } else { Regular };
        let width = if narrow { 42.0 } else { layout(&p, words, 14.0, weight, theme.soft).size().x + 50.0 };
        let rect = Rect::from_min_size(pos2(x, y - 16.0), vec2(width, 32.0));
        let r = press(ui, rect, Id::unique("camera"), words, true);
        let ink = match (state.camera, r.hovered()) {
            (true, _) => theme.on_accent,
            (false, true) => theme.text,
            (false, false) => theme.soft,
        };
        if state.camera || r.hovered() {
            p.rect_filled(rect, 16.0, if state.camera { theme.accent } else { theme.raised });
        }
        icon(&p, Icon::Camera, pos2(x + 21.0, y), 18.0, ink);
        if !narrow {
            text(&p, pos2(x + 38.0, y), Align2::LEFT_CENTER, words, 14.0, weight, ink);
        }
        focus_ring(ui, &r, 16.0, &theme);
        if r.on_hover_text("Show this window as a webcam").clicked() {
            let (on, hwnd) = (!state.camera, self.hwnd);
            match self.cx.app.set_camera(on.then_some(hwnd)) {
                Ok(()) if on => self.say(
                    "Camera is on. In Discord, choose OBS Virtual Camera as your camera. Don't minimize this window.",
                    false,
                ),
                Ok(()) => {}
                Err(e) => self.say(&e.to_string(), true),
            }
            let _ = self.cx.poke.send(());
        }

        if self.joined.1.try_iter().count() > 0 {
            self.joining = false;
        }
        let right = area.right() - 20.0;
        if bot.since.is_some() { self.on_air(ui, right, y) } else { self.go_live(ui, x + width + gap, right, y) }
    }

    fn on_air(&mut self, ui: &mut Ui, mut x: f32, y: f32) {
        let (state, theme, p) = (self.cx.state.clone(), self.cx.theme, ui.painter().clone());
        let bot = &state.bot;
        let stop = Button::new("Stop", Look::Stop).enabled(!self.joining);
        x -= stop.size(ui).x;
        if stop.show(ui, &theme, Id::unique("stop"), pos2(x, y - 18.0)).clicked() {
            self.busy(|app| async move {
                app.stop().await;
                Ok(())
            });
        }
        x -= 14.0 + toggle_width(ui, "Mute");
        let mute = toggle(ui, &theme, Id::unique("mute"), pos2(x, y), "Mute", bot.muted);
        if mute.on_hover_text("Silence the stream for a moment").clicked() {
            let muted = !bot.muted;
            self.cx.later(move |app| {
                app.set_muted(muted);
                Ok(())
            });
        }
        let time = clock(storage::now() - bot.since.unwrap_or_default());
        x = text(&p, pos2(x - 14.0, y), Align2::RIGHT_CENTER, &time, 14.0, Regular, theme.text).left() - 10.0;
        let channel = bot.live_channel.as_deref().unwrap_or_default();
        x = text(&p, pos2(x, y), Align2::RIGHT_CENTER, channel, 14.0, Bold, theme.text).left() - 10.0;
        let words = if bot.reconnecting { "Reconnecting" } else { "On air" };
        let width = layout(&p, words, 14.0, Bold, Color32::WHITE).size().x + 40.0;
        let badge = Rect::from_min_size(pos2(x - width, y - 15.0), vec2(width, 30.0));
        p.rect_filled(badge, 6.0, theme.red);
        let blink = 0.625 + 0.375 * (self.cx.now * std::f64::consts::TAU / 1.6).cos() as f32;
        p.circle_filled(pos2(badge.left() + 16.0, y), 4.0, fade(Color32::WHITE, blink));
        text(&p, pos2(badge.left() + 28.0, y), Align2::LEFT_CENTER, words, 14.0, Bold, Color32::WHITE);
        self.cx.ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn go_live(&mut self, ui: &mut Ui, left: f32, mut x: f32, y: f32) {
        let (state, theme) = (self.cx.state.clone(), self.cx.theme);
        let bot = &state.bot;
        let guild = bot.guilds.iter().find(|g| Some(&g.id) == state.guild_id.as_ref()).or(bot.guilds.first());
        let voice =
            guild.and_then(|g| g.voice.iter().find(|c| Some(&c.id) == state.voice_id.as_ref()).or(g.voice.first()));
        let ready = !self.joining && bot.status == Status::Online && voice.is_some();
        let go = Button::new(if self.joining { "Joining…" } else { "Go live" }, Look::Primary).enabled(ready);
        x -= go.size(ui).x;
        if go.show(ui, &theme, Id::unique("go live"), pos2(x, y - 18.0)).clicked()
            && let Some(id) = voice.map(|v| v.id.clone())
        {
            self.busy(|app| async move { app.go_live(&id).await });
        }
        let Some(guild) = guild else { return };
        let post = guild.text.iter().find(|c| Some(&c.id) == state.announce_id.as_ref());
        let cx = &self.cx;
        let pick = |voice: Option<String>, post: Option<String>, guild: String| {
            cx.later(move |app| app.set_channels(Some(guild), voice, post));
        };
        let width = ((x - left - 30.0) / 3.0).clamp(90.0, 190.0);
        let mut spot = || {
            x -= width + 10.0;
            Rect::from_min_size(pos2(x, y - 17.0), vec2(width, 34.0))
        };
        let (voice_id, post_id) = (voice.map(|v| v.id.clone()), post.map(|c| c.id.clone()));

        let mut names = vec!["Don't post records".to_owned()];
        names.extend(guild.text.iter().map(|c| format!("Post in #{}", c.name)));
        let shown = post.map_or(names[0].clone(), |c| format!("Post in #{}", c.name));
        if let Some(i) = select(ui, &theme, Id::unique("post"), spot(), "Post records in", &shown, &names) {
            let post = i.checked_sub(1).map(|i| guild.text[i].id.clone());
            pick(voice_id.clone(), post, guild.id.clone());
        }
        let name = |c: &crate::discord::Channel| match c.listeners {
            0 => c.name.clone(),
            n => format!("{} ({n} in here)", c.name),
        };
        let names: Vec<String> = guild.voice.iter().map(name).collect();
        let shown = voice.map_or("No voice channels".into(), name);
        if let Some(i) = select(ui, &theme, Id::unique("voice"), spot(), "Voice channel", &shown, &names) {
            pick(Some(guild.voice[i].id.clone()), post_id, guild.id.clone());
        }
        let names: Vec<String> = bot.guilds.iter().map(|g| g.name.clone()).collect();
        if let Some(i) = select(ui, &theme, Id::unique("server"), spot(), "Server", &guild.name, &names) {
            pick(None, None, bot.guilds[i].id.clone());
        }
    }

    /// Joining and leaving a channel, one at a time.
    fn busy<F>(&mut self, job: impl FnOnce(Arc<App>) -> F)
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        self.joining = true;
        let done = self.joined.0.clone();
        self.cx.act(|app| {
            let work = job(app);
            async move {
                let result = work.await;
                let _ = done.send(());
                result
            }
        });
    }

    fn say(&mut self, words: &str, bad: bool) {
        self.toast = Some((words.to_owned(), bad));
    }

    fn show_toast(&mut self, screen: Rect) {
        let Some((words, bad)) = &self.toast else { return };
        let theme = self.cx.theme;
        let low = if self.cx.view == Source::Online { 16.0 } else { DECK + 16.0 };
        let mut close = false;
        let area = egui::Area::new(Id::unique("toast")).order(egui::Order::Foreground);
        area.pivot(Align2::CENTER_BOTTOM).fixed_pos(pos2(screen.center().x, screen.bottom() - low)).show(
            &self.cx.ctx,
            |ui| {
                let words = paragraph(ui.painter(), words, 14.0, Regular, theme.text, 480.0, 1.4, 6);
                let size = words.size() + vec2(76.0, 24.0);
                let (rect, _) = ui.allocate_exact_size(size, Sense::click());
                shadow(ui.painter(), rect, 12.0, [0, 10], 30, 170);
                ui.painter().rect_filled(rect, 12.0, if *bad { theme.bad } else { theme.raised });
                ui.painter().galley(rect.min + vec2(18.0, 12.0), words, theme.text);
                let at = pos2(rect.right() - 26.0, rect.center().y);
                close = icon_button(ui, &theme, Id::unique("dismiss"), at, Icon::Close, 16.0, "Dismiss", true).clicked();
            },
        );
        if close {
            self.toast = None;
        }
    }
}

impl eframe::App for Window {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.cx.state = self.latest.lock().clone();
        (self.cx.now, self.cx.dt) = ui.input(|i| (i.time, i.stable_dt.min(0.1)));
        self.cx.art.player = self.cx.state.player;
        self.cx.art.tidy(self.cx.now);
        for result in self.results.try_iter() {
            self.toast = result.err().map(|e| (e.to_string(), true)).or(self.toast.take().filter(|t| !t.1));
        }
        let fading = self.retint();
        // The site is a window of its own and keeps the keyboard until someone takes it back.
        if self.cx.app.online.is_open() && ui.input(|i| i.pointer.any_pressed()) {
            online::blur();
        }

        let screen = ui.max_rect();
        let theme = self.cx.theme;
        ui.painter().rect_filled(screen, 0.0, theme.bg);
        let [top, rest] = split(screen, HEADER);
        let [middle, bottom] = split(rest, rest.height() - DECK);
        let mut moving = fading;
        match self.cx.view {
            Source::Deck => {
                let side = (screen.width() * 0.33).clamp(360.0, 560.0);
                let x = middle.right() - side;
                let left = Rect::from_min_max(middle.min, pos2(x, middle.bottom()));
                let right = Rect::from_min_max(pos2(x, middle.top()), middle.max);
                moving |= self.platter.show(ui, &mut self.cx, left);
                if let Some(find) = self.platter.look_for.take() {
                    self.records.search_for(find);
                }
                ui.painter().vline(x, middle.y_range(), Stroke::new(1.0, theme.line));
                self.records.show(ui, &mut self.cx, right);
            }
            Source::Online => self.sites.show(ui, &mut self.cx, middle),
        }
        self.header(ui, top);
        moving |= self.deck.show(ui, &mut self.cx, bottom);
        self.show_toast(screen);
        self.settings.show(&self.cx);

        if let Some(address) = self.cx.go.take() {
            let opened = online::open(&self.cx.app, &self.cx.ctx, frame.embedded_views(), &address);
            if let Err(e) = opened {
                self.say(&e.to_string(), true);
            }
            self.sites.opened();
            self.cx.ctx.request_repaint();
        }
        if moving {
            self.cx.ctx.request_repaint_after(Duration::from_millis(15));
        }
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let scale = ctx.pixels_per_point();
        let pixels = |r: &Rect| [r.left(), r.top(), r.right(), r.bottom()].map(|v| (v * scale).round() as i32);
        let site = output.platform_output.embedded_views.iter().find(|v| v.id == sites::spot());
        online::place(site.map(|v| (pixels(&v.rect), v.egui_input_areas.iter().map(pixels).collect())));
    }

    fn on_exit(&mut self) {
        online::close();
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        wgpu_clear()
    }
}

/// Clear, so the site shows through where the app leaves room for it.
fn wgpu_clear() -> [f32; 4] {
    let wgpu::Color { r, g, b, a } = wgpu::Color::TRANSPARENT;
    [r as f32, g as f32, b as f32, a as f32]
}

/// Cuts a rectangle in two, this far from its top.
pub fn split(r: Rect, y: f32) -> [Rect; 2] {
    let y = r.top() + y;
    [Rect::from_min_max(r.min, pos2(r.right(), y)), Rect::from_min_max(pos2(r.left(), y), r.max)]
}
