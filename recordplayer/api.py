"""Everything the UI can call. Underscored names are hidden from JavaScript."""

import logging
from concurrent.futures import ThreadPoolExecutor

from . import catalog
from .audio import AudioEngine
from .camera import WindowCamera
from .discord_bot import BotService
from .dsp import BANDS, EQ_RANGE
from .song_id import SongId
from .storage import Records, Settings, load_token, save_token

log = logging.getLogger(__name__)


def _clamp(v, lo, hi):
    return max(lo, min(hi, float(v)))


class Api:
    def __init__(self):
        s = self._settings = Settings()
        self._records = Records()
        e = self._engine = AudioEngine()
        self._bot = BotService(e, self._from_chat)
        self._now = None
        self._window = None  # set by app.py
        self._camera = WindowCamera()
        self._camera.flip = s.get("flipCamera", False)
        self._pool = ThreadPoolExecutor(4)

        e.input, e.output = s.get("input"), s.get("output")
        e.chain.gain_db = s.get("gain", 6.0)  # the console bot always doubled the volume
        e.chain.mono = s.get("mono", False)
        e.chain.rumble = s.get("rumble", True)
        e.chain.eq_on = s.get("eqOn", True)
        eq = s.get("eq", [])
        if len(eq) == len(BANDS):
            e.chain.eq = eq
        e.monitor_volume = s.get("monitorVolume", 0.7)
        self._bot.announce_id = s.get("announceId")
        self._bot.post_songs = s.get("postSongs", False)
        self._song = SongId(lambda: self._now or self._bot.live or e.monitor_on,
                            lambda: self._now, self._heard)
        self._song.enabled = s.get("songId", True)
        self._strays = 0  # songs heard by this artist that aren't on this record
        self._taken_off = None
        e.tap = self._song.push

    def _start(self):
        try:
            self._engine.refresh()
        except Exception:
            log.exception("Audio start")
        token = load_token()
        if token:
            self._bot.connect(token)

    def _close(self):
        self._camera.stop()
        self._bot.close()
        self._engine.close()

    def _played(self, album):
        self._now, self._strays, self._taken_off = album, 0, None
        self._records.played(album)

    def _from_chat(self, album):
        self._played(album)
        self._song.reset()

    def _heard(self, song, fits):
        """A new song was recognized, or None when the music stopped."""
        try:
            if song and not (fits and self._now) and self._settings.get("autoRecord", True):
                self._change_record(song)
            elif song:
                self._strays = 0
            self._bot.set_song(song)
        except Exception:
            log.exception("New song")

    def _change_record(self, song):
        now = self._now
        if now and catalog.same_artist(song["artist"], now["artist"]):
            # Probably a bonus track or an odd title, unless it happens again.
            self._strays += 1
            if self._strays < 2:
                return
        record = catalog.record_for(song, self._records.albums())
        if record and self._now is now and record["id"] != self._taken_off:
            log.info("Record changed to %s", record["title"])
            self._play(record)

    # Polled by the UI

    def frame(self):
        return self._engine.frame()

    def state(self):
        s = self._settings
        return {
            "audio": self._engine.state(),
            "bot": self._bot.state(),
            "now": self._now, "song": self._song_state(), "songId": self._song.enabled,
            "autoRecord": s.get("autoRecord", True), "postSongs": self._bot.post_songs,
            "camera": self._camera.on, "flipCamera": self._camera.flip,
            "guildId": s.get("guildId"), "voiceId": s.get("voiceId"),
            "announceId": self._bot.announce_id,
        }

    def _song_state(self):
        song, now = self._song.song, self._now
        return song and {
            **song, "track": catalog.find_track(song["title"], now["tracks"]) if now else None}

    def set_options(self, options):
        for key, on in options.items():
            on = bool(on)
            if key == "songId":
                self._song.enabled = on
                self._song.reset()
            elif key == "postSongs":
                self._bot.post_songs = on
            elif key == "flipCamera":
                self._camera.flip = on
            elif key != "autoRecord":
                raise ValueError(f"Unknown option {key}")
            self._settings.update(**{key: on})
        return self.state()

    # Audio

    def set_audio(self, changes):
        e, chain, saved = self._engine, self._engine.chain, {}
        for key, v in changes.items():
            if key == "gain":
                chain.gain_db = v = _clamp(v, -12, 30)
            elif key == "eq":
                if len(v) != len(BANDS):
                    raise ValueError("Expected ten EQ bands.")
                chain.eq = v = [_clamp(x, -EQ_RANGE, EQ_RANGE) for x in v]
            elif key == "eqOn":
                chain.eq_on = v = bool(v)
            elif key == "mono":
                chain.mono = v = bool(v)
            elif key == "rumble":
                chain.rumble = v = bool(v)
            elif key == "monitorVolume":
                e.monitor_volume = v = _clamp(v, 0, 1)
            elif key == "input":
                e.set_input(v)
            elif key == "output":
                e.set_output(v)
            elif key == "monitor":
                e.set_monitor(bool(v))
                continue  # never start the app already playing through the speakers
            else:
                raise ValueError(f"Unknown setting {key}")
            saved[key] = v
        if saved:
            self._settings.update(**saved)
        return self.state()

    def refresh_devices(self):
        self._engine.refresh()
        return self.state()

    # Records

    def search(self, query):
        artists = self._pool.submit(catalog.search_artists, query)
        albums = catalog.search_albums(query)
        try:
            found = artists.result()
        except Exception as e:
            log.warning("Artist search: %s", e)
            found = []
        return {"artists": found, "albums": albums}

    def artist(self, artist_id):
        return catalog.artist_albums(artist_id)

    def album(self, album_id):
        return self._records.get(album_id) or catalog.album(album_id)

    def records(self):
        return self._records.list()

    def remove_record(self, album_id):
        self._records.remove(album_id)
        return self._records.list()

    def put_on(self, album_id):
        return self._choose(self.album(album_id))

    def put_on_manual(self, text):
        if not text.strip():
            raise ValueError("Type an artist and album first.")
        return self._choose(catalog.manual(text.strip()))

    def take_off(self):
        self._taken_off = self._now and self._now["id"]
        self._now = None
        self._song.reset()
        self._bot.set_album(None)
        return self.state()

    def _choose(self, album):
        self._song.reset()
        return self._play(album)

    def _play(self, album):
        self._played(album)
        self._bot.set_album(album)
        return self.state()

    # Camera

    def set_camera(self, on):
        if on:
            self._camera.start(self._window.native.Handle.ToInt64())
        else:
            self._camera.stop()
        return self.state()

    # Discord

    def save_token(self, token):
        token = token.strip()
        if not token:
            raise ValueError("Paste a bot token first.")
        save_token(token)
        self._bot.connect(token)
        return self.state()

    def reconnect(self):
        token = load_token()
        if not token:
            raise RuntimeError("Add a bot token first.")
        self._bot.connect(token)
        return self.state()

    def set_channels(self, guild_id, voice_id, announce_id):
        self._bot.announce_id = announce_id
        self._settings.update(guildId=guild_id, voiceId=voice_id, announceId=announce_id)
        return self.state()

    def go_live(self, channel_id):
        self._bot.go_live(channel_id)
        return self.state()

    def stop(self):
        self._bot.stop()
        return self.state()

    def set_muted(self, muted):
        self._bot.muted = bool(muted)
        return self.state()
