"""Album and artist lookup through Deezer's public API (no key needed)."""

import functools
import re

import requests

API = "https://api.deezer.com"
KIND_ORDER = {"album": 0, "ep": 1, "compile": 2, "single": 3}


@functools.lru_cache(maxsize=256)
def _get(path, **params):
    r = requests.get(f"{API}/{path}", params=params, timeout=8)
    r.raise_for_status()
    data = r.json()
    if "error" in data:  # Deezer reports errors with HTTP 200
        raise RuntimeError(data["error"].get("message", "Deezer error"))
    return data


def _album(a, artist=None):
    who = a.get("artist") or {}
    return {
        "id": str(a["id"]),
        "title": a["title"],
        "artist": who.get("name") or artist or "",
        "thumb": a.get("cover_medium") or "",
        "art": a.get("cover_xl") or "",
        "year": (a.get("release_date") or "")[:4],
        "kind": a.get("record_type") or "",
        "trackCount": a.get("nb_tracks"),
    }


def _artist(a):
    return {"id": str(a["id"]), "name": a["name"], "photo": a.get("picture_medium") or "",
            "albumCount": a.get("nb_album", 0)}


def _dedupe(albums):
    seen, out = set(), []
    for a in albums:
        key = (a["title"].casefold(), a["artist"].casefold(), a["year"], a["trackCount"])
        if key not in seen:
            seen.add(key)
            out.append(a)
    return out


def search_albums(query, limit=40):
    return _dedupe([_album(a) for a in _get("search/album", q=query.strip(), limit=limit)["data"]])


def search_artists(query, limit=10):
    """Deezer pads results with similar artists; keep names that share a word with the query."""
    words = set(query.casefold().split()) - {"the", "and", "of", "a", "&"}
    found = [_artist(a) for a in _get("search/artist", q=query.strip(), limit=limit)["data"]]
    return [a for a in found if a["albumCount"]
            and any(w in a["name"].casefold() for w in words)][:6]


def artist_albums(artist_id):
    artist = _artist(_get(f"artist/{int(artist_id)}"))
    albums = [_album(a, artist["name"])
              for a in _get(f"artist/{int(artist_id)}/albums", limit=200)["data"]]
    albums.sort(key=lambda a: a["year"], reverse=True)
    albums.sort(key=lambda a: KIND_ORDER.get(a["kind"], 4))
    return {"artist": artist, "albums": _dedupe(albums)}


def album(album_id):
    raw = _get(f"album/{int(album_id)}")
    return {
        **_album(raw),
        "tracks": [{"title": t["title"], "seconds": t["duration"]} for t in raw["tracks"]["data"]],
    }


def manual(text):
    """A record typed by hand as "Artist - Album", for anything the catalog doesn't have."""
    artist, dash, title = text.partition(" - ")
    if not dash:
        artist, title = "", text
    return {"id": f"manual:{text.casefold()}", "title": title.strip(), "artist": artist.strip(),
            "thumb": "", "art": "", "year": "", "kind": "", "trackCount": None,
            "tracks": []}


def simplify(title):
    """Drop "(Remastered)", "[Live]", "- Single Version", punctuation, and case."""
    title = re.sub(r"\(.*?\)|\[.*?\]|\s-\s.*", "", title.casefold())
    return re.sub(r"[\W_]+", "", title)


def find_track(title, tracks):
    wanted = simplify(title)
    if not wanted:
        return None
    names = [simplify(t["title"]) for t in tracks]
    if wanted in names:
        return names.index(wanted)
    return next((i for i, n in enumerate(names)
                 if min(len(n), len(wanted)) > 4 and (n in wanted or wanted in n)), None)


def same_artist(a, b):
    a, b = simplify(a), simplify(b)
    return bool(a and b) and (a in b or b in a)


def belongs(song, record):
    """Could this song be on this record? Without a tracklist, go by the artist."""
    if record["tracks"]:
        return find_track(song["title"], record["tracks"]) is not None
    return same_artist(song["artist"], record["artist"])


def record_for(song, saved):
    """The record a song is from: one played before if possible, else the best Deezer match."""
    for record in saved:
        if same_artist(song["artist"], record["artist"]) and find_track(song["title"], record["tracks"]) is not None:
            return record
    artist = re.split(r" & |, | feat", song["artist"])[0]
    found = search_albums(f"{artist} {song['album']}") if song["album"] else []
    hits = _get("search", q=f'artist:"{artist}" track:"{song["title"]}"', limit=10)["data"]
    found = [a for a in found if same_artist(artist, a["artist"])][:4]
    ids = [a["id"] for a in found] + [str(h["album"]["id"]) for h in hits if same_artist(artist, h["artist"]["name"])]
    singles = None
    for album_id in list(dict.fromkeys(ids))[:8]:
        record = album(album_id)
        if not same_artist(artist, record["artist"]) or find_track(song["title"], record["tracks"]) is None:
            continue
        if record["kind"] != "single":
            return record
        singles = singles or record
    return singles
