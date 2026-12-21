//! Record Player: streams a turntable, or music sites, to Discord.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod camera;
mod catalog;
mod discord;
mod dsp;
mod online;
mod shazam;
mod storage;

use anyhow::Result;
use app::App;
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::Channel;
use tauri::window::Color;
use tauri::{AppHandle, Manager, State, Theme, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent, http};

/// The smallest window that shows everything, in logical pixels.
const FITS: (f64, f64) = (1600.0, 1100.0);

const PAGE: [&str; 2] = ["http://tauri.localhost", "http://localhost:5174"];

/// Every webview that shares a data folder has to use the same arguments.
pub fn browser_args() -> String {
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

pub fn browser_data(app: &AppHandle) -> Result<PathBuf> {
    Ok(match storage::custom_home() {
        Some(home) => home.join("browser"),
        None => app.path().app_local_data_dir()?,
    })
}

#[tauri::command]
async fn call(app: State<'_, Arc<App>>, method: String, args: Vec<Value>) -> Result<Value, String> {
    app.call(&method, &args).await.map_err(|e| e.to_string())
}

#[tauri::command]
fn frames(app: State<'_, Arc<App>>, channel: Channel<Value>) {
    app.send_frames(channel);
}

/// Covers for the 3D scene, which may only use pictures from sites that allow it.
async fn art(request: &http::Request<Vec<u8>>) -> Option<http::Response<Vec<u8>>> {
    let origin = request.headers().get("origin")?.to_str().ok().filter(|o| PAGE.contains(o))?;
    let asked = Url::parse(&request.uri().to_string()).ok()?;
    let url = Url::parse(&asked.query_pairs().find(|(k, _)| k == "url")?.1).ok()?;
    if url.scheme() != "https" || !url.domain()?.contains('.') {
        return None;
    }
    let reply = catalog::HTTP.get(url).send().await.ok()?.error_for_status().ok()?;
    let kind = reply.headers().get("content-type")?.to_str().ok()?.to_owned();
    if !kind.starts_with("image/") {
        return None;
    }
    http::Response::builder()
        .header("content-type", kind)
        .header("access-control-allow-origin", origin)
        .header("cache-control", "max-age=86400")
        .body(reply.bytes().await.ok()?.to_vec())
        .ok()
}

fn start_log() {
    use simplelog::{ConfigBuilder, LevelFilter, WriteLogger};
    let path = storage::home().join("app.log");
    let _ = std::fs::create_dir_all(storage::home());
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 500_000) {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    if let Ok(file) = std::fs::File::options().create(true).append(true).open(path) {
        let config = ConfigBuilder::new().set_time_format_rfc3339().add_filter_allow_str("record_player").build();
        let _ = WriteLogger::init(LevelFilter::Info, config, file);
    }
    std::panic::set_hook(Box::new(|info| log::error!("{info}")));
}

/// Two copies would both answer chat commands, so show the first one instead.
/// Version 1 uses the same name.
fn already_running() -> bool {
    use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, SW_RESTORE, SetForegroundWindow, ShowWindow};
    use windows::core::{HSTRING, w};
    let home = storage::home();
    let name = home.file_name().unwrap_or_default().to_string_lossy();
    // SAFETY: plain Win32 calls. The mutex is left open on purpose, until the app exits.
    unsafe {
        let mutex = CreateMutexW(None, false, &HSTRING::from(format!("RecordPlayer-{name}")));
        if mutex.is_err() || GetLastError() != ERROR_ALREADY_EXISTS {
            return false;
        }
        if let Ok(window) = FindWindowW(None, w!("Record Player")) {
            let _ = ShowWindow(window, SW_RESTORE);
            let _ = SetForegroundWindow(window);
        }
    }
    true
}

/// Leave for certain. Closing can stall in an audio driver or the network, and that would keep a
/// hidden copy running.
fn quit(app: Arc<App>) {
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        std::process::exit(1);
    });
    tauri::async_runtime::spawn(async move {
        app.close().await;
        std::process::exit(0);
    });
}

fn open_window(app: &AppHandle) -> Result<()> {
    // A small screen gets as much of it as there is.
    let area = app.primary_monitor()?.map(|m| m.work_area().size.to_logical::<f64>(m.scale_factor()));
    let (width, height) = area.map_or(FITS, |a| (FITS.0.min(a.width - 16.0), FITS.1.min(a.height - 40.0)));
    let window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
        .title("Record Player")
        .inner_size(width, height)
        .min_inner_size(width, height)
        .center()
        .theme(Some(Theme::Dark))
        .background_color(Color(11, 13, 17, 255))
        .additional_browser_args(&browser_args())
        .data_directory(browser_data(app)?)
        .build()?;
    use windows::Win32::Graphics::Dwm::{DWMWA_CAPTION_COLOR, DwmSetWindowAttribute};
    let colour = 0x0011_0D0Bu32; // BGR
    // SAFETY: the size matches the value passed.
    let _ = unsafe { DwmSetWindowAttribute(window.hwnd()?, DWMWA_CAPTION_COLOR, (&raw const colour).cast(), 4) };
    Ok(())
}

fn main() {
    if already_running() {
        return;
    }
    start_log();
    let result = tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("art", |_, request, responder| {
            tauri::async_runtime::spawn(async move {
                let missing = || {
                    let mut r = http::Response::new(vec![]);
                    *r.status_mut() = http::StatusCode::NOT_FOUND;
                    r
                };
                responder.respond(art(&request).await.unwrap_or_else(missing));
            });
        })
        .invoke_handler(tauri::generate_handler![call, frames])
        .setup(|tauri| {
            let app = App::new(tauri.handle().clone());
            tauri.manage(app.clone());
            tauri::async_runtime::spawn(app.start());
            open_window(tauri.handle())?;
            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { .. } = event
                && window.label() == "main"
            {
                quit(window.state::<Arc<App>>().inner().clone());
            }
        })
        .run(tauri::generate_context!());
    if let Err(e) = result {
        log::error!("{e}");
    }
}
