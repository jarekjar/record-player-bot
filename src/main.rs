//! Record Player: streams a turntable, or music sites, to Discord.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod audio;
mod camera;
mod catalog;
mod discord;
mod dsp;
mod online;
mod player;
mod shazam;
mod storage;
mod ui;

use app::App;
use std::time::Duration;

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

fn main() {
    if already_running() {
        return;
    }
    start_log();
    let runtime = match tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build() {
        Ok(runtime) => runtime,
        Err(e) => return log::error!("{e}"),
    };
    let app = App::new();
    runtime.spawn(app.clone().start());
    if let Err(e) = ui::run(app.clone(), runtime.handle().clone()) {
        log::error!("{e}");
    }
    // Leave for certain. Closing can stall in an audio driver or the network, and that would keep a
    // hidden copy running.
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(5));
        std::process::exit(1);
    });
    runtime.block_on(app.close());
    std::process::exit(0);
}
