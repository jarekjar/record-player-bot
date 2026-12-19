"""The Discord side: login, voice streaming, announcements, and chat commands."""

import asyncio
import logging
import threading
import time

import discord
import numpy as np
from discord.ext import commands

from . import catalog

log = logging.getLogger(__name__)


class LineInSource(discord.AudioSource):
    """20 ms PCM frames from the audio engine. Never ends; silence if starved."""

    def __init__(self, service):
        self.service = service
        self.gain = 0.0

    def read(self):
        x = self.service.engine.discord_buffer.read(960)
        target = 0.0 if self.service.muted else 1.0
        x = x * np.linspace(self.gain, target, 960, dtype=np.float32)[:, None]
        self.gain = target
        return (np.clip(x, -1, 1) * 32767).astype("<i2").tobytes()

    def is_opus(self):
        return False


class BotService:
    def __init__(self, engine, on_album):
        self.engine = engine
        self.on_album = on_album  # called when someone picks a record from chat
        self.status = "offline"  # offline | connecting | online | error
        self.error = None
        self.chat_commands = True
        self.bot = None
        self.album = None
        self.song = None
        self.post_songs = False
        self.announce_id = None
        self.muted = False
        self.since = None
        self._announced = None
        self._message = None  # the "Now spinning" post, edited as songs change
        self._message_song = None
        self._task = None
        self.loop = asyncio.new_event_loop()
        threading.Thread(target=self.loop.run_forever, name="discord", daemon=True).start()

    def _submit(self, coro, timeout=25):
        future = asyncio.run_coroutine_threadsafe(coro, self.loop)
        try:
            return future.result(timeout)
        except TimeoutError:
            future.cancel()
            raise RuntimeError("Discord took too long to respond.") from None

    # Called from the UI thread

    def connect(self, token):
        self._submit(self._connect(token))

    def go_live(self, channel_id):
        self._submit(self._go_live(int(channel_id)))

    def stop(self):
        self._submit(self._stop())

    def set_album(self, album):
        self.album, self.song = album, None
        if self.live:
            self._submit(self._show_album())

    def set_song(self, song):
        self.song = song
        if self.live:
            self._submit(self._show_song())

    def close(self):
        async def shut():
            if self.bot:
                await self.bot.close()
        try:
            self._submit(shut(), 5)
        except Exception as e:
            log.warning("Closing Discord: %s", e)

    # Connection

    async def _connect(self, token):
        if self._task:
            await self._stop()
            self._task.cancel()
            await asyncio.gather(self._task, return_exceptions=True)
        self.status, self.error = "connecting", None
        self._task = asyncio.create_task(self._run(token))

    async def _run(self, token):
        try:
            for chat in (True, False):
                self.chat_commands = chat
                self.bot = self._make_bot(chat)
                try:
                    async with self.bot:
                        await self.bot.start(token)
                    break
                except discord.PrivilegedIntentsRequired:
                    log.warning("Message Content intent is off; chat commands disabled")
            self.status = "offline"
        except discord.LoginFailure:
            self.status, self.error = "error", "Discord rejected the bot token."
        except asyncio.CancelledError:
            raise
        except Exception as e:
            log.exception("Discord connection failed")
            self.status, self.error = "error", f"Couldn't reach Discord. ({e})"
        finally:
            self.since = None
            self.engine.discord_on = False

    def _make_bot(self, chat):
        intents = discord.Intents.default()
        intents.message_content = chat
        bot = commands.Bot(command_prefix="!", intents=intents)

        @bot.event
        async def on_ready():
            self.status = "online"

        @bot.event
        async def on_resumed():
            self.status = "online"

        @bot.event
        async def on_disconnect():
            if self.status == "online":
                self.status = "connecting"

        if chat:
            self._add_commands(bot)
        return bot

    # Streaming

    @property
    def live(self):
        return self.since is not None

    def _voice(self):
        if not self.bot:
            return None
        return next((v for v in self.bot.voice_clients if v.is_connected()), None)

    async def _go_live(self, channel_id):
        channel = self.bot and self.bot.get_channel(channel_id)
        if not isinstance(channel, (discord.VoiceChannel, discord.StageChannel)):
            raise RuntimeError("That voice channel isn't available.")
        allowed = channel.permissions_for(channel.guild.me)
        if not (allowed.connect and allowed.speak):
            raise RuntimeError(f"The bot needs Connect and Speak permission in {channel.name}.")
        if not self.engine.input_ok:
            raise RuntimeError("No audio is coming in. Pick a working input first.")

        for other in list(self.bot.voice_clients):
            if other.guild.id != channel.guild.id:
                await other.disconnect(force=True)
        vc = channel.guild.voice_client
        if vc and not vc.is_connected():
            await vc.disconnect(force=True)
            vc = None
        if vc and vc.channel.id != channel.id:
            await vc.move_to(channel)
        elif not vc:
            vc = await channel.connect(timeout=15, self_deaf=True)
        if vc.is_playing():
            vc.stop()
        self.engine.discord_buffer.clear()
        self.engine.discord_on = True
        vc.play(
            LineInSource(self), application="audio", signal_type="music", bandwidth="full",
            bitrate=min(384, max(128, channel.bitrate // 1000)),
            after=lambda e: e and log.error("Playback: %s", e),
        )
        asyncio.create_task(self._log_health(vc))
        if not self.live:
            self.since = time.time()
            self._announced = self._message = self._message_song = None
        await self._show_album()

    async def _log_health(self, vc):
        """Discord drops audio silently, so record whether it is being sent and encrypted."""
        await asyncio.sleep(6)
        connection = vc._connection
        session = connection.dave_session
        stats = session and session.get_encryption_stats()
        log.info("Voice: playing=%s, buffer=%d frames, encryption v%s ready=%s, %s packets ok, %s failed",
                 vc.is_playing(), self.engine.discord_buffer.level, connection.dave_protocol_version,
                 connection.can_encrypt, stats and stats.successes, stats and stats.failures)

    async def _stop(self):
        self.engine.discord_on = False
        self.since = None
        self.muted = False
        if self.bot and self.bot.is_ready():
            for vc in list(self.bot.voice_clients):
                await vc.disconnect(force=True)
            await self.bot.change_presence(activity=None)

    def _embed(self):
        """What's spinning: the song once it's known, until then the record."""
        song, album = self.song, self.album
        main = song or album
        lines = [main["artist"], album["title"] if song and album else ""]
        embed = discord.Embed(title=main["title"][:256], color=discord.Color.gold(),
                              description="\n".join(x for x in lines if x) or None)
        embed.set_author(name="Now spinning")
        art = (album or {}).get("art") or main.get("art")
        if art:
            embed.set_image(url=art)
        return embed

    async def _show_status(self):
        """Discord only lets bots set text here, not artwork."""
        a = self.song or self.album
        name = " — ".join(p for p in (a["title"], a["artist"]) if p) if a else "a record"
        record = self.album["title"] if self.song and self.album else None
        await self.bot.change_presence(activity=discord.Activity(
            type=discord.ActivityType.playing, name=f"Spinning {name}"[:128], state=record and record[:128]))

    def _track_post(self, message):
        """Remember the post so it can follow the songs on this record."""
        self._message, self._message_song = message, self.song and self.song["title"]

    async def _post(self):
        channel = self.announce_id and self.bot.get_channel(int(self.announce_id))
        if channel:
            try:
                self._track_post(await channel.send(embed=self._embed()))
            except discord.HTTPException as e:
                raise RuntimeError(f"Streaming, but couldn't post in #{channel.name}.") from e

    async def _show_song(self):
        await self._show_status()
        if not self.song or self.song["title"] == self._message_song:
            return
        if not self._message or (self.post_songs and self._message_song):
            await self._post()
            return
        try:
            await self._message.edit(embed=self._embed())
            self._message_song = self.song["title"]
        except discord.HTTPException as e:  # for example, someone deleted the post
            log.warning("Updating the post: %s", e)
            self._message = self._message_song = None

    async def _show_album(self, announce=True):
        await self._show_status()
        a = self.album
        if self._announced == (a and a["id"]):
            return
        self._announced = a and a["id"]
        self._message = self._message_song = None
        if a and announce:
            await self._post()

    # Chat commands

    async def _put_on_from_chat(self, album):
        self.album, self.song = album, None
        self.on_album(album)
        await self._show_album(announce=False)  # the chat reply already shows it

    def _add_commands(self, bot):
        @bot.command(name="spin")
        async def spin(ctx, *, query=""):
            """Stream the record player. Add an artist or album to look it up."""
            if not ctx.guild or not ctx.author.voice or not ctx.author.voice.channel:
                await ctx.reply("You need to be in a voice channel first!")
                return
            try:
                await self._go_live(ctx.author.voice.channel.id)
            except Exception as e:
                log.exception("!spin")
                await ctx.reply(f"Couldn't start: {e}")
                return
            query = query.strip()
            if not query:
                await ctx.reply("🎵 Spinning! The record player is now streaming.")
                return
            try:
                albums = (await asyncio.to_thread(catalog.search_albums, query))[:15]
            except Exception:
                log.exception("Album search")
                albums = []
            if albums:
                await ctx.reply("🎵 Spinning!", view=AlbumPicker(self, ctx.author, albums))
            else:
                await self._put_on_from_chat(catalog.manual(query))
                await ctx.reply(f"🎶 **Now spinning:** {query}\n(Artwork not found)")

        @bot.command(name="nospin")
        async def nospin(ctx):
            """Stop streaming and leave the voice channel."""
            if self._voice():
                await self._stop()
                await ctx.reply("🛑 Stopped spinning and left the voice channel.")
            else:
                await ctx.reply("I am not in a voice channel!")

        @bot.command(name="andy")
        async def andy(ctx):
            """Andy is a stinky boy."""
            await ctx.reply("andy is a stinky boy")

    def state(self):
        bot, guilds = self.bot, []
        ready = bool(bot and bot.user and self.status in ("online", "connecting"))
        if ready:
            for g in sorted(bot.guilds, key=lambda g: g.name.casefold()):
                if not g.me:
                    continue
                guilds.append({
                    "id": str(g.id), "name": g.name,
                    "voice": [{"id": str(c.id), "name": c.name, "listeners": len(c.voice_states)}
                              for c in g.voice_channels if c.permissions_for(g.me).connect],
                    "text": [{"id": str(c.id), "name": c.name} for c in g.text_channels
                             if c.permissions_for(g.me).send_messages
                             and c.permissions_for(g.me).embed_links],
                })
        vc = self._voice()
        latency = vc.latency if vc else None
        return {
            "status": self.status, "error": self.error, "chatCommands": self.chat_commands,
            "name": bot.user.display_name if ready else None,
            "avatar": bot.user.display_avatar.url if ready else None,
            "guilds": guilds, "live": self.live, "since": self.since, "muted": self.muted,
            "reconnecting": self.live and vc is None,
            "liveChannel": vc.channel.name if vc else None,
            "latency": round(latency * 1000) if latency and np.isfinite(latency) else None,
        }


class AlbumPicker(discord.ui.View):
    """Search results in chat; whoever ran !spin picks the right record."""

    def __init__(self, service, author, albums):
        super().__init__(timeout=180)
        self.service, self.author = service, author
        self.albums = {a["id"]: a for a in albums}
        self.menu = discord.ui.Select(
            placeholder="Which record is it?",
            options=[discord.SelectOption(
                label=a["title"][:100], value=a["id"],
                description=a["artist"][:100] or None,
            ) for a in self.albums.values()],
        )
        self.menu.callback = self.picked
        self.add_item(self.menu)

    async def picked(self, interaction):
        if interaction.user.id != self.author.id:
            await interaction.response.send_message(
                "Whoever put the record on gets to pick.", ephemeral=True)
            return
        await interaction.response.defer()
        chosen = self.menu.values[0]
        try:
            album = await asyncio.to_thread(catalog.album, chosen)
        except Exception:
            log.exception("Album details")
            album = {**self.albums[chosen], "tracks": []}
        await self.service._put_on_from_chat(album)
        message = await interaction.edit_original_response(
            content=None, embed=self.service._embed(), view=None)
        # Interaction replies can only be edited for 15 minutes; a plain message always can.
        self.service._track_post(interaction.channel.get_partial_message(message.id))
        self.stop()
