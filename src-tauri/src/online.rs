//! Music sites inside the app, playing into a virtual audio cable instead of the speakers.

use anyhow::{Context, Result};
use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::sync::{Arc, LazyLock};
use tauri::webview::{NewWindowResponse, WebviewBuilder};
use tauri::{AppHandle, LogicalPosition, LogicalSize, Manager, Rect, Url, Webview, WebviewUrl};
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_PERMISSION_KIND_MICROPHONE, COREWEBVIEW2_PERMISSION_STATE_ALLOW, ICoreWebView2_13,
    ICoreWebView2Profile4,
};
use webview2_com::SetPermissionStateCompletedHandler;
use windows::core::{HSTRING, Interface};

const LABEL: &str = "online";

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
    playing: !el.paused && !el.ended,
    position: el.currentTime || 0, duration: Number.isFinite(el.duration) ? el.duration : 0 };
})()"#;

const TOGGLE: &str = r#"(() => {
  const el = window.__recordPlayer?.last ?? document.querySelector("video, audio");
  if (el) el.paused ? el.play() : el.pause();
})()"#;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Playing {
    pub ad: bool,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art: String,
    pub playing: bool,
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

/// Lets a site see the names of audio outputs.
fn allow_device_names(view: &Webview, url: &Url) {
    let origin = HSTRING::from(url.origin().ascii_serialization());
    let _ = view.with_webview(move |view| {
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
    });
}

#[derive(Default)]
pub struct Online {
    pub playing: Arc<Mutex<Option<Playing>>>,
}

#[derive(Deserialize)]
pub struct Place {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Online {
    fn view(app: &AppHandle) -> Option<Webview> {
        app.get_webview(LABEL)
    }

    pub fn is_open(app: &AppHandle) -> bool {
        Self::view(app).is_some()
    }

    /// Opens a site. `cable` is the output the page should play to.
    pub fn open(app: &AppHandle, text: &str, cable: Option<&str>) -> Result<()> {
        let url = address(text)?;
        let view = match Self::view(app) {
            Some(view) => view,
            None => {
                let window = app.get_window("main").context("The app is closing.")?;
                let handle = app.clone();
                let blank = WebviewUrl::External(Url::parse("about:blank")?);
                let builder = WebviewBuilder::new(LABEL, blank)
                    .initialization_script_for_all_frames(ROUTE.replace("__CABLE__", &json!(cable).to_string()))
                    .additional_browser_args(&crate::browser_args())
                    .data_directory(crate::browser_data(app)?)
                    // Signing in with Google and the like happens in a popup.
                    .on_new_window(|url, _| match url.scheme() {
                        "https" | "about" => NewWindowResponse::Allow,
                        _ => NewWindowResponse::Deny,
                    })
                    .on_navigation(move |url| {
                        if url.scheme() == "https" {
                            let (handle, url) = (handle.clone(), url.clone());
                            // Not from inside the webview's own callback.
                            tauri::async_runtime::spawn(async move {
                                if let Some(view) = Self::view(&handle) {
                                    allow_device_names(&view, &url);
                                }
                            });
                        }
                        matches!(url.scheme(), "https" | "about" | "blob" | "data")
                    });
                let view = window.add_child(builder, LogicalPosition::new(0, 0), LogicalSize::new(1, 1))?;
                view.hide()?; // until the page says where it goes
                view
            }
        };
        allow_device_names(&view, &url);
        view.navigate(url)?;
        Ok(())
    }

    /// Puts the page over its spot in the app, or hides it while the music goes on.
    pub fn place(app: &AppHandle, place: Option<Place>) -> Result<()> {
        let Some(view) = Self::view(app) else { return Ok(()) };
        match place {
            Some(p) => {
                view.set_bounds(Rect {
                    position: LogicalPosition::new(p.x, p.y).into(),
                    size: LogicalSize::new(p.width, p.height).into(),
                })?;
                view.show()?;
            }
            None => view.hide()?,
        }
        Ok(())
    }

    pub fn run(app: &AppHandle, action: &str) -> Result<()> {
        let view = Self::view(app).context("Open a site first.")?;
        view.eval(match action {
            "back" => "history.back()",
            "forward" => "history.forward()",
            "reload" => "location.reload()",
            _ => TOGGLE,
        })?;
        Ok(())
    }

    pub fn close(&self, app: &AppHandle) -> Result<()> {
        if let Some(view) = Self::view(app) {
            view.close()?;
        }
        *self.playing.lock() = None;
        Ok(())
    }

    /// Asks the page what it is playing. The answer arrives in `playing`.
    pub fn look(&self, app: &AppHandle) {
        let Some(view) = Self::view(app) else { return };
        let playing = self.playing.clone();
        let _ = view.eval_with_callback(LOOK, move |answer| {
            let found = serde_json::from_str::<Option<Playing>>(&answer).ok().flatten();
            *playing.lock() = found.map(Playing::tidy);
        });
    }

    pub fn url(app: &AppHandle) -> Option<String> {
        Self::view(app)?.url().ok().map(String::from).filter(|u| u.starts_with("https"))
    }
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
