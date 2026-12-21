//! Music sites inside the app, playing into a virtual audio cable instead of the speakers.
//! This is the only part that needs a browser, so it's loaded for a site and closed after it.

use anyhow::{Context, Result};
use parking_lot::Mutex;
use regex::Regex;
use raw_window_handle::HasWindowHandle;
use serde::Deserialize;
use serde_json::json;
use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};
use url::Url;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_ALLOW, ICoreWebView2_13,
    ICoreWebView2Profile4,
};
use webview2_com::SetPermissionStateCompletedHandler;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, SetWindowRgn};
use windows::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows::Win32::UI::WindowsAndMessaging::{KillTimer, SetTimer};
use windows::core::{HSTRING, Interface};
use wry::dpi::{PhysicalPosition, PhysicalSize};
use wry::{NewWindowResponse, Rect, WebContext, WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

/// How long a site may sit silent and out of sight before the browser is closed. Longer than the gap between songs.
const IDLE: Duration = Duration::from_secs(15);

/// Sends everything the page plays to the cable. Browsers only name audio outputs to pages
/// that may use the microphone, so the app grants that and this script takes it away again.
const ROUTE: &str = r#"(() => {
  if (window.__recordPlayer) return;
  const state = (window.__recordPlayer = { last: null });
  const name = __CABLE__;
  const devices = navigator.mediaDevices;
  if (devices) {
    const refuse = () => Promise.reject(new DOMException("Not available", "NotAllowedError"));
    devices.getUserMedia = refuse;
    devices.getDisplayMedia = refuse;
  }
  if (!name || !devices) return;
  let sink = null;
  const look = async () => {
    for (let i = 0; i < 20 && !sink; i++) {
      const all = await devices.enumerateDevices().catch(() => []);
      sink = all.find((d) => d.kind === "audiooutput" && d.label.startsWith(name))?.deviceId ?? null;
      if (!sink) await new Promise((r) => setTimeout(r, 150));
    }
    return sink;
  };
  let looking = null;
  const ready = () => (sink ? Promise.resolve(sink) : (looking ??= look().finally(() => (looking = null))));
  const route = async (target) => {
    const id = await ready();
    if (id && target.sinkId !== id) await target.setSinkId(id).catch(() => {});
  };
  const play = HTMLMediaElement.prototype.play;
  HTMLMediaElement.prototype.play = function () {
    state.last = this;
    if (sink && this.sinkId === sink) return play.call(this);
    return route(this).then(() => play.call(this));
  };
  document.addEventListener("playing", (e) => {
    if (e.target instanceof HTMLMediaElement) { state.last = e.target; void route(e.target); }
  }, true);
  const Original = window.AudioContext;
  if (Original?.prototype.setSinkId) {
    window.AudioContext = class AudioContext extends Original {
      constructor(options) { super(options); void route(this); }
    };
  }
  void ready();
})()"#;

const LOOK: &str = r#"(() => {
  const el = window.__recordPlayer?.last ?? document.querySelector("video, audio");
  if (!el) return null;
  const m = navigator.mediaSession?.metadata;
  const size = (a) => parseInt(a.sizes || "0", 10) || 0;
  const art = [...(m?.artwork ?? [])].sort((a, b) => size(b) - size(a))[0]?.src ?? "";
  const ad = !!document.querySelector(".ad-showing");
  return { ad, title: ad ? "" : (m?.title ?? ""), artist: m?.artist ?? "", album: m?.album ?? "", art,
    playing: !el.paused && !el.ended, silent: el.muted,
    position: el.currentTime || 0, duration: Number.isFinite(el.duration) ? el.duration : 0 };
})()"#;

const TOGGLE: &str = r#"(() => {
  const el = window.__recordPlayer?.last ?? document.querySelector("video, audio");
  if (el) el.paused ? el.play() : el.pause();
})()"#;

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct Playing {
    pub ad: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art: String,
    pub playing: bool,
    /// Muted, like the previews YouTube plays under the mouse.
    pub silent: bool,
    pub position: f64,
    pub duration: f64,
}

impl Playing {
    /// Video titles are often "Artist - Song (Official Video)" from a channel named "ArtistVEVO".
    fn tidy(mut self) -> Self {
        static NOISE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)\s*[\(\[][^)\]]*\b(official|lyrics?|video|audio|visuali[sz]er|hd|4k|hq)\b[^)\]]*[\)\]]")
                .expect("valid")
        });
        static CHANNEL: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(?i)\s*(- topic|vevo|official)$").expect("valid"));
        self.title = NOISE.replace_all(&self.title, "").trim().to_owned();
        self.artist = CHANNEL.replace(&self.artist, "").trim().to_owned();
        if self.album.is_empty()
            && let Some((artist, title)) = self.title.clone().split_once(" - ")
        {
            (self.artist, self.title) = (artist.trim().to_owned(), title.trim().to_owned());
        }
        self
    }
}

/// An address as typed, or a YouTube search for anything else.
fn address(text: &str) -> Result<Url> {
    let text = text.trim();
    let looks_like_a_site = !text.contains(char::is_whitespace) && text.contains('.');
    let typed = if text.contains("://") { text.to_owned() } else { format!("https://{text}") };
    match Url::parse(&typed) {
        Ok(url) if looks_like_a_site && url.scheme() == "https" => Ok(url),
        _ => Ok(Url::parse_with_params("https://www.youtube.com/results", [("search_query", text)])?),
    }
}

/// Where the browser keeps its sign-ins. The same folder as version 2.0.
fn data_folder() -> PathBuf {
    crate::storage::custom_home().map(|home| home.join("browser")).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("com.jarednimbus.recordplayer")
    })
}

fn browser_args() -> String {
    // Keep drawing while another window covers this one, so the camera doesn't freeze.
    let mut args = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
                    --autoplay-policy=no-user-gesture-required \
                    --disable-backgrounding-occluded-windows --disable-renderer-backgrounding"
        .to_owned();
    if let Ok(port) = std::env::var("RECORDPLAYER_DEBUG_PORT") {
        args += &format!(" --remote-debugging-port={port}");
    }
    args
}

/// Lets a site see the names of audio outputs.
fn allow_device_names(view: &WebView, url: &Url) {
    let origin = HSTRING::from(url.origin().ascii_serialization());
    let grant = || -> windows::core::Result<()> {
        // SAFETY: called on the webview's own thread, as COM requires.
        unsafe {
            let profile = view.controller().CoreWebView2()?.cast::<ICoreWebView2_13>()?.Profile()?;
            let done = SetPermissionStateCompletedHandler::create(Box::new(|r| r));
            profile.cast::<ICoreWebView2Profile4>()?.SetPermissionState(
                COREWEBVIEW2_PERMISSION_KIND_MICROPHONE,
                &origin,
                COREWEBVIEW2_PERMISSION_STATE_ALLOW,
                &done,
            )
        }
    };
    if let Err(e) = grant() {
        log::warn!("Audio output names: {e}");
    }
}

/// What the rest of the app may know about the site, from any thread.
#[derive(Default)]
pub struct Online {
    pub playing: Arc<Mutex<Option<Playing>>>,
    open: AtomicBool,
}

impl Online {
    pub fn is_open(&self) -> bool {
        self.open.load(Relaxed)
    }
}

/// Part of the window, in physical pixels: left, top, right, bottom.
pub type Area = [i32; 4];

struct Site {
    app: Arc<crate::app::App>,
    ctx: egui::Context,
    view: WebView,
    url: Option<String>,
    /// Where it is, and which parts of it have menus of the app on top. None while out of sight.
    place: Option<(Area, Vec<Area>)>,
    /// When it last played something or was in sight.
    used: Instant,
    timer: usize,
}

thread_local! {
    /// The browser belongs to the window's thread, and only that thread may touch it.
    static SITE: RefCell<Option<Site>> = const { RefCell::new(None) };
}

fn with<T>(f: impl FnOnce(&mut Site) -> T) -> Option<T> {
    // Busy only when Windows calls back into the app from inside a browser call.
    SITE.with(|s| s.try_borrow_mut().ok()?.as_mut().map(f))
}

/// Opens a site, starting the browser if it isn't running. Call this and the rest from the window's thread.
pub fn open(app: &Arc<crate::app::App>, ctx: &egui::Context, window: &impl HasWindowHandle, text: &str) -> Result<()> {
    let url = address(text)?;
    if SITE.with(|s| s.borrow().is_none()) {
        let mut folder = WebContext::new(Some(data_folder()));
        let cable = json!(app.cable_output()).to_string();
        let view = WebViewBuilder::new_with_web_context(&mut folder)
            .with_initialization_script_for_main_only(ROUTE.replace("__CABLE__", &cable), false)
            .with_additional_browser_args(browser_args())
            .with_visible(false) // until the window says where it goes
            // Signing in with Google and the like happens in a popup.
            .with_new_window_req_handler(|url, _| {
                if url.starts_with("https:") || url.starts_with("about:") {
                    NewWindowResponse::Allow
                } else {
                    NewWindowResponse::Deny
                }
            })
            .with_navigation_handler(|url| {
                let Ok(url) = Url::parse(&url) else { return false };
                if url.scheme() == "https" {
                    with(|s| allow_device_names(&s.view, &url));
                }
                matches!(url.scheme(), "https" | "about" | "blob" | "data")
            })
            .build_as_child(window)
            .context("The browser for music sites couldn't start. Install Microsoft's WebView2 Runtime, then try again.")?;
        // SAFETY: the callback has the right signature and lives as long as the app.
        // Windows runs it on this thread even while the window is minimized.
        let timer = unsafe { SetTimer(None, 0, 1000, Some(tick)) };
        app.online.open.store(true, Relaxed);
        let (app, ctx) = (app.clone(), ctx.clone());
        SITE.with(|s| {
            *s.borrow_mut() = Some(Site { app, ctx, view, url: None, place: None, used: Instant::now(), timer });
        });
    }
    with(|s| {
        allow_device_names(&s.view, &url);
        s.used = Instant::now();
        s.url = Some(url.to_string());
        s.view.load_url(url.as_str())
    })
    .context("The browser is busy. Try again.")??;
    Ok(())
}

unsafe extern "system" fn tick(_: HWND, _: u32, _: usize, _: u32) {
    let idle = with(|s| {
        if let Some(url) = s.view.url().ok().filter(|u| u.starts_with("https")) {
            s.url = Some(url);
        }
        let (app, ctx) = (s.app.clone(), s.ctx.clone());
        let _ = s.view.evaluate_script_with_callback(LOOK, move |answer| {
            if app.online.is_open() {
                let found = serde_json::from_str::<Option<Playing>>(&answer).ok().flatten();
                *app.online.playing.lock() = found.map(Playing::tidy);
                ctx.request_repaint();
            }
        });
        if s.place.is_some() || s.app.online.playing.lock().as_ref().is_some_and(|p| p.playing) {
            s.used = Instant::now();
        }
        s.used.elapsed() > IDLE
    });
    if idle == Some(true) {
        close();
    }
}

pub fn url() -> Option<String> {
    with(|s| s.url.clone()).flatten()
}

pub fn run(action: &str) {
    with(|s| {
        s.view.evaluate_script(match action {
            "back" => "history.back()",
            "forward" => "history.forward()",
            "reload" => "location.reload()",
            _ => TOGGLE,
        })
    });
}

/// Gives the keyboard back to the app's own window.
pub fn blur() {
    with(|s| s.view.focus_parent());
}

/// Puts the site over its spot in the window, or hides it while the music goes on.
/// `covered` lists the parts where the app draws on top, which must not take the site's clicks.
pub fn place(place: Option<(Area, Vec<Area>)>) {
    with(|s| {
        if s.place == place {
            return;
        }
        if let Some(([x0, y0, x1, y1], covered)) = &place {
            // Under the settings box the site stays in view, but clicks go to the app.
            let whole = |[a, b, c, d]: &Area| a <= x0 && b <= y0 && c >= x1 && d >= y1;
            let under = covered.iter().any(whole);
            let covered = if under { &[][..] } else { covered };
            // SAFETY: the window belongs to this thread.
            let _ = unsafe { EnableWindow(s.view.hwnd(), !under) };
            let _ = s.view.set_bounds(Rect {
                position: PhysicalPosition::new(*x0, *y0).into(),
                size: PhysicalSize::new((x1 - x0).max(1) as u32, (y1 - y0).max(1) as u32).into(),
            });
            // SAFETY: Windows owns the region after SetWindowRgn, and the pieces are deleted here.
            unsafe {
                let whole = CreateRectRgn(0, 0, x1 - x0, y1 - y0);
                for [a, b, c, d] in covered {
                    let piece = CreateRectRgn(a - x0, b - y0, c - x0, d - y0);
                    CombineRgn(Some(whole), Some(whole), Some(piece), RGN_DIFF);
                    let _ = DeleteObject(piece.into());
                }
                SetWindowRgn(s.view.hwnd(), (!covered.is_empty()).then_some(whole), true);
                if covered.is_empty() {
                    let _ = DeleteObject(whole.into());
                }
            }
        }
        if s.place.is_some() != place.is_some() {
            let _ = s.view.set_visible(place.is_some());
        }
        s.used = Instant::now();
        s.place = place;
    });
}

/// Shuts the browser down.
pub fn close() {
    let Some(site) = SITE.with(|s| s.try_borrow_mut().ok()?.take()) else { return };
    // SAFETY: the timer was made by `open` on this thread.
    let _ = unsafe { KillTimer(None, site.timer) };
    site.app.online.open.store(false, Relaxed);
    *site.app.online.playing.lock() = None;
    site.ctx.request_repaint();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_addresses_and_searches_for_the_rest() {
        for (typed, url) in [
            ("https://soundcloud.com/discover", "https://soundcloud.com/discover"),
            ("open.spotify.com", "https://open.spotify.com/"),
            ("daft punk one more time", "https://www.youtube.com/results?search_query=daft+punk+one+more+time"),
            ("file:///C:/secret.txt", "https://www.youtube.com/results?search_query=file%3A%2F%2F%2FC%3A%2Fsecret.txt"),
        ] {
            assert_eq!(address(typed).unwrap().as_str(), url, "{typed}");
        }
    }

    #[test]
    fn tidies_video_titles() {
        for (title, artist, album, expected) in [
            ("Daft Punk - One More Time (Official Video)", "Daft Punk", "", ("One More Time", "Daft Punk")),
            ("Hyperballad", "Björk - Topic", "Post", ("Hyperballad", "Björk")),
            ("Take On Me [Official 4K Video]", "a-haVEVO", "", ("Take On Me", "a-ha")),
            ("Time - 2011 Remaster", "Pink Floyd", "The Dark Side", ("Time - 2011 Remaster", "Pink Floyd")),
        ] {
            let p = Playing { title: title.into(), artist: artist.into(), album: album.into(), ..Default::default() };
            let p = p.tidy();
            assert_eq!((p.title.as_str(), p.artist.as_str()), expected);
        }
    }
}
