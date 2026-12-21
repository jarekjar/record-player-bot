//! Album and artist lookup through Deezer's public API (no key needed).

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;
use std::time::Duration;

pub static HTTP: LazyLock<reqwest::Client> =
    LazyLock::new(|| reqwest::Client::builder().timeout(Duration::from_secs(10)).build().unwrap_or_default());

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Track {
    pub title: String,
    #[serde(default)]
    pub seconds: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Album {
    pub id: String,
    pub title: String,
    pub artist: String,
    pub thumb: String,
    pub art: String,
    pub year: String,
    pub kind: String,
    pub track_count: Option<u32>,
    pub tracks: Vec<Track>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Song {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub art: String,
}

fn text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

impl Album {
    fn parse(a: &Value, artist: &str) -> Self {
        let who = text(&a["artist"]["name"]);
        Self {
            id: text(&a["id"]),
            title: text(&a["title"]),
            artist: if who.is_empty() { artist.into() } else { who },
            thumb: text(&a["cover_medium"]),
            art: text(&a["cover_xl"]),
            year: text(&a["release_date"]).chars().take(4).collect(),
            kind: text(&a["record_type"]),
            track_count: a["nb_tracks"].as_u64().map(|n| n as u32),
            tracks: vec![],
        }
    }

    /// A record typed by hand as "Artist - Album", for anything the catalog doesn't have.
    pub fn manual(text: &str) -> Self {
        let (artist, title) = text.split_once(" - ").unwrap_or(("", text));
        Self {
            id: format!("manual:{}", text.to_lowercase()),
            title: title.trim().into(),
            artist: artist.trim().into(),
            ..Default::default()
        }
    }

    /// The position of a song in the tracklist, ignoring version suffixes.
    pub fn find(&self, title: &str) -> Option<usize> {
        let wanted = simplify(title);
        if wanted.is_empty() {
            return None;
        }
        let names: Vec<String> = self.tracks.iter().map(|t| simplify(&t.title)).collect();
        let long = |s: &str| s.chars().count() > 4;
        names.iter().position(|n| *n == wanted).or_else(|| {
            names.iter().position(|n| {
                long(n) && long(&wanted) && (wanted.contains(n.as_str()) || n.contains(&wanted))
            })
        })
    }

    /// Could this song be on this record? Without a tracklist, go by the artist.
    pub fn has(&self, song: &Song) -> bool {
        if self.tracks.is_empty() {
            same_artist(&song.artist, &self.artist)
        } else {
            self.find(&song.title).is_some()
        }
    }
}

/// Drop "(Remastered)", "[Live]", "- Single Version", punctuation, and case.
fn simplify(title: &str) -> String {
    static EXTRAS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\(.*?\)|\[.*?\]|\s-\s.*").expect("valid"));
    EXTRAS.replace_all(&title.to_lowercase(), "").chars().filter(|c| c.is_alphanumeric()).collect()
}

pub fn same_artist(a: &str, b: &str) -> bool {
    let (a, b) = (simplify(a), simplify(b));
    !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
}

async fn get(path: &str, params: &[(&str, &str)]) -> Result<Value> {
    static CACHE: LazyLock<Mutex<HashMap<String, Value>>> = LazyLock::new(Default::default);
    let key = format!("{path}?{params:?}");
    if let Some(hit) = CACHE.lock().get(&key) {
        return Ok(hit.clone());
    }
    let url = format!("https://api.deezer.com/{path}");
    let data: Value = HTTP.get(url).query(params).send().await?.error_for_status()?.json().await?;
    if let Some(e) = data.get("error") {
        // Deezer reports errors with HTTP 200.
        bail!("{}", e["message"].as_str().unwrap_or("Deezer error"));
    }
    let mut cache = CACHE.lock();
    if cache.len() > 256 {
        cache.clear();
    }
    cache.insert(key, data.clone());
    Ok(data)
}

fn list(v: &Value) -> impl Iterator<Item = &Value> {
    v["data"].as_array().into_iter().flatten()
}

fn dedupe(albums: impl IntoIterator<Item = Album>) -> Vec<Album> {
    let mut seen = HashSet::new();
    albums
        .into_iter()
        .filter(|a| seen.insert((a.title.to_lowercase(), a.artist.to_lowercase(), a.year.clone(), a.track_count)))
        .collect()
}

pub async fn search_albums(query: &str) -> Result<Vec<Album>> {
    let found = get("search/album", &[("q", query.trim()), ("limit", "40")]).await?;
    Ok(dedupe(list(&found).map(|a| Album::parse(a, ""))))
}

fn artist_json(a: &Value) -> Value {
    json!({
        "id": text(&a["id"]), "name": text(&a["name"]), "photo": text(&a["picture_medium"]),
        "albumCount": a["nb_album"].as_u64().unwrap_or(0),
    })
}

/// Deezer pads results with similar artists; keep names that share a word with the query.
pub async fn search_artists(query: &str) -> Result<Vec<Value>> {
    let query = query.trim().to_lowercase();
    let words: Vec<&str> =
        query.split_whitespace().filter(|w| !["the", "and", "of", "a", "&"].contains(w)).collect();
    let found = get("search/artist", &[("q", &query), ("limit", "10")]).await?;
    Ok(list(&found)
        .filter(|a| a["nb_album"].as_u64().unwrap_or(0) > 0)
        .filter(|a| words.iter().any(|w| text(&a["name"]).to_lowercase().contains(w)))
        .take(6)
        .map(artist_json)
        .collect())
}

fn number(id: &str) -> Result<u64> {
    id.parse().context("That record isn't in the catalog.")
}

pub async fn artist_albums(id: &str) -> Result<Value> {
    let path = format!("artist/{}", number(id)?);
    let artist = get(&path, &[]).await?;
    let found = get(&format!("{path}/albums"), &[("limit", "200")]).await?;
    let name = text(&artist["name"]);
    let mut albums: Vec<Album> = list(&found).map(|a| Album::parse(a, &name)).collect();
    let rank = |a: &Album| ["album", "ep", "compile", "single"].iter().position(|k| *k == a.kind).unwrap_or(4);
    albums.sort_by(|a, b| rank(a).cmp(&rank(b)).then(b.year.cmp(&a.year)));
    Ok(json!({ "artist": artist_json(&artist), "albums": dedupe(albums) }))
}

pub async fn album(id: &str) -> Result<Album> {
    let raw = get(&format!("album/{}", number(id)?), &[]).await?;
    let tracks = list(&raw["tracks"])
        .map(|t| Track { title: text(&t["title"]), seconds: t["duration"].as_u64().unwrap_or(0) as u32 })
        .collect();
    Ok(Album { tracks, ..Album::parse(&raw, "") })
}

/// The record a song is from: one played before if possible, else the best Deezer match.
/// `wrong` lists records the user has rejected.
pub async fn record_for(song: &Song, saved: Vec<Album>, wrong: &[String]) -> Result<Option<Album>> {
    let known = |r: &Album| same_artist(&song.artist, &r.artist) && r.find(&song.title).is_some();
    if let Some(r) = saved.into_iter().find(known) {
        return Ok(Some(r));
    }
    static MORE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r" & |, | feat").expect("valid"));
    let artist = MORE.split(&song.artist).next().unwrap_or_default();
    let mut ids = vec![];
    if !song.album.is_empty() {
        let found = search_albums(&format!("{artist} {}", song.album)).await?;
        ids.extend(found.into_iter().filter(|a| same_artist(artist, &a.artist)).take(4).map(|a| a.id));
    }
    let query = format!("artist:\"{artist}\" track:\"{}\"", song.title);
    let hits = get("search", &[("q", &query), ("limit", "10")]).await?;
    ids.extend(
        list(&hits)
            .filter(|h| same_artist(artist, &text(&h["artist"]["name"])))
            .map(|h| text(&h["album"]["id"])),
    );

    let mut seen = HashSet::new();
    ids.retain(|id| !wrong.contains(id) && seen.insert(id.clone()));
    let mut single = None;
    for id in ids.iter().take(8) {
        let record = album(id).await?;
        if !same_artist(artist, &record.artist) || record.find(&song.title).is_none() {
            continue;
        }
        if record.kind != "single" {
            return Ok(Some(record));
        }
        single.get_or_insert(record);
    }
    Ok(single)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_tracks_despite_version_suffixes() {
        let titles = ["Breathe (In the Air)", "Time - 2011 Remaster", "Cómo Me Quieres", "Us"];
        let tracks = titles.map(|t| Track { title: t.into(), seconds: 0 }).into();
        let album = Album { tracks, ..Default::default() };
        for (heard, expected) in [
            ("Breathe (In the Air) [2023 Remaster]", Some(0)),
            ("Time", Some(1)),
            ("Cómo me quieres", Some(2)),
            ("Use Somebody", None),
            ("Money", None),
            ("(Untitled)", None),
        ] {
            assert_eq!(album.find(heard), expected, "{heard}");
        }
    }

    #[test]
    fn reads_records_saved_by_version_1() {
        let saved = r#"{"id":"1","title":"Post","artist":"Björk","thumb":"","art":"","year":"1995",
            "kind":"album","trackCount":null,"tracks":[{"title":"Hyperballad","seconds":321}]}"#;
        let album: Album = serde_json::from_str(saved).unwrap();
        assert_eq!((album.track_count, album.tracks[0].seconds), (None, 321));
    }
}
