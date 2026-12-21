//! Preferences and played records in %APPDATA%, the bot token in Windows Credential Manager.

use crate::catalog::Album;
use anyhow::{Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use windows::Win32::Security::Credentials::{
    CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW, CredFree, CredReadW, CredWriteW,
};
use windows::core::{PWSTR, w};

/// RECORDPLAYER_HOME runs a separate copy with its own settings, for development.
pub fn custom_home() -> Option<PathBuf> {
    std::env::var_os("RECORDPLAYER_HOME").map(PathBuf::from)
}

pub fn home() -> PathBuf {
    custom_home()
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("RecordPlayer"))
}

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

fn load<T: DeserializeOwned + Default>(path: &Path) -> T {
    let Ok(text) = std::fs::read_to_string(path) else { return T::default() };
    serde_json::from_str(&text).unwrap_or_else(|e| {
        // Keep the unreadable file instead of overwriting it on the next save.
        log::error!("Couldn't read {}: {e}", path.display());
        let _ = std::fs::rename(path, path.with_extension("bad"));
        T::default()
    })
}

fn save(path: &Path, data: &impl Serialize) -> Result<()> {
    let write = || -> Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_string_pretty(data)?)?;
        Ok(std::fs::rename(tmp, path)?)
    };
    write().context("Couldn't save your settings. The disk may be full.")
}

pub struct Settings {
    path: PathBuf,
    data: Mutex<Map<String, Value>>,
}

impl Settings {
    pub fn open(home: &Path) -> Self {
        let path = home.join("settings.json");
        Self { data: Mutex::new(load(&path)), path }
    }

    pub fn get<T: DeserializeOwned>(&self, key: &str) -> Option<T> {
        serde_json::from_value(self.data.lock().get(key)?.clone()).ok()
    }

    pub fn set(&self, key: &str, value: impl Serialize) -> Result<()> {
        let mut data = self.data.lock();
        data.insert(key.into(), json!(value));
        save(&self.path, &*data)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    album: Album,
    plays: u32,
    last: f64,
}

/// Every record that has been played, keyed by album id.
pub struct Records {
    path: PathBuf,
    data: Mutex<HashMap<String, Entry>>,
}

impl Records {
    pub fn open(home: &Path) -> Self {
        let path = home.join("records.json");
        Self { data: Mutex::new(load(&path)), path }
    }

    pub fn get(&self, id: &str) -> Option<Album> {
        self.data.lock().get(id).map(|e| e.album.clone())
    }

    fn recent(&self) -> Vec<Entry> {
        let mut all: Vec<_> = self.data.lock().values().cloned().collect();
        all.sort_by(|a, b| b.last.total_cmp(&a.last));
        all
    }

    /// Most recently played first.
    pub fn albums(&self) -> Vec<Album> {
        self.recent().into_iter().map(|e| e.album).collect()
    }

    /// Most recently played first, with play counts instead of tracklists.
    pub fn list(&self) -> Value {
        self.recent()
            .into_iter()
            .map(|e| {
                let mut v = json!(e.album);
                v.as_object_mut().map(|o| o.remove("tracks"));
                v["plays"] = json!(e.plays);
                v["last"] = json!(e.last);
                v
            })
            .collect()
    }

    pub fn played(&self, album: &Album) -> Result<()> {
        let mut data = self.data.lock();
        let plays = data.get(&album.id).map_or(0, |e| e.plays) + 1;
        data.insert(album.id.clone(), Entry { album: album.clone(), plays, last: now() });
        save(&self.path, &*data)
    }

    pub fn remove(&self, id: &str) -> Result<()> {
        let mut data = self.data.lock();
        data.remove(id);
        save(&self.path, &*data)
    }
}

/// Token saved in the app, else DISCORD_TOKEN from a .env beside or above it.
pub fn load_token() -> Option<String> {
    saved_token().or_else(|| {
        let exe = std::env::current_exe().ok()?;
        exe.ancestors().skip(1).take(4).find_map(|dir| env_token(&std::fs::read_to_string(dir.join(".env")).ok()?))
    })
}

fn env_token(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        let value = value.trim().trim_matches(['"', '\'']);
        (key.trim() == "DISCORD_TOKEN" && !value.is_empty()).then(|| value.to_owned())
    })
}

/// Version 1 saved the token under the same name, as UTF-16.
fn saved_token() -> Option<String> {
    let mut found: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: on success Windows hands over a valid credential, freed once the text is copied out.
    let text = unsafe {
        CredReadW(w!("RecordPlayer"), CRED_TYPE_GENERIC, None, &mut found).ok()?;
        let cred = &*found;
        let blob = std::slice::from_raw_parts(cred.CredentialBlob, cred.CredentialBlobSize as usize);
        let text: Vec<u16> = blob.as_chunks::<2>().0.iter().map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        CredFree(found.cast());
        text
    };
    Some(String::from_utf16_lossy(&text)).filter(|t| !t.is_empty())
}

pub fn save_token(token: &str) -> Result<()> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
    let (mut target, mut user) = (wide("RecordPlayer"), wide("discord-token"));
    let mut blob: Vec<u8> = token.encode_utf16().flat_map(u16::to_le_bytes).collect();
    let cred = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        UserName: PWSTR(user.as_mut_ptr()),
        CredentialBlob: blob.as_mut_ptr(),
        CredentialBlobSize: blob.len() as u32,
        Persist: CRED_PERSIST_ENTERPRISE,
        ..Default::default()
    };
    // SAFETY: every pointer in `cred` outlives the call.
    unsafe { CredWriteW(&cred, 0) }.context("Windows couldn't save the token.")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn played_records_survive_a_restart_and_broken_files_are_kept() {
        let home = std::env::temp_dir().join(format!("record-player-test-{}", std::process::id()));
        let (a, b) = (Album::manual("Björk - Post"), Album::manual("Untitled"));
        let records = Records::open(&home);
        for album in [&a, &b, &a] {
            records.played(album).unwrap();
        }
        let again = Records::open(&home);
        let list = again.list();
        assert_eq!((&list[0]["title"], &list[0]["plays"]), (&json!("Post"), &json!(2)));
        assert_eq!((&list[1]["title"], &list[1]["plays"]), (&json!("Untitled"), &json!(1)));
        again.remove(&a.id).unwrap();
        assert_eq!(Records::open(&home).albums().len(), 1);

        std::fs::write(home.join("records.json"), "{broken").unwrap();
        assert!(Records::open(&home).albums().is_empty());
        assert_eq!(std::fs::read_to_string(home.join("records.bad")).unwrap(), "{broken");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn reads_the_token_from_an_env_file() {
        assert_eq!(env_token("A=1\nDISCORD_TOKEN = \"abc.def\"\n").as_deref(), Some("abc.def"));
        assert_eq!(env_token("DISCORD_TOKEN=\n"), None);
    }
}
