//! Names a song by sending an audio fingerprint to Shazam.
//!
//! The fingerprint is a port of shazamio-core (https://github.com/shazamio/shazamio-core),
//! used under this licence:
//!
//! MIT License. Copyright (c) 2024 dotX12
//!
//! Permission is hereby granted, free of charge, to any person obtaining a copy of this software
//! and associated documentation files (the "Software"), to deal in the Software without
//! restriction, including without limitation the rights to use, copy, modify, merge, publish,
//! distribute, sublicense, and/or sell copies of the Software, and to permit persons to whom the
//! Software is furnished to do so, subject to the following conditions:
//!
//! The above copyright notice and this permission notice shall be included in all copies or
//! substantial portions of the Software.
//!
//! THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
//! BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
//! NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM,
//! DAMAGES OR OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

use crate::catalog::{HTTP, Song};
use crate::dsp::RATE;
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use realfft::RealFftPlanner;
use serde_json::{Value, json};
use std::f64::consts::PI;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const FINGERPRINT_RATE: usize = 16_000;
const FRAME: usize = 2048;
const HOP: usize = 128;
const BINS: usize = FRAME / 2 + 1;
const HISTORY: usize = 256;
/// A frame is judged this many hops late, once the frames after it exist.
const PEAK_LAG: usize = 45;
const REFERENCE_LAG: usize = 48;

struct Peak {
    frame: u32,
    magnitude: u16,
    /// In 1/64 of an FFT bin.
    bin: u16,
}

#[derive(Clone)]
struct Frame {
    power: Vec<f32>,
    spread: Vec<f32>,
}

/// 48 kHz to 16 kHz 16-bit, through a windowed-sinc low-pass filter.
fn downsample(x: &[f32]) -> Vec<i16> {
    const TAPS: usize = 97;
    const STEP: usize = RATE / FINGERPRINT_RATE;
    let mid = (TAPS / 2) as f64;
    let mut taps: Vec<f64> = (0..TAPS)
        .map(|i| {
            let t = i as f64 - mid;
            let cutoff = 7600.0 / RATE as f64 * 2.0;
            let sinc = if t == 0.0 { cutoff } else { (PI * cutoff * t).sin() / (PI * t) };
            sinc * (0.54 + 0.46 * (PI * t / (mid + 1.0)).cos())
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|t| *t /= sum);
    let loudest = x.iter().fold(1e-6f32, |m, s| m.max(s.abs()));
    let scale = 0.9 * 32767.0 / f64::from(loudest);
    x.windows(TAPS)
        .step_by(STEP)
        .map(|w| (w.iter().zip(&taps).map(|(s, t)| f64::from(*s) * t).sum::<f64>() * scale) as i16)
        .collect()
}

/// Peaks in four frequency bands: 250, 520, 1450, and 3500-5500 Hz.
fn find_peaks(samples: &[i16]) -> [Vec<Peak>; 4] {
    let fft = RealFftPlanner::<f32>::new().plan_fft_forward(FRAME);
    let window: Vec<f32> =
        (1..=FRAME).map(|i| (PI * i as f64 / (FRAME + 1) as f64).sin().powi(2) as f32).collect();
    let mut history = vec![Frame { power: vec![0.0; BINS], spread: vec![0.0; BINS] }; HISTORY];
    let mut spectrum = fft.make_output_vec();
    let mut recent = vec![0i16; FRAME];
    let mut peaks: [Vec<Peak>; 4] = Default::default();

    for (count, hop) in (1..).zip(samples.as_chunks::<HOP>().0) {
        recent.copy_within(HOP.., 0);
        recent[FRAME - HOP..].copy_from_slice(hop);
        let mut x: Vec<f32> = recent.iter().zip(&window).map(|(s, w)| f32::from(*s) * w).collect();
        if fft.process(&mut x, &mut spectrum).is_err() {
            continue;
        }
        let power: Vec<f32> = spectrum.iter().map(|c| (c.norm_sqr() / 131_072.0).max(1e-10)).collect();
        let mut spread = power.clone();
        for (s, w) in spread.iter_mut().zip(power.windows(3)) {
            *s = w[0].max(w[1]).max(w[2]);
        }
        let slot = |lag: usize| (count + HISTORY - 1 - lag) % HISTORY;
        for lag in [1, 3, 6] {
            history[slot(lag)].spread.iter_mut().zip(&spread).for_each(|(old, new)| *old = old.max(*new));
        }
        history[slot(0)] = Frame { power, spread };
        if count > PEAK_LAG {
            let ago = |lag: usize| &history[slot(lag)];
            pick(&ago(PEAK_LAG).power, |lag| &ago(lag).spread, (count - 1 - PEAK_LAG) as u32, &mut peaks);
        }
    }
    peaks
}

fn pick<'a>(power: &[f32], spread: impl Fn(usize) -> &'a [f32], frame: u32, peaks: &mut [Vec<Peak>; 4]) {
    let reference = spread(REFERENCE_LAG);
    let neighbours: Vec<&[f32]> = [4, 7, 14, 21, 28, 35, 42]
        .into_iter()
        .flat_map(|d| [REFERENCE_LAG - d, REFERENCE_LAG + d])
        .map(spread)
        .collect();
    let magnitude = |p: f32| p.ln().max(1.0 / 64.0) * 1477.3 + 6144.0;

    for bin in 10..=1014 {
        let (p, below) = (power[bin], bin - 1);
        let stands_out = p >= 1.0 / 64.0
            && p >= reference[below]
            && [2, 3, 6, 9].iter().all(|d| p > reference[below - d] && p > reference[below + d])
            && neighbours.iter().all(|f| p > f[below]);
        if !stands_out {
            continue;
        }
        // Fit a parabola through the peak and its neighbours to place it between bins.
        let (left, top, right) = (magnitude(power[bin - 1]), magnitude(p), magnitude(power[bin + 1]));
        let offset = (right - left) * 32.0 / (top * 2.0 - left - right);
        let refined = (bin as i32 * 64 + offset as i32) as u16;
        let band = match u32::from(refined) * 125 / 1024 {
            250..=519 => 0,
            520..=1449 => 1,
            1450..=3499 => 2,
            3500..=5500 => 3,
            _ => continue,
        };
        peaks[band].push(Peak { frame, magnitude: top as u16, bin: refined });
    }
}

fn encode(samples: usize, bands: &[Vec<Peak>; 4]) -> Vec<u8> {
    let mut body = vec![];
    for (i, peaks) in (0u32..).zip(bands).filter(|(_, p)| !p.is_empty()) {
        let (mut out, mut last) = (vec![], 0);
        for p in peaks {
            let mut delta = p.frame - last;
            if delta >= 0xff {
                out.push(0xff);
                out.extend(p.frame.to_le_bytes());
                delta = 0;
            }
            out.push(delta as u8);
            out.extend(p.magnitude.to_le_bytes());
            out.extend(p.bin.to_le_bytes());
            last = p.frame;
        }
        body.extend((0x6003_0040 + i).to_le_bytes());
        body.extend((out.len() as u32).to_le_bytes());
        body.extend(out);
        body.resize(body.len().next_multiple_of(4), 0);
    }
    let length = body.len() as u32 + 8;
    let padded = (samples + FINGERPRINT_RATE * 24 / 100) as u32;
    let header =
        [0xcafe_2580, 0, length, 0x9411_9c00, 0, 0, 0, 3 << 27, 0, 0, padded, 0x007c_0000, 0x4000_0000, length];
    let mut out: Vec<u8> = header.into_iter().flat_map(u32::to_le_bytes).collect();
    out.extend(body);
    let checksum = crc32fast::hash(&out[8..]);
    out[4..8].copy_from_slice(&checksum.to_le_bytes());
    out
}

fn uuid() -> String {
    let r: u128 = rand::random();
    let h = format!("{r:032X}");
    format!("{}-{}-4{}-A{}-{}", &h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..])
}

/// The song in 48 kHz mono audio, if Shazam knows it.
pub async fn recognize(audio: Vec<f32>) -> Result<Option<Song>> {
    let (uri, ms) = tokio::task::spawn_blocking(move || {
        let samples = downsample(&audio);
        let signature = encode(samples.len(), &find_peaks(&samples));
        let uri = format!("data:audio/vnd.shazam.sig;base64,{}", STANDARD.encode(signature));
        (uri, samples.len() * 1000 / FINGERPRINT_RATE)
    })
    .await?;
    let url = format!(
        "https://amp.shazam.com/discovery/v5/en-US/GB/iphone/-/tag/{}/{}?sync=true&webv3=true&sampling=true\
         &connected=&shazamapiversion=v3&sharehub=true&hubv5minorversion=v5.1&hidelb=true&video=v3",
        uuid(),
        uuid()
    );
    let timestamp = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
    let answer: Value = HTTP
        .post(url)
        .timeout(Duration::from_secs(20))
        .header("X-Shazam-Platform", "IPHONE")
        .header("X-Shazam-AppVersion", "14.1.0")
        .header("Accept-Language", "en-US")
        .header("User-Agent", "Dalvik/2.1.0 (Linux; U; Android 12; Pixel 6 Build/SD1A.210817.023)")
        .json(&json!({
            "timezone": "Europe/Paris", "signature": { "uri": uri, "samplems": ms },
            "timestamp": timestamp, "context": {}, "geolocation": {},
        }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    Ok(parse(&answer["track"]))
}

fn parse(track: &Value) -> Option<Song> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_owned();
    let facts = track["sections"].as_array().into_iter().flatten().flat_map(|s| s["metadata"].as_array());
    let album = facts.flatten().find(|m| m["title"] == "Album").map(|m| text(&m["text"]));
    Some(Song {
        title: track["title"].as_str()?.to_owned(),
        artist: text(&track["subtitle"]),
        album: album.unwrap_or_default(),
        art: text(&track["images"]["coverart"]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_steady_tone_makes_peaks_at_its_frequency() {
        let tone: Vec<f32> = (0..RATE * 5)
            .map(|i| {
                let t = i as f64 / RATE as f64;
                // Pulses, because a peak has to stand out in time as well as in frequency.
                let pulse = (-((t % 1.0) - 0.5).powi(2) * 400.0).exp();
                (pulse * (2.0 * PI * 1000.0 * t).sin()) as f32
            })
            .collect();
        let peaks = find_peaks(&downsample(&tone));
        let hz: Vec<u32> = peaks[1].iter().map(|p| u32::from(p.bin) * 125 / 1024).collect();
        assert!(hz.iter().filter(|f| f.abs_diff(1000) < 10).count() >= 3, "{hz:?}");
    }

    /// Run with SHAZAM_TEST_FILE set to raw 48 kHz mono f32 audio of a known song.
    #[tokio::test]
    #[ignore = "asks Shazam over the network"]
    async fn names_a_real_song() {
        let bytes = std::fs::read(std::env::var("SHAZAM_TEST_FILE").unwrap()).unwrap();
        let audio: Vec<f32> =
            bytes.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).take(RATE * 12).collect();
        let song = recognize(audio).await.unwrap().expect("no match");
        println!("{} by {} from {}", song.title, song.artist, song.album);
    }
}
