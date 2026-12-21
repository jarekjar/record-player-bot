//! Ties the parts together, and does everything the window can ask for.

use crate::audio::{Engine, Levels};
use crate::camera::Camera;
use crate::catalog::{self, Album, Artist, Song};
use crate::discord::{Bot, BotState};
use crate::dsp::{self, Band, MAX_BANDS, octave_bands};
use crate::online::{Online, Playing};
use crate::player::Player;
use crate::shazam;
use crate::storage::{self, Entry, Records, Settings};
use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Source {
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

/// One turn of a control in the sound panels.
pub enum Audio {
    Gain(f64),
    Eq(Vec<Band>),
    EqOn(bool),
    Mono(bool),
    Rumble(bool),
    Declick(bool),
    Volume(f64),
    Input(String),
    Output(String),
    Monitor(bool),
}

/// Everything the window shows, copied out so that drawing never waits for the rest of the app.
#[derive(Clone, Default, PartialEq)]
pub struct State {
    pub player: Player,
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub input: Option<String>,
    pub output: Option<String>,
    pub input_error: Option<String>,
    pub output_error: Option<String>,
    pub monitor: bool,
    pub volume: f64,
    pub gain: f64,
    pub mono: bool,
    pub rumble: bool,
    pub declick: bool,
    pub eq_on: bool,
    pub eq: Vec<Band>,
    pub source: Source,
    /// Whether a virtual audio cable is installed.
    pub cable: bool,
    pub playing: Option<Playing>,
    pub bot: BotState,
    pub now: Option<Album>,
    pub song: Option<Song>,
    /// Where the song is in the record's tracklist, if it's on it.
    pub track: Option<usize>,
    pub song_id: bool,
    pub auto_record: bool,
    pub three_d: bool,
    pub post_songs: bool,
    pub camera: bool,
    pub flip_camera: bool,
    pub guild_id: Option<String>,
    pub voice_id: Option<String>,
    pub announce_id: Option<String>,
}

pub struct App {
    engine: Arc<Engine>,
    settings: Settings,
    records: Records,
    bot: Arc<Bot>,
    camera: Camera,
    pub online: Online,
    now: Mutex<Now>,
}

impl App {
    pub fn new() -> Arc<Self> {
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
                declick: on("declick", false),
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
        Arc::new(Self { engine, settings, records, bot, camera, online, now })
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

    pub fn refresh(&self) -> Result<()> {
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

    pub async fn set_source(&self, source: Source) -> Result<()> {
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

    pub fn set_audio(&self, change: Audio) -> Result<()> {
        let (input_key, gain_key) = self.now.lock().source.keys();
        match change {
            Audio::Gain(gain) => {
                self.engine.change(|s| s.gain_db = gain);
                self.settings.set(gain_key, gain)
            }
            Audio::Eq(bands) => {
                let bands: Vec<Band> = bands.into_iter().take(MAX_BANDS).map(Band::clamped).collect();
                self.engine.change(|s| s.eq = bands.clone());
                self.settings.set("bands", bands)
            }
            Audio::EqOn(on) => {
                self.engine.change(|s| s.eq_on = on);
                self.settings.set("eqOn", on)
            }
            Audio::Mono(on) => {
                self.engine.change(|s| s.mono = on);
                self.settings.set("mono", on)
            }
            Audio::Rumble(on) => {
                self.engine.change(|s| s.rumble = on);
                self.settings.set("rumble", on)
            }
            Audio::Declick(on) => {
                self.engine.change(|s| s.declick = on);
                self.settings.set("declick", on)
            }
            Audio::Volume(volume) => {
                self.engine.set_volume(volume as f32);
                self.settings.set("monitorVolume", volume)
            }
            Audio::Input(name) => {
                self.settings.set(input_key, name)?;
                self.open_input();
                Ok(())
            }
            Audio::Output(name) => {
                self.settings.set("output", name)?;
                if self.engine.monitoring() { self.set_monitor(true) } else { Ok(()) }
            }
            // Not saved, so the app never starts already playing through the speakers.
            Audio::Monitor(on) => self.set_monitor(on),
        }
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

    pub async fn album(&self, id: &str) -> Result<Album> {
        match self.records.get(id) {
            Some(album) => Ok(album),
            None => catalog::album(id).await,
        }
    }

    /// A record chosen by the user.
    pub async fn put_on(&self, album: Album) -> Result<()> {
        self.mark_wrong(&album.id, false)?;
        self.set_source(Source::Deck).await?;
        self.forget_song();
        self.played(album.clone());
        self.bot.set_album(Some(album)).await
    }

    pub async fn take_off(&self) -> Result<()> {
        {
            let mut now = self.now.lock();
            now.taken_off = now.album.take().map(|a| a.id);
        }
        self.forget_song();
        self.bot.set_album(None).await
    }

    pub async fn remove_record(&self, id: &str) -> Result<()> {
        self.records.remove(id)?;
        self.mark_wrong(id, true)?;
        if self.now.lock().album.as_ref().is_some_and(|a| a.id == id) {
            self.take_off().await?;
        }
        Ok(())
    }

    pub async fn wrong_record(&self) -> Result<()> {
        let id = self.now.lock().album.as_ref().map(|a| a.id.clone());
        match id {
            Some(id) => self.remove_record(&id).await,
            None => Ok(()),
        }
    }

    pub async fn put_on_manual(&self, text: &str) -> Result<()> {
        if text.trim().is_empty() {
            bail!("Type an artist and album first.");
        }
        self.put_on(Album::manual(text.trim())).await
    }

    pub fn records(&self) -> Vec<Entry> {
        self.records.recent()
    }

    pub async fn search(&self, query: &str) -> Result<(Vec<Artist>, Vec<Album>)> {
        let (artists, albums) = tokio::join!(catalog::search_artists(query), catalog::search_albums(query));
        Ok((artists.unwrap_or_default(), albums?))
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
            if !self.online.is_open() {
                was_playing = false;
                continue;
            }
            let playing = self.online.playing.lock().clone().filter(|p| p.playing && !p.silent);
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

    // The window

    pub fn levels(&self) -> Option<Levels> {
        self.engine.levels()
    }

    pub fn state(&self) -> State {
        let (set, input) = (self.engine.settings(), self.input());
        let devices = self.engine.devices.lock().clone();
        let now = self.now.lock();
        let song = now.song.clone().filter(|_| now.source == Source::Online || self.option("songId", true));
        State {
            cable: devices.cable().is_some(),
            inputs: devices.inputs,
            outputs: devices.outputs,
            player: Player::named(&self.settings.get::<String>("player").unwrap_or_default()),
            input,
            output: self.output(),
            input_error: self.engine.input_error(),
            output_error: self.engine.output_error(),
            monitor: self.engine.monitoring(),
            volume: f64::from(self.engine.volume()),
            gain: set.gain_db,
            mono: set.mono,
            rumble: set.rumble,
            declick: set.declick,
            eq_on: set.eq_on,
            eq: set.eq,
            source: now.source,
            playing: self.online.playing.lock().clone(),
            bot: self.bot.state(),
            track: song.as_ref().and_then(|s| now.album.as_ref()?.find(&s.title)),
            song,
            now: now.album.clone(),
            song_id: self.option("songId", true),
            auto_record: self.option("autoRecord", true),
            three_d: self.option("threeD", true),
            post_songs: self.bot.post_songs(),
            camera: self.camera.on(),
            flip_camera: self.camera.flip.load(Relaxed),
            guild_id: self.settings.get("guildId"),
            voice_id: self.settings.get("voiceId"),
            announce_id: self.settings.get("announceId"),
        }
    }

    pub fn set_player(&self, player: Player) -> Result<()> {
        self.settings.set("player", player.words().key)
    }

    pub fn set_option(&self, key: &str, on: bool) -> Result<()> {
        match key {
            "songId" => self.forget_song(),
            "postSongs" => self.bot.set_post_songs(on),
            "flipCamera" => self.camera.flip.store(on, Relaxed),
            _ => {}
        }
        self.settings.set(key, on)
    }

    /// The output that sites should play to.
    pub fn cable_output(&self) -> Option<String> {
        self.engine.devices.lock().cable().map(|c| c.1)
    }

    /// Shows a window as a webcam, or stops.
    pub fn set_camera(&self, window: Option<isize>) -> Result<()> {
        match window {
            Some(hwnd) => self.camera.start(hwnd),
            None => {
                self.camera.stop();
                Ok(())
            }
        }
    }

    pub async fn save_token(&self, token: &str) -> Result<()> {
        let token = token.trim();
        if token.is_empty() {
            bail!("Paste a bot token first.");
        }
        storage::save_token(token)?;
        self.bot.connect(token.to_owned()).await;
        Ok(())
    }

    pub async fn reconnect(&self) -> Result<()> {
        self.bot.connect(storage::load_token().context("Add a bot token first.")?).await;
        Ok(())
    }

    pub fn set_channels(&self, guild: Option<String>, voice: Option<String>, announce: Option<String>) -> Result<()> {
        self.bot.set_announce(announce.as_deref());
        self.settings.set("guildId", guild)?;
        self.settings.set("voiceId", voice)?;
        self.settings.set("announceId", announce)
    }

    pub async fn go_live(&self, channel: &str) -> Result<()> {
        self.bot.go_live(channel).await
    }

    pub async fn stop(&self) {
        self.bot.stop().await;
    }

    pub fn set_muted(&self, muted: bool) {
        self.bot.set_muted(muted);
    }
}

/// Opens one of the app's own fixed links in Windows.
pub fn open_outside(link: &'static str) {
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
