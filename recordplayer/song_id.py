"""Works out which song is playing by sending an audio fingerprint to Shazam."""

import asyncio
import io
import logging
import threading
import time
import wave

import numpy as np
from scipy.signal import butter, sosfilt

from .catalog import belongs
from .dsp import RATE

log = logging.getLogger(__name__)
SECONDS = 12
EVERY = 20
QUIET = 10 ** (-58 / 20)
_MUSIC_BAND = butter(4, [300, 5000], "bandpass", fs=RATE, output="sos")


def has_music(x):
    """Is there sound beyond noise? Ignores the lows, where mains hum can be as loud as music."""
    band = sosfilt(_MUSIC_BAND, x)[RATE // 10:]  # skip the filter settling
    return np.sqrt(np.mean(band ** 2)) > QUIET


class SongId:
    def __init__(self, active, album, on_song):
        self.enabled = True
        self._on_song = on_song  # (song or None, whether it fits the record)
        self._active = active  # is anything worth identifying?
        self._album = album  # the record on the platter, or None
        self._ring = np.zeros(RATE * SECONDS, np.float32)
        self._pos = 0
        self._song = None
        self._candidate = None
        self._misses = 0
        threading.Thread(target=self._run, name="song-id", daemon=True).start()

    def push(self, x):
        """Called from the audio callback."""
        i = self._pos % len(self._ring)
        mono = x.mean(axis=1)
        room = min(len(mono), len(self._ring) - i)
        self._ring[i:i + room] = mono[:room]
        self._ring[:len(mono) - room] = mono[room:]
        self._pos += len(mono)

    def reset(self):
        """Forget the song, for example when the record changes."""
        self._song = self._candidate = None
        self._misses = 0
        self._pos = 0

    @property
    def song(self):
        return self._song if self.enabled else None

    def _clip(self):
        i = self._pos % len(self._ring)
        x = np.concatenate([self._ring[i:], self._ring[:i]])
        if not has_music(x[-RATE * 4:]):
            return None
        x = x / max(1e-6, float(np.abs(x).max())) * 0.9
        out = io.BytesIO()
        with wave.open(out, "wb") as w:
            w.setnchannels(1)
            w.setsampwidth(2)
            w.setframerate(RATE)
            w.writeframes((x * 32767).astype("<i2").tobytes())
        return out.getvalue()

    def _run(self):
        while True:
            time.sleep(1)
            if not (self.enabled and self._active()) or self._pos < len(self._ring):
                continue
            try:
                start, clip = self._pos, self._clip()
                if clip is None:
                    self._missed()
                    continue
                found = asyncio.run(self._ask(clip))
                if self._pos >= start:  # else the record changed while we waited
                    self._accept(found) if found else self._missed()
            except Exception as e:
                log.warning("Song lookup: %s", e)
            time.sleep(EVERY)

    def _missed(self):
        self._misses += 1
        if self._misses >= 3:
            self._candidate = None
            if self._song:
                self._song = None
                self._on_song(None, True)

    def _accept(self, found):
        album = self._album()
        fits = not album or belongs(found, album)
        # Doubt a song that isn't on this record until it's heard twice.
        sure = fits or self._candidate == found["title"]
        self._candidate = found["title"]
        if not sure:
            return
        self._misses = 0
        changed = not self._song or self._song["title"] != found["title"]
        self._song = found
        if changed:
            self._on_song(found, fits)

    @staticmethod
    async def _ask(clip):
        from shazamio import Shazam  # slow to import

        async with Shazam() as shazam:
            track = (await shazam.recognize(clip)).get("track")
        if not track:
            return None
        facts = {m.get("title"): m.get("text") for s in track.get("sections", [])
                 for m in s.get("metadata", [])}
        return {"title": track["title"], "artist": track.get("subtitle", ""),
                "album": facts.get("Album") or "", "art": track.get("images", {}).get("coverart") or ""}
