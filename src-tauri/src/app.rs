//! Ties the parts together, and answers everything the UI can ask for.

use crate::audio::Engine;
use crate::camera::Camera;
use crate::catalog::{self, Album, Song};
use crate::discord::Bot;
use crate::dsp::{self, Band, EQ_RANGE, MAX_BANDS, octave_bands};
use crate::online::{Online, Place};
use crate::shazam;
use crate::storage::{self, Records, Settings};
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;
use tauri::{AppHandle, Manager};

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Source {
    #[default]
    Deck,
    Online,
}

impl Source {
    /// Each source remembers its own input and gain.
    fn keys(self) -> (&'static str, &'static str) {
        match self {
            Source::Deck => ("input", "gain"),
            Source::Online => ("onlineInput", "onlineGain"),
        }
    }
}

#[derive(Default)]
struct Now {
    source: Source,
    /// The record on the platter.
    album: Option<Album>,
    song: Option<Song>,
    /// A song that doesn't fit the record, until it's heard twice.
    candidate: Option<String>,
    misses: u32,
    /// Songs heard by this artist that aren't on this record.
    strays: u32,
    taken_off: Option<String>,
    /// Goes up whenever earlier audio stops counting.
    epoch: u64,
}

impl Now {
    fn forget_song(&mut self) {
        (self.song, self.candidate, self.misses) = (None, None, 0);
        self.epoch += 1;
    }

    /// Whether a recognized song should be believed, and whether it's a different one.
    fn accept(&mut self, song: &Song) -> bool {
        let fits = self.source == Source::Online || self.album.as_ref().is_none_or(|a| a.has(song));
        let sure = fits || self.candidate.as_ref() == Some(&song.title);
        self.candidate = Some(song.title.clone());
        if !sure {
            return false;
        }
        self.misses = 0;
        let changed = self.song.as_ref().map(|s| &s.title) != Some(&song.title);
        self.song = Some(song.clone());
        changed
    }

    /// Nothing recognized. Returns whether that means the song is over.
    fn missed(&mut self) -> bool {
        self.misses += 1;
        if self.misses < 3 {
            return false;
        }
        self.candidate = None;
        self.song.take().is_some()
    }

    /// Whether this song means someone changed the record.
    fn needs_new_record(&mut self, song: &Song) -> bool {
        let Some(album) = &self.album else { return true };
        if album.has(song) {
            self.strays = 0;
            return false;
        }
        if catalog::same_artist(&song.artist, &album.artist) {
            // Probably a bonus track or an odd title, unless it happens again.
            self.strays += 1;
            return self.strays >= 2;
        }
        true
    }
}

pub struct App {
    pub handle: AppHandle,
    engine: Arc<Engine>,
    settings: Settings,
    records: Records,
    bot: Arc<Bot>,
    camera: Camera,
    online: Online,
    now: Mutex<Now>,
    frames: AtomicU64,
}

fn arg<T: DeserializeOwned>(args: &[Value], i: usize) -> Result<T> {
    serde_json::from_value(args.get(i).cloned().unwrap_or(Value::Null)).context("The app sent an unexpected request.")
}

impl App {
    pub fn new(handle: AppHandle) -> Arc<Self> {
        let home = storage::home();
        let (settings, records) = (Settings::open(&home), Records::open(&home));
        let on = |key, default| settings.get(key).unwrap_or(default);
        let eq = settings
            .get::<Vec<Band>>("bands")
            .or_else(|| settings.get::<Vec<f64>>("eq").filter(|g| g.len() == 10).map(|g| octave_bands(&g)))
            .unwrap_or_else(|| octave_bands(&[0.0; 10]));
        let engine = Arc::new(Engine::new(
            dsp::Settings {
                gain_db: settings.get("gain").unwrap_or(6.0),
                rumble: on("rumble", true),
                mono: on("mono", false),
                eq_on: on("eqOn", true),
                eq,
            },
            settings.get("monitorVolume").unwrap_or(0.7),
        ));
        let bot = Bot::new(engine.clone(), settings.get("announceId"), on("postSongs", false));
        let camera = Camera::default();
        camera.flip.store(on("flipCamera", false), Relaxed);
        let (online, now) = Default::default();
        Arc::new(Self { handle, engine, settings, records, bot, camera, online, now, frames: AtomicU64::new(0) })
    }

    pub async fn start(self: Arc<Self>) {
        let app = Arc::downgrade(&self);
        let _ = self.bot.on_album.set(Box::new(move |album| {
            if let Some(app) = app.upgrade() {
                app.played(album);
                app.forget_song();
            }
        }));
        if let Err(e) = self.refresh() {
            log::error!("Audio start: {e:#}");
        }
        tokio::spawn(self.clone().listen());
        tokio::spawn(self.clone().follow_online());
        // A separate copy for development must not sign in as the same bot.
        if storage::custom_home().is_none()
            && let Some(token) = storage::load_token()
        {
            self.bot.connect(token).await;
        }
    }

    pub async fn close(&self) {
        self.camera.stop();
        self.bot.close().await;
        self.engine.close();
    }

    fn option(&self, key: &str, default: bool) -> bool {
        self.settings.get(key).unwrap_or(default)
    }

    // Audio

    fn refresh(&self) -> Result<()> {
        self.engine.scan()?;
        self.open_input();
        if self.engine.monitoring() {
            self.set_monitor(true)?;
        }
        Ok(())
    }

    fn input(&self) -> Option<String> {
        let source = self.now.lock().source;
        let devices = self.engine.devices.lock();
        self.settings.get(source.keys().0).or_else(|| match source {
            Source::Deck => devices.default_input.clone(),
            Source::Online => devices.cable().map(|c| c.0),
        })
    }

    fn output(&self) -> Option<String> {
        self.settings.get("output").or_else(|| self.engine.devices.lock().default_output.clone())
    }

    fn open_input(&self) {
        let deck = self.now.lock().source == Source::Deck;
        let gain = self.settings.get(self.now.lock().source.keys().1).unwrap_or(if deck { 6.0 } else { 0.0 });
        let rumble = deck && self.option("rumble", true);
        self.engine.change(|s| (s.gain_db, s.rumble) = (gain, rumble));
        self.engine.open_input(self.input());
    }

    fn set_monitor(&self, on: bool) -> Result<()> {
        let output = self.output();
        let cable = self.engine.devices.lock().cable();
        if on && cable.is_some_and(|c| output == Some(c.1) && self.input() == Some(c.0)) {
            bail!("Listen on your speakers or headphones. The virtual cable would play the sound back into itself.");
        }
        self.engine.open_monitor(output.filter(|_| on))
    }

    async fn set_source(&self, source: Source) -> Result<()> {
        if source == Source::Online && self.engine.devices.lock().cable().is_none() {
            bail!("No virtual audio cable found. Install VB-CABLE, then rescan the audio devices.");
        }
        let album = {
            let mut now = self.now.lock();
            if now.source == source {
                return Ok(());
            }
            now.source = source;
            now.forget_song();
            now.album.clone().filter(|_| source == Source::Deck)
        };
        self.open_input();
        if self.engine.monitoring() {
            self.set_monitor(true)?;
        }
        self.bot.set_album(album).await
    }

    fn set_audio(&self, changes: Map<String, Value>) -> Result<()> {
        let (input_key, gain_key) = self.now.lock().source.keys();
        let number = |v: &Value, lo: f64, hi: f64| v.as_f64().map(|v| v.clamp(lo, hi)).context("Expected a number.");
        let on = |v: &Value| v.as_bool().unwrap_or(false);
        for (key, v) in changes {
            match key.as_str() {
                "gain" => {
                    let gain = number(&v, -12.0, 30.0)?;
                    self.engine.change(|s| s.gain_db = gain);
                    self.settings.set(gain_key, gain)?;
                }
                "eq" => {
                    let bands: Vec<Band> = serde_json::from_value(v).context("That isn't an EQ curve.")?;
                    if bands.len() > MAX_BANDS {
                        bail!("The equalizer has room for {MAX_BANDS} bands.");
                    }
                    let bands: Vec<Band> = bands.into_iter().map(Band::clamped).collect();
                    self.engine.change(|s| s.eq = bands.clone());
                    self.settings.set("bands", bands)?;
                }
                "eqOn" | "mono" | "rumble" => {
                    self.engine.change(|s| {
                        *match key.as_str() {
                            "eqOn" => &mut s.eq_on,
                            "mono" => &mut s.mono,
                            _ => &mut s.rumble,
                        } = on(&v);
                    });
                    self.settings.set(&key, on(&v))?;
                }
                "monitorVolume" => {
                    let volume = number(&v, 0.0, 1.0)?;
                    self.engine.set_volume(volume as f32);
                    self.settings.set(&key, volume)?;
                }
                "input" => {
                    self.settings.set(input_key, v)?;
                    self.open_input();
                }
                "output" => {
                    self.settings.set(&key, v)?;
                    if self.engine.monitoring() {
                        self.set_monitor(true)?;
                    }
                }
                // Not saved, so the app never starts already playing through the speakers.
                "monitor" => self.set_monitor(on(&v))?,
                _ => bail!("Unknown setting {key}"),
            }
        }
        Ok(())
    }

    // Records and songs

    fn played(&self, album: Album) {
        if let Err(e) = self.records.played(&album) {
            log::error!("{e:#}");
        }
        let mut now = self.now.lock();
        (now.album, now.strays, now.taken_off) = (Some(album), 0, None);
    }

    fn forget_song(&self) {
        self.now.lock().forget_song();
        self.engine.forget_heard();
    }

    fn wrong_records(&self) -> Vec<String> {
        self.settings.get("wrongRecords").unwrap_or_default()
    }

    /// Whether song recognition may pick this record.
    fn mark_wrong(&self, id: &str, wrong: bool) -> Result<()> {
        let mut all = self.wrong_records();
        if all.iter().any(|w| w == id) == wrong {
            return Ok(());
        }
        all.retain(|w| w != id);
        if wrong {
            all.push(id.to_owned());
        }
        self.settings.set("wrongRecords", all)
    }

    async fn album(&self, id: &str) -> Result<Album> {
        match self.records.get(id) {
            Some(album) => Ok(album),
            None => catalog::album(id).await,
        }
    }

    /// A record chosen by the user.
    async fn put_on(&self, album: Album) -> Result<()> {
        self.mark_wrong(&album.id, false)?;
        self.set_source(Source::Deck).await?;
        self.forget_song();
        self.played(album.clone());
        self.bot.set_album(Some(album)).await
    }

    async fn take_off(&self) -> Result<()> {
        {
            let mut now = self.now.lock();
            now.taken_off = now.album.take().map(|a| a.id);
        }
        self.forget_song();
        self.bot.set_album(None).await
    }

    async fn remove_record(&self, id: &str) -> Result<()> {
        self.records.remove(id)?;
        self.mark_wrong(id, true)?;
        if self.now.lock().album.as_ref().is_some_and(|a| a.id == id) {
            self.take_off().await?;
        }
        Ok(())
    }

    /// Names songs from the input. Sites that say what they play don't need it.
    async fn listen(self: Arc<Self>) {
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let busy = self.bot.live() || self.engine.monitoring();
            let (epoch, worth_it) = {
                let now = self.now.lock();
                let told = self.online.playing.lock().as_ref().is_some_and(|p| p.ad || !p.title.is_empty());
                (now.epoch, match now.source {
                    Source::Deck => busy || now.album.is_some(),
                    Source::Online => busy && !told,
                })
            };
            if !worth_it || !self.option("songId", true) {
                continue;
            }
            let Some(audio) = self.engine.heard() else { continue };
            let found = if dsp::has_music(&audio[audio.len() - dsp::RATE * 4..]) {
                match shazam::recognize(audio).await {
                    Ok(found) => found,
                    Err(e) => {
                        log::warn!("Song lookup: {e:#}");
                        tokio::time::sleep(Duration::from_secs(60)).await;
                        continue;
                    }
                }
            } else {
                None
            };
            let changed = {
                let mut now = self.now.lock();
                // Otherwise the record changed while we waited.
                now.epoch == epoch
                    && match &found {
                        Some(song) => now.accept(song),
                        None => now.missed(),
                    }
            };
            if changed && let Err(e) = self.heard(found, epoch).await {
                log::warn!("New song: {e:#}");
            }
            tokio::time::sleep(Duration::from_secs(20)).await;
        }
    }

    /// A new song was recognized, or none when the music stopped.
    async fn heard(&self, song: Option<Song>, epoch: u64) -> Result<()> {
        if let Some(song) = &song {
            let change = {
                let mut now = self.now.lock();
                now.source == Source::Deck && now.needs_new_record(song)
            };
            if change && self.option("autoRecord", true) {
                let record = catalog::record_for(song, self.records.albums(), &self.wrong_records()).await;
                let taken_off = self.now.lock().taken_off.clone();
                match record {
                    Ok(Some(record)) if self.now.lock().epoch == epoch && Some(&record.id) != taken_off.as_ref() => {
                        log::info!("Record changed to {}", record.title);
                        self.played(record.clone());
                        self.bot.set_album(Some(record)).await?;
                    }
                    Err(e) => log::warn!("Finding the record: {e:#}"),
                    _ => {}
                }
            }
        }
        if self.now.lock().epoch == epoch { self.bot.set_song(song).await } else { Ok(()) }
    }

    /// Keeps up with what the site in the Online tab is playing.
    async fn follow_online(self: Arc<Self>) {
        let mut was_playing = false;
        loop {
            tokio::time::sleep(Duration::from_secs(1)).await;
            if !Online::is_open(&self.handle) {
                continue;
            }
            self.online.look(&self.handle);
            let playing = self.online.playing.lock().clone().filter(|p| p.playing);
            let started = playing.is_some() && !was_playing;
            was_playing = playing.is_some();
            // Pressing play is choosing it, unless people are listening to a record.
            if started && !self.bot.live() && let Err(e) = self.set_source(Source::Online).await {
                log::info!("Staying on the turntable: {e}");
            }
            let Some(p) = playing.filter(|p| !p.title.is_empty()) else { continue };
            let song = Song { title: p.title, artist: p.artist, album: p.album, art: p.art };
            let changed = {
                let mut now = self.now.lock();
                now.source == Source::Online && now.song.replace(song.clone()).as_ref() != Some(&song)
            };
            if changed && let Err(e) = self.bot.set_song(Some(song)).await {
                log::warn!("New song: {e:#}");
            }
        }
    }

    // The UI

    /// Streams meter readings to the page, about 60 a second, until it goes away or asks again.
    pub fn send_frames(self: &Arc<Self>, channel: tauri::ipc::Channel<Value>) {
        let mine = self.frames.fetch_add(1, Relaxed) + 1;
        let app = self.clone();
        std::thread::spawn(move || {
            let tenth = |v: f32| (f64::from(v) * 10.0).round() / 10.0;
            let mut silent = false;
            while app.frames.load(Relaxed) == mine {
                let frame = app.engine.levels().map(|l| {
                    json!({
                        "rms": l.rms.map(|v| (f64::from(v) * 100.0).round() / 100.0),
                        "inPeak": tenth(l.in_peak), "outPeak": tenth(l.out_peak), "limiting": l.limiting,
                        "spectrum": l.spectrum.into_iter().map(tenth).collect::<Vec<_>>(),
                    })
                });
                // Say that the input went quiet once, not 60 times a second.
                if (frame.is_some() || !silent) && channel.send(json!(frame)).is_err() {
                    return;
                }
                silent = frame.is_none();
                std::thread::sleep(Duration::from_millis(16));
            }
        });
    }

    fn state(&self) -> Value {
        let (set, input) = (self.engine.settings(), self.input());
        let devices = self.engine.devices.lock().clone();
        let now = self.now.lock();
        let (cable, playing) = (devices.cable(), self.online.playing.lock().clone());
        let song = now.song.as_ref().filter(|_| now.source == Source::Online || self.option("songId", true));
        json!({
            "audio": {
                "inputs": devices.inputs, "outputs": devices.outputs, "input": input, "output": self.output(),
                "inputError": self.engine.input_error(), "outputError": self.engine.output_error(),
                "monitor": self.engine.monitoring(), "monitorVolume": self.engine.volume(),
                "gain": set.gain_db, "mono": set.mono, "rumble": set.rumble, "eq": set.eq, "eqOn": set.eq_on,
            },
            "eqRange": EQ_RANGE, "maxBands": MAX_BANDS,
            "source": now.source, "cable": cable.map(|c| c.0),
            "online": { "url": Online::url(&self.handle), "playing": playing },
            "bot": self.bot.state(),
            "now": now.album,
            "song": song.map(|s| {
                let mut v = json!(s);
                v["track"] = json!(now.album.as_ref().and_then(|a| a.find(&s.title)));
                v
            }),
            "songId": self.option("songId", true), "autoRecord": self.option("autoRecord", true),
            "postSongs": self.bot.post_songs(),
            "camera": self.camera.on(), "flipCamera": self.camera.flip.load(Relaxed),
            "guildId": self.settings.get::<String>("guildId"), "voiceId": self.settings.get::<String>("voiceId"),
            "announceId": self.settings.get::<String>("announceId"),
        })
    }

    fn set_options(&self, options: Map<String, Value>) -> Result<()> {
        for (key, v) in options {
            let on = v.as_bool().unwrap_or(false);
            match key.as_str() {
                "songId" => self.forget_song(),
                "postSongs" => self.bot.set_post_songs(on),
                "flipCamera" => self.camera.flip.store(on, Relaxed),
                "autoRecord" => {}
                _ => bail!("Unknown option {key}"),
            }
            self.settings.set(&key, on)?;
        }
        Ok(())
    }

    /// Runs one request. Most answer with the new state.
    pub async fn call(&self, method: &str, args: &[Value]) -> Result<Value> {
        match method {
            "state" => {}

            "set_audio" => self.set_audio(arg(args, 0)?)?,
            "refresh_devices" => self.refresh()?,
            "set_source" => self.set_source(arg(args, 0)?).await?,

            "search" => {
                let query: String = arg(args, 0)?;
                let (artists, albums) = tokio::join!(catalog::search_artists(&query), catalog::search_albums(&query));
                return Ok(json!({ "artists": artists.unwrap_or_default(), "albums": albums? }));
            }
            "artist" => return catalog::artist_albums(&arg::<String>(args, 0)?).await,
            "album" => return Ok(json!(self.album(&arg::<String>(args, 0)?).await?)),
            "records" => return Ok(self.records.list()),
            "remove_record" => {
                self.remove_record(&arg::<String>(args, 0)?).await?;
                return Ok(self.records.list());
            }
            "wrong_record" => {
                let id = self.now.lock().album.as_ref().map(|a| a.id.clone());
                if let Some(id) = id {
                    self.remove_record(&id).await?;
                }
            }
            "put_on" => self.put_on(self.album(&arg::<String>(args, 0)?).await?).await?,
            "put_on_manual" => {
                let text: String = arg(args, 0)?;
                if text.trim().is_empty() {
                    bail!("Type an artist and album first.");
                }
                self.put_on(Album::manual(text.trim())).await?;
            }
            "take_off" => self.take_off().await?,
            "set_options" => self.set_options(arg(args, 0)?)?,

            "online_open" => {
                let cable = self.engine.devices.lock().cable();
                Online::open(&self.handle, &arg::<String>(args, 0)?, cable.as_ref().map(|c| c.1.as_str()))?;
            }
            "online_place" => {
                Online::place(&self.handle, arg::<Option<Place>>(args, 0)?)?;
                return Ok(Value::Null);
            }
            "online_run" => Online::run(&self.handle, &arg::<String>(args, 0)?)?,
            "online_close" => self.online.close(&self.handle)?,
            "open_mixer" => open_outside("ms-settings:apps-volume"),
            "open_cable_site" => open_outside("https://vb-audio.com/Cable/"),

            "set_camera" => {
                if arg(args, 0)? {
                    let window = self.handle.get_window("main").context("The app is closing.")?;
                    self.camera.start(window.hwnd()?.0 as isize)?;
                } else {
                    self.camera.stop();
                }
            }

            "save_token" => {
                let token: String = arg(args, 0)?;
                let token = token.trim();
                if token.is_empty() {
                    bail!("Paste a bot token first.");
                }
                storage::save_token(token)?;
                self.bot.connect(token.to_owned()).await;
            }
            "reconnect" => {
                self.bot.connect(storage::load_token().context("Add a bot token first.")?).await;
            }
            "set_channels" => {
                for (i, key) in ["guildId", "voiceId", "announceId"].into_iter().enumerate() {
                    self.settings.set(key, arg::<Option<String>>(args, i)?)?;
                }
                self.bot.set_announce(arg::<Option<String>>(args, 2)?.as_deref());
            }
            "go_live" => self.bot.go_live(&arg::<String>(args, 0)?).await?,
            "stop" => self.bot.stop().await,
            "set_muted" => self.bot.set_muted(arg(args, 0)?),
            _ => bail!("Unknown request {method}"),
        }
        Ok(self.state())
    }
}

/// Opens one of the app's own fixed links in Windows.
fn open_outside(link: &'static str) {
    use windows::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    use windows::core::{HSTRING, w};
    // SAFETY: both strings outlive the call.
    unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(link), None, None, SW_SHOWNORMAL) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, artist: &str) -> Song {
        Song { title: title.into(), artist: artist.into(), ..Default::default() }
    }

    fn playing(album: Option<Album>) -> Now {
        Now { album, ..Default::default() }
    }

    fn post() -> Option<Album> {
        let tracks = vec![catalog::Track { title: "Hyperballad".into(), seconds: 321 }];
        Some(Album { tracks, ..Album::manual("Björk - Post") })
    }

    #[test]
    fn doubts_a_song_that_is_not_on_the_record_until_heard_twice() {
        let mut now = playing(post());
        assert!(now.accept(&song("Hyperballad", "Björk")));
        assert!(!now.accept(&song("Hyperballad", "Björk")), "the same song again is no change");
        assert!(!now.accept(&song("Money", "Pink Floyd")));
        assert!(now.accept(&song("Money", "Pink Floyd")));
        assert_eq!([now.missed(), now.missed(), now.missed()], [false, false, true]);
    }

    #[test]
    fn changes_the_record_only_when_it_has_to() {
        let mut now = playing(post());
        assert!(!now.needs_new_record(&song("Hyperballad", "Björk")));
        assert!(!now.needs_new_record(&song("Jóga", "Björk")), "could be a bonus track");
        assert!(now.needs_new_record(&song("Jóga", "Björk")));
        assert!(now.needs_new_record(&song("Money", "Pink Floyd")));
        assert!(playing(None).needs_new_record(&song("Money", "Pink Floyd")));
    }
}
