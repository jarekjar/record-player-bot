//! The Discord side: login, voice streaming, announcements, and chat commands.

use crate::catalog::{self, Album, Song};
use crate::dsp::{Frame, RATE};
use crate::storage::now;
use anyhow::{Context as _, Result, bail};
use futures::StreamExt;
use parking_lot::Mutex;
use serenity::all::*;
use serenity::async_trait;
use songbird::driver::Bitrate;
use songbird::input::core::io::MediaSource;
use songbird::input::{Input, RawAdapter};
use songbird::{CoreEvent, Event as VoiceEvent, EventContext, Songbird};
use std::io::{self, Read, Seek, SeekFrom};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

type Feed = Arc<dyn Fn(&mut [Frame]) + Send + Sync>;

/// Endless PCM from the audio engine, 20 ms at a time. Silence if starved.
struct LineIn {
    feed: Feed,
    muted: Arc<AtomicBool>,
    gain: f32,
    ready: Vec<u8>,
    used: usize,
}

impl LineIn {
    fn input(feed: Feed, muted: Arc<AtomicBool>) -> Input {
        let source = Self { feed, muted, gain: 0.0, ready: vec![], used: 0 };
        RawAdapter::new(source, RATE as u32, 2).into()
    }
}

impl Read for LineIn {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.used == self.ready.len() {
            let mut x = [[0f32; 2]; 960];
            (self.feed)(&mut x);
            let target = if self.muted.load(Relaxed) { 0.0 } else { 1.0 };
            let step = (target - self.gain) / x.len() as f32;
            self.ready.clear();
            self.used = 0;
            for s in x.iter().flat_map(|f| {
                self.gain += step;
                f.map(|s| s * self.gain)
            }) {
                self.ready.extend(s.to_le_bytes());
            }
            self.gain = target;
        }
        let n = buf.len().min(self.ready.len() - self.used);
        buf[..n].copy_from_slice(&self.ready[self.used..self.used + n]);
        self.used += n;
        Ok(n)
    }
}

impl Seek for LineIn {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

impl MediaSource for LineIn {
    fn is_seekable(&self) -> bool {
        false
    }
    fn byte_len(&self) -> Option<u64> {
        None
    }
}

#[derive(Debug, PartialEq)]
enum Post {
    Nothing,
    New,
    Edit,
}

#[derive(Clone, Copy, Default, PartialEq)]
pub enum Status {
    #[default]
    Offline,
    Connecting,
    Online,
    Error,
}

#[derive(Default)]
struct Inner {
    status: Status,
    error: Option<String>,
    chat_commands: bool,
    ctx: Option<Context>,
    album: Option<Album>,
    song: Option<Song>,
    post_songs: bool,
    announce_id: Option<u64>,
    since: Option<f64>,
    channel: Option<(GuildId, ChannelId, String)>,
    reconnecting: bool,
    /// The record last posted, if any since going live.
    announced: Option<Option<String>>,
    /// The "Now spinning" post, edited as songs change, and the song it shows.
    message: Option<(ChannelId, MessageId)>,
    message_song: Option<String>,
}

impl Inner {
    /// What a new song means for the post.
    fn song_post(&self) -> Post {
        match &self.song {
            Some(s) if self.message_song.as_ref() != Some(&s.title) => {
                if self.message.is_none() || (self.post_songs && self.message_song.is_some()) {
                    Post::New
                } else {
                    Post::Edit
                }
            }
            _ => Post::Nothing,
        }
    }

    /// Whether a change of record needs a new post.
    fn album_post(&mut self) -> bool {
        let id = self.album.as_ref().map(|a| a.id.clone());
        if self.announced.as_ref() == Some(&id) {
            return false;
        }
        self.announced = Some(id);
        (self.message, self.message_song) = (None, None);
        self.album.is_some()
    }

    fn posted(&mut self, message: &Message) {
        self.message = Some((message.channel_id, message.id));
        self.message_song = self.song.as_ref().map(|s| s.title.clone());
    }

    /// What's spinning: the song once it's known, until then the record.
    fn embed(&self) -> CreateEmbed {
        let (title, lines) = describe(self.album.as_ref(), self.song.as_ref());
        let album_art = self.album.as_ref().map(|a| &a.art).filter(|a| !a.is_empty());
        let art = album_art.or(self.song.as_ref().map(|s| &s.art)).filter(|a| a.starts_with("http"));
        let mut embed =
            CreateEmbed::new().title(cut(&title, 256)).color(0xF1C40F).author(CreateEmbedAuthor::new("Now spinning"));
        if !lines.is_empty() {
            embed = embed.description(lines);
        }
        match art {
            Some(art) => embed.image(art),
            None => embed,
        }
    }

    /// Discord only lets bots set text here, not artwork.
    fn activity(&self) -> ActivityData {
        let (title, artist) = match (&self.song, &self.album) {
            (Some(s), _) => (s.title.as_str(), s.artist.as_str()),
            (None, Some(a)) => (a.title.as_str(), a.artist.as_str()),
            _ => ("a record", ""),
        };
        let name = [title, artist].into_iter().filter(|p| !p.is_empty()).collect::<Vec<_>>().join(" — ");
        let mut activity = ActivityData::playing(cut(&format!("Spinning {name}"), 128));
        activity.state = self.song.as_ref().and(self.album.as_ref()).map(|a| cut(&a.title, 128));
        activity
    }
}

fn describe(album: Option<&Album>, song: Option<&Song>) -> (String, String) {
    let (title, artist, record) = match (song, album) {
        (Some(s), a) => (&s.title, &s.artist, a.map(|a| a.title.as_str()).unwrap_or_default()),
        (None, Some(a)) => (&a.title, &a.artist, ""),
        (None, None) => return ("A record".into(), String::new()),
    };
    let lines: Vec<&str> = [artist, record].into_iter().filter(|l| !l.is_empty()).collect();
    (title.clone(), lines.join("\n"))
}

fn cut(text: &str, limit: usize) -> String {
    text.chars().take(limit).collect()
}

pub struct Bot {
    inner: Mutex<Inner>,
    voice: Arc<Songbird>,
    muted: Arc<AtomicBool>,
    engine: Arc<crate::audio::Engine>,
    task: tokio::sync::Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Called when someone picks a record from chat.
    pub on_album: OnceLock<Box<dyn Fn(Album) + Send + Sync>>,
}

impl Bot {
    pub fn new(engine: Arc<crate::audio::Engine>, announce_id: Option<String>, post_songs: bool) -> Arc<Self> {
        let announce_id = announce_id.and_then(|id| id.parse().ok());
        Arc::new(Self {
            inner: Mutex::new(Inner { announce_id, post_songs, chat_commands: true, ..Default::default() }),
            voice: Songbird::serenity(),
            muted: Arc::default(),
            engine,
            task: Default::default(),
            on_album: OnceLock::new(),
        })
    }

    pub fn live(&self) -> bool {
        self.inner.lock().since.is_some()
    }

    pub fn post_songs(&self) -> bool {
        self.inner.lock().post_songs
    }

    pub fn set_post_songs(&self, on: bool) {
        self.inner.lock().post_songs = on;
    }

    pub fn set_announce(&self, id: Option<&str>) {
        self.inner.lock().announce_id = id.and_then(|id| id.parse().ok());
    }

    pub fn set_muted(&self, muted: bool) {
        self.muted.store(muted, Relaxed);
    }

    fn ctx(&self) -> Result<Context> {
        self.inner.lock().ctx.clone().context("Discord isn't connected.")
    }

    // Connection

    pub async fn connect(self: &Arc<Self>, token: String) {
        let mut task = self.task.lock().await;
        if let Some(old) = task.take() {
            self.stop().await;
            old.abort();
            let _ = old.await;
        }
        {
            let mut s = self.inner.lock();
            (s.status, s.error, s.ctx) = (Status::Connecting, None, None);
        }
        let bot = self.clone();
        *task = Some(tokio::spawn(async move {
            let error = bot.run(&token).await.err().map(|e| e.to_string());
            bot.engine.set_discord(false);
            let mut s = bot.inner.lock();
            s.status = if error.is_some() { Status::Error } else { Status::Offline };
            (s.error, s.ctx, s.since) = (error, None, None);
        }));
    }

    async fn run(self: &Arc<Self>, token: &str) -> Result<()> {
        match Http::new(token).get_current_user().await {
            Err(serenity::Error::Http(e)) if e.status_code() == Some(StatusCode::UNAUTHORIZED) => {
                bail!("Discord rejected the bot token.")
            }
            Err(e) => bail!("Couldn't reach Discord. ({e})"),
            Ok(_) => {}
        }
        for chat in [true, false] {
            self.inner.lock().chat_commands = chat;
            let mut intents = GatewayIntents::non_privileged();
            intents.set(GatewayIntents::MESSAGE_CONTENT, chat);
            let mut client = songbird::serenity::register_with(
                Client::builder(token, intents).event_handler(Handler(self.clone())),
                self.voice.clone(),
            )
            .await?;
            match client.start().await {
                Err(serenity::Error::Gateway(GatewayError::DisallowedGatewayIntents)) => {
                    log::warn!("Message Content intent is off; chat commands disabled");
                }
                Err(e) => bail!("Couldn't stay connected to Discord. ({e})"),
                Ok(()) => return Ok(()),
            }
        }
        bail!("Discord refused the connection.")
    }

    pub async fn close(&self) {
        self.stop().await;
        if let Ok(ctx) = self.ctx() {
            ctx.shard.shutdown_clean();
        }
    }

    // Streaming

    pub async fn go_live(self: &Arc<Self>, channel: &str) -> Result<()> {
        let id = ChannelId::new(channel.parse().ok().filter(|n| *n != 0).context("Pick a voice channel first.")?);
        let ctx = self.ctx()?;
        let (guild, name, bitrate) = {
            let me = ctx.cache.current_user().id;
            let guild = ctx.cache.guilds().into_iter().find_map(|g| {
                let g = ctx.cache.guild(g)?;
                let c = g.channels.get(&id)?;
                let allowed = g.members.get(&me).map(|m| g.user_permissions_in(c, m));
                let ok = allowed.is_none_or(|p| p.contains(Permissions::CONNECT | Permissions::SPEAK));
                Some((g.id, c.name.clone(), c.bitrate.unwrap_or(64_000), ok))
            });
            let (guild, name, bitrate, ok) = guild.context("That voice channel isn't available.")?;
            if !ok {
                bail!("The bot needs Connect and Speak permission in {name}.");
            }
            (guild, name, bitrate)
        };
        if !self.engine.input_ok() {
            bail!("No audio is coming in. Pick a working input first.");
        }

        let elsewhere = self.inner.lock().channel.as_ref().map(|c| c.0).filter(|g| *g != guild);
        if let Some(other) = elsewhere {
            let _ = self.voice.remove(other).await;
        }
        let join = tokio::time::timeout(Duration::from_secs(20), self.voice.join(guild, id));
        let call = match join.await {
            Ok(Ok(call)) => call,
            failed => {
                let _ = self.voice.remove(guild).await;
                match failed {
                    Ok(Err(e)) => bail!("Couldn't join {name}. ({e})"),
                    _ => bail!("Discord took too long to respond."),
                }
            }
        };
        {
            let mut call = call.lock().await;
            let _ = call.deafen(true).await;
            call.remove_all_global_events();
            for event in [CoreEvent::DriverConnect, CoreEvent::DriverReconnect, CoreEvent::DriverDisconnect] {
                call.add_global_event(VoiceEvent::Core(event), VoiceWatch(self.clone()));
            }
            call.set_bitrate(Bitrate::Bits(bitrate.clamp(128_000, 384_000) as i32));
            self.engine.set_discord(true);
            call.play_only_input(LineIn::input(Arc::new(self.engine.discord_feed()), self.muted.clone()));
        }
        {
            let mut s = self.inner.lock();
            (s.channel, s.reconnecting) = (Some((guild, id, name)), false);
            if s.since.is_none() {
                s.since = Some(now());
                (s.announced, s.message, s.message_song) = (None, None, None);
            }
        }
        self.show_album(true).await
    }

    pub async fn stop(&self) {
        self.engine.set_discord(false);
        self.muted.store(false, Relaxed);
        let (channel, ctx) = {
            let mut s = self.inner.lock();
            s.since = None;
            (s.channel.take(), s.ctx.clone())
        };
        if let Some((guild, ..)) = channel {
            let _ = self.voice.remove(guild).await;
        }
        if let Some(ctx) = ctx {
            ctx.set_presence(None, OnlineStatus::Online);
        }
    }

    // What's playing

    pub async fn set_album(&self, album: Option<Album>) -> Result<()> {
        {
            let mut s = self.inner.lock();
            (s.album, s.song) = (album, None);
        }
        if self.live() { self.show_album(true).await } else { Ok(()) }
    }

    pub async fn set_song(&self, song: Option<Song>) -> Result<()> {
        self.inner.lock().song = song;
        if self.live() { self.show_song().await } else { Ok(()) }
    }

    fn show_status(&self) {
        let s = self.inner.lock();
        if let Some(ctx) = &s.ctx {
            ctx.set_presence(Some(s.activity()), OnlineStatus::Online);
        }
    }

    async fn show_album(&self, announce: bool) -> Result<()> {
        self.show_status();
        if self.inner.lock().album_post() && announce { self.post().await } else { Ok(()) }
    }

    async fn show_song(&self) -> Result<()> {
        self.show_status();
        let (action, embed, message) = {
            let s = self.inner.lock();
            (s.song_post(), s.embed(), s.message)
        };
        match (action, message) {
            (Post::New, _) => self.post().await,
            (Post::Edit, Some((channel, id))) => {
                let edit = channel.edit_message(self.ctx()?, id, EditMessage::new().embed(embed)).await;
                let mut s = self.inner.lock();
                match edit {
                    Ok(m) => s.posted(&m),
                    Err(e) => {
                        // For example, someone deleted the post.
                        log::warn!("Updating the post: {e}");
                        (s.message, s.message_song) = (None, None);
                    }
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn post(&self) -> Result<()> {
        let (channel, embed) = {
            let s = self.inner.lock();
            (s.announce_id.filter(|id| *id != 0).map(ChannelId::new), s.embed())
        };
        let Some(channel) = channel else { return Ok(()) };
        let sent = channel.send_message(self.ctx()?, CreateMessage::new().embed(embed)).await;
        let message = sent.context("Streaming, but couldn't post in the text channel.")?;
        self.inner.lock().posted(&message);
        Ok(())
    }

    // Chat commands

    async fn put_on_from_chat(&self, album: Album) {
        {
            let mut s = self.inner.lock();
            (s.album, s.song) = (Some(album.clone()), None);
        }
        if let Some(tell) = self.on_album.get() {
            tell(album);
        }
        let _ = self.show_album(false).await; // the chat reply already shows it
    }

    async fn command(self: &Arc<Self>, ctx: &Context, m: &Message) -> Result<()> {
        let (name, query) = m.content.split_once(char::is_whitespace).unwrap_or((&m.content, ""));
        match name {
            "!spin" => self.spin(ctx, m, query.trim()).await,
            "!nospin" => {
                let text = if self.live() {
                    self.stop().await;
                    "🛑 Stopped spinning and left the voice channel."
                } else {
                    "I am not in a voice channel!"
                };
                m.reply(ctx, text).await?;
                Ok(())
            }
            "!andy" => {
                m.reply(ctx, "andy is a stinky boy").await?;
                Ok(())
            }
            _ => Ok(()),
        }
    }

    async fn spin(self: &Arc<Self>, ctx: &Context, m: &Message, query: &str) -> Result<()> {
        let channel = m
            .guild_id
            .and_then(|g| ctx.cache.guild(g).and_then(|g| g.voice_states.get(&m.author.id).and_then(|v| v.channel_id)));
        let Some(channel) = channel else {
            m.reply(ctx, "You need to be in a voice channel first!").await?;
            return Ok(());
        };
        if let Err(e) = self.go_live(&channel.to_string()).await {
            m.reply(ctx, format!("Couldn't start: {e}")).await?;
            return Ok(());
        }
        if query.is_empty() {
            m.reply(ctx, "🎵 Spinning! The record player is now streaming.").await?;
            return Ok(());
        }
        let mut albums = catalog::search_albums(query).await.unwrap_or_default();
        albums.truncate(15);
        if albums.is_empty() {
            self.put_on_from_chat(Album::manual(query)).await;
            m.reply(ctx, format!("🎶 **Now spinning:** {query}\n(Artwork not found)")).await?;
            return Ok(());
        }

        let options = albums.iter().map(|a| {
            let option = CreateSelectMenuOption::new(cut(&a.title, 100), &a.id);
            if a.artist.is_empty() { option } else { option.description(cut(&a.artist, 100)) }
        });
        let menu = CreateSelectMenu::new("album", CreateSelectMenuKind::String { options: options.collect() })
            .placeholder("Which record is it?");
        let reply = CreateMessage::new().content("🎵 Spinning!").reference_message(m).select_menu(menu);
        let mut message = m.channel_id.send_message(ctx, reply).await?;
        let mut picks =
            message.await_component_interactions(&ctx.shard).timeout(Duration::from_secs(180)).stream();
        while let Some(pick) = picks.next().await {
            if pick.user.id != m.author.id {
                let only = "Whoever put the record on gets to pick.";
                let answer = CreateInteractionResponseMessage::new().content(only).ephemeral(true);
                pick.create_response(ctx, CreateInteractionResponse::Message(answer)).await?;
                continue;
            }
            let ComponentInteractionDataKind::StringSelect { values } = &pick.data.kind else { continue };
            let Some(chosen) = albums.iter().find(|a| values.contains(&a.id)) else { continue };
            pick.defer(ctx).await?;
            let album = catalog::album(&chosen.id).await.unwrap_or_else(|_| chosen.clone());
            self.put_on_from_chat(album).await;
            let embed = self.inner.lock().embed();
            message.edit(ctx, EditMessage::new().content("").embed(embed).components(vec![])).await?;
            self.inner.lock().posted(&message);
            break;
        }
        Ok(())
    }

    pub fn state(&self) -> BotState {
        let s = self.inner.lock();
        let (mut guilds, mut name) = (vec![], None);
        if let Some(ctx) = &s.ctx {
            let me = {
                let user = ctx.cache.current_user();
                name = Some(user.display_name().to_owned());
                user.id
            };
            for id in ctx.cache.guilds() {
                guilds.extend(ctx.cache.guild(id).and_then(|g| server(&g, me)));
            }
            guilds.sort_by_key(|g: &Server| g.name.to_lowercase());
        }
        BotState {
            status: s.status,
            error: s.error.clone(),
            chat_commands: s.chat_commands,
            name,
            guilds,
            since: s.since,
            muted: self.muted.load(Relaxed),
            reconnecting: s.since.is_some() && s.reconnecting,
            live_channel: s.channel.as_ref().map(|c| c.2.clone()),
        }
    }
}

#[derive(Clone, Default, PartialEq)]
pub struct Channel {
    pub id: String,
    pub name: String,
    pub listeners: usize,
}

#[derive(Clone, Default, PartialEq)]
pub struct Server {
    pub id: String,
    pub name: String,
    pub voice: Vec<Channel>,
    pub text: Vec<Channel>,
}

#[derive(Clone, Default, PartialEq)]
pub struct BotState {
    pub status: Status,
    pub error: Option<String>,
    pub chat_commands: bool,
    pub name: Option<String>,
    pub guilds: Vec<Server>,
    /// When the stream started, if it's live.
    pub since: Option<f64>,
    pub muted: bool,
    pub reconnecting: bool,
    pub live_channel: Option<String>,
}

fn server(g: &Guild, me: UserId) -> Option<Server> {
    let member = g.members.get(&me)?;
    let mut channels: Vec<&GuildChannel> = g.channels.values().collect();
    channels.sort_by_key(|c| (c.position, c.id));
    let with = |kind, needs: Permissions| -> Vec<Channel> {
        let listeners = |id| g.voice_states.values().filter(|v| v.channel_id == Some(id)).count();
        channels
            .iter()
            .filter(|c| c.kind == kind && g.user_permissions_in(c, member).contains(needs))
            .map(|c| Channel { id: c.id.to_string(), name: c.name.clone(), listeners: listeners(c.id) })
            .collect()
    };
    Some(Server {
        id: g.id.to_string(),
        name: g.name.clone(),
        voice: with(ChannelType::Voice, Permissions::CONNECT),
        text: with(ChannelType::Text, Permissions::SEND_MESSAGES | Permissions::EMBED_LINKS),
    })
}

struct Handler(Arc<Bot>);

#[async_trait]
impl EventHandler for Handler {
    async fn ready(&self, ctx: Context, _: Ready) {
        let mut s = self.0.inner.lock();
        (s.status, s.ctx) = (Status::Online, Some(ctx));
    }

    async fn shard_stage_update(&self, _: Context, event: ShardStageUpdateEvent) {
        let mut s = self.0.inner.lock();
        if s.ctx.is_some() {
            let connected = event.new == ConnectionStage::Connected;
            s.status = if connected { Status::Online } else { Status::Connecting };
        }
    }

    async fn message(&self, ctx: Context, m: Message) {
        if m.author.bot || !m.content.starts_with('!') {
            return;
        }
        if let Err(e) = self.0.command(&ctx, &m).await {
            log::error!("Chat command: {e:#}");
        }
    }
}

/// Discord drops audio silently, so follow whether the voice connection is up.
struct VoiceWatch(Arc<Bot>);

#[async_trait]
impl songbird::EventHandler for VoiceWatch {
    async fn act(&self, event: &EventContext<'_>) -> Option<VoiceEvent> {
        let up = match event {
            EventContext::DriverDisconnect(d) => {
                log::warn!("Voice disconnected: {:?}", d.reason);
                false
            }
            _ => {
                log::info!("Voice connected");
                true
            }
        };
        self.0.inner.lock().reconnecting = !up;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    fn song(title: &str) -> Option<Song> {
        Some(Song { title: title.into(), artist: "Joe Satriani".into(), ..Default::default() })
    }

    /// What happens to the post as three songs play, with one of them recognized twice.
    fn play(post_songs: bool) -> Vec<Post> {
        let album = Album::manual("Joe Satriani - Surfing with the Alien");
        let mut s = Inner { post_songs, album: Some(album), ..Default::default() };
        assert!(s.album_post());
        assert!(!s.album_post(), "the same record is only posted once");
        s.message = Some((ChannelId::new(1), MessageId::new(1)));
        ["Ice 9", "Crushing Day", "Crushing Day"]
            .map(|title| {
                s.song = song(title);
                let post = s.song_post();
                s.message_song = Some(title.into());
                post
            })
            .into()
    }

    #[test]
    fn posts_follow_the_songs() {
        assert_eq!(play(false), [Post::Edit, Post::Edit, Post::Nothing]);
        assert_eq!(play(true), [Post::Edit, Post::New, Post::Nothing]);
    }

    #[test]
    fn describes_the_song_and_its_record() {
        let album = Album::manual("Joe Satriani - Surfing with the Alien");
        let s = Inner { album: Some(album), song: song("Ice 9"), ..Default::default() };
        let (title, lines) = describe(s.album.as_ref(), s.song.as_ref());
        assert_eq!((title.as_str(), lines.as_str()), ("Ice 9", "Joe Satriani\nSurfing with the Alien"));
        let activity = s.activity();
        assert_eq!(activity.name, "Spinning Ice 9 — Joe Satriani");
        assert_eq!(activity.state.as_deref(), Some("Surfing with the Alien"));
    }

    /// The voice driver must accept our stream, and pull it in real-time steps rather than far ahead.
    #[tokio::test]
    async fn the_voice_driver_can_play_the_line_in() {
        let reads = Arc::new(AtomicUsize::new(0));
        let feed: Feed = {
            let reads = reads.clone();
            Arc::new(move |out| {
                reads.fetch_add(1, Relaxed);
                out.fill([0.5, -0.5]);
            })
        };
        let input = LineIn::input(feed, Arc::default());
        let playable = input
            .make_playable_async(songbird::input::codecs::get_codec_registry(), songbird::input::codecs::get_probe())
            .await
            .unwrap();
        let Input::Live(songbird::input::LiveInput::Parsed(mut parsed), _) = playable else { panic!("not parsed") };
        let mut frames = 0;
        let mut last = [0.0; 2];
        while frames < RATE {
            let packet = parsed.format.next_packet().unwrap();
            let decoded = parsed.decoder.decode(&packet).unwrap();
            let mut samples = songbird::input::core::audio::SampleBuffer::<f32>::new(
                decoded.capacity() as u64,
                *decoded.spec(),
            );
            samples.copy_interleaved_ref(decoded);
            frames += samples.samples().len() / 2;
            last.copy_from_slice(&samples.samples()[samples.samples().len() - 2..]);
        }
        assert_eq!(last, [0.5, -0.5]);
        let ahead = reads.load(Relaxed) as i64 * 960 - frames as i64;
        assert!(ahead < 4800, "{ahead} frames read ahead");
    }
}
