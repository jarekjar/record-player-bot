"""Preferences and played records in %APPDATA%, the bot token in Windows Credential Manager."""

import json
import logging
import os
import sys
import threading
import time
from pathlib import Path

import keyring
from dotenv import dotenv_values

log = logging.getLogger(__name__)
SERVICE = "RecordPlayer"
HOME = Path(os.environ.get("RECORDPLAYER_HOME") or Path(os.environ["APPDATA"]) / "RecordPlayer")


class JsonFile:
    def __init__(self, path):
        self.path = path
        self.lock = threading.Lock()
        self.data = {}
        try:
            self.data = json.loads(path.read_text("utf-8"))
        except FileNotFoundError:
            pass
        except (OSError, ValueError):
            # Keep the unreadable file instead of overwriting it on the next save.
            log.exception("Couldn't read %s", path)
            path.replace(path.with_suffix(".bad"))

    def _save(self):
        self.path.parent.mkdir(parents=True, exist_ok=True)
        tmp = self.path.with_suffix(".tmp")
        tmp.write_text(json.dumps(self.data, indent=1, ensure_ascii=False), "utf-8")
        os.replace(tmp, self.path)


class Settings(JsonFile):
    def __init__(self, home=HOME):
        super().__init__(home / "settings.json")

    def get(self, key, default=None):
        return self.data.get(key, default)

    def update(self, **values):
        with self.lock:
            self.data.update(values)
            self._save()


class Records(JsonFile):
    """Every record that has been played, keyed by album id."""

    def __init__(self, home=HOME):
        super().__init__(home / "records.json")

    def get(self, album_id):
        entry = self.data.get(album_id)
        return entry and entry["album"]

    def albums(self):
        """Full records, most recently played first."""
        with self.lock:
            return [e["album"] for e in
                    sorted(self.data.values(), key=lambda e: e["last"], reverse=True)]

    def played(self, album):
        with self.lock:
            plays = self.data.get(album["id"], {}).get("plays", 0)
            self.data[album["id"]] = {"album": album, "plays": plays + 1, "last": time.time()}
            self._save()

    def remove(self, album_id):
        with self.lock:
            self.data.pop(album_id, None)
            self._save()

    def list(self):
        """Most recently played first, without tracklists."""
        with self.lock:
            entries = sorted(self.data.values(), key=lambda e: e["last"], reverse=True)
        return [{**{k: v for k, v in e["album"].items() if k != "tracks"},
                 "plays": e["plays"], "last": e["last"]} for e in entries]


def load_token():
    """Token saved in the app, else DISCORD_TOKEN from a .env beside or above it."""
    saved = keyring.get_password(SERVICE, "discord-token")
    if saved:
        return saved
    start = Path(sys.executable if getattr(sys, "frozen", False) else __file__).resolve().parent
    for folder in (start, *list(start.parents)[:3]):
        env = folder / ".env"
        token = dotenv_values(env).get("DISCORD_TOKEN") if env.is_file() else None
        if token:
            return token
    return None


def save_token(token):
    keyring.set_password(SERVICE, "discord-token", token)
