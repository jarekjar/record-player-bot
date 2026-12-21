//! Signal processing. All audio is 48 kHz stereo `f32`.

use realfft::{RealFftPlanner, RealToComplex, num_complex::Complex};
use serde::{Deserialize, Serialize};
use std::f64::consts::PI;
use std::sync::Arc;

pub const RATE: usize = 48_000;
pub const BLOCK: usize = 480; // 10 ms
pub const EQ_RANGE: f64 = 15.0;
pub const MAX_BANDS: usize = 16;
const CEILING: f32 = 0.891_250_9; // -1 dBFS

pub type Frame = [f32; 2];

pub fn db_to_gain(db: f64) -> f32 {
    10f64.powf(db / 20.0) as f32
}

pub fn to_db(x: f32) -> f32 {
    20.0 * x.max(1e-5).log10()
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Shape {
    Bell,
    LowShelf,
    HighShelf,
    LowCut,
    HighCut,
}

/// One EQ band.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Band {
    pub id: u32,
    pub shape: Shape,
    pub freq: f64,
    pub gain: f64,
    pub q: f64,
}

impl Band {
    pub fn clamped(mut self) -> Self {
        let keep = |v: f64, lo: f64, hi: f64| if v.is_finite() { v.clamp(lo, hi) } else { lo };
        self.freq = keep(self.freq, 20.0, 20_000.0);
        self.gain = keep(self.gain, -EQ_RANGE, EQ_RANGE);
        self.q = keep(self.q, 0.1, 12.0);
        self
    }

    /// The same band doing nothing, to fade a band in from or out to.
    fn neutral(mut self) -> Self {
        self.gain = 0.0;
        match self.shape {
            Shape::LowCut => self.freq = 5.0,
            Shape::HighCut => self.freq = 23_000.0,
            _ => {}
        }
        self
    }

    /// Move part of the way to `to`, so dragging a band never clicks.
    fn glide(&mut self, to: &Band) {
        let step = |from: f64, to: f64, near: f64| {
            if (to - from).abs() < near { to } else { from + (to - from) * 0.25 }
        };
        self.gain = step(self.gain, to.gain, 0.05);
        self.q = step(self.q, to.q, 0.005);
        self.freq = if (self.freq / to.freq).ln().abs() < 0.002 {
            to.freq
        } else {
            step(self.freq.ln(), to.freq.ln(), 0.0).exp()
        };
    }
}

/// The ten octave bands from version 1's equalizer.
pub fn octave_bands(gains: &[f64]) -> Vec<Band> {
    const FREQS: [f64; 10] = [31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];
    (1..)
        .zip(FREQS)
        .zip(gains)
        .map(|((id, freq), &gain)| Band { id, shape: Shape::Bell, freq, gain, q: 1.41 }.clamped())
        .collect()
}

#[derive(Clone, Copy, Default)]
struct Biquad {
    b: [f64; 3],
    a: [f64; 2],
    z: [[f64; 2]; 2],
}

impl Biquad {
    /// Filters from the RBJ cookbook.
    fn tune(&mut self, band: &Band) {
        let w = 2.0 * PI * band.freq / RATE as f64;
        let (sin, cos) = w.sin_cos();
        let alpha = sin / (2.0 * band.q);
        let a = 10f64.powf(band.gain / 40.0);
        let r = 2.0 * a.sqrt() * alpha;
        let (b0, b1, b2, a0, a1, a2) = match band.shape {
            Shape::Bell => {
                (1.0 + alpha * a, -2.0 * cos, 1.0 - alpha * a, 1.0 + alpha / a, -2.0 * cos, 1.0 - alpha / a)
            }
            Shape::LowShelf => (
                a * ((a + 1.0) - (a - 1.0) * cos + r),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cos),
                a * ((a + 1.0) - (a - 1.0) * cos - r),
                (a + 1.0) + (a - 1.0) * cos + r,
                -2.0 * ((a - 1.0) + (a + 1.0) * cos),
                (a + 1.0) + (a - 1.0) * cos - r,
            ),
            Shape::HighShelf => (
                a * ((a + 1.0) + (a - 1.0) * cos + r),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cos),
                a * ((a + 1.0) + (a - 1.0) * cos - r),
                (a + 1.0) - (a - 1.0) * cos + r,
                2.0 * ((a - 1.0) - (a + 1.0) * cos),
                (a + 1.0) - (a - 1.0) * cos - r,
            ),
            Shape::LowCut => {
                ((1.0 + cos) / 2.0, -(1.0 + cos), (1.0 + cos) / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
            Shape::HighCut => {
                ((1.0 - cos) / 2.0, 1.0 - cos, (1.0 - cos) / 2.0, 1.0 + alpha, -2.0 * cos, 1.0 - alpha)
            }
        };
        self.b = [b0 / a0, b1 / a0, b2 / a0];
        self.a = [a1 / a0, a2 / a0];
    }

    fn run(&mut self, x: &mut [[f64; 2]]) {
        let ([b0, b1, b2], [a1, a2]) = (self.b, self.a);
        for frame in x {
            for (s, z) in frame.iter_mut().zip(&mut self.z) {
                let y = b0 * *s + z[0];
                z[0] = b1 * *s - a1 * y + z[1];
                z[1] = b2 * *s - a2 * y;
                *s = y;
            }
        }
    }
}

/// What a set of bands does to each frequency, in dB, for drawing the curve.
pub fn response(bands: &[Band], freqs: &[f64]) -> Vec<f64> {
    let filters: Vec<Biquad> = bands
        .iter()
        .map(|b| {
            let mut f = Biquad::default();
            f.tune(b);
            f
        })
        .collect();
    let level = |f: &f64| {
        let w = 2.0 * PI * f / RATE as f64;
        let ((s1, c1), (s2, c2)) = (w.sin_cos(), (2.0 * w).sin_cos());
        let power = |k: [f64; 3]| (k[0] + k[1] * c1 + k[2] * c2).powi(2) + (k[1] * s1 + k[2] * s2).powi(2);
        filters.iter().map(|f| 10.0 * (power(f.b).max(1e-12) / power([1.0, f.a[0], f.a[1]])).log10()).sum()
    };
    freqs.iter().map(level).collect()
}

fn cut(shape: Shape, freq: f64, q: f64) -> Biquad {
    let mut f = Biquad::default();
    f.tune(&Band { id: 0, shape, freq, gain: 0.0, q });
    f
}

/// One block of look-ahead, so the gain is already down when a peak arrives.
struct Limiter {
    held: [Frame; BLOCK],
    held_need: f32,
    gain: f32,
}

impl Limiter {
    fn process(&mut self, x: &[[f64; 2]; BLOCK], out: &mut [Frame; BLOCK]) {
        let peak = x.iter().flatten().fold(0f64, |m, s| m.max(s.abs())) as f32;
        let need = if peak > CEILING { CEILING / peak } else { 1.0 };
        let end = self.held_need.min(need).min(self.gain + (1.0 - self.gain) * 0.05);
        for (i, (out, held)) in out.iter_mut().zip(&self.held).enumerate() {
            let g = self.gain + (end - self.gain) * i as f32 / (BLOCK - 1) as f32;
            *out = held.map(|s| s * g);
        }
        for (held, x) in self.held.iter_mut().zip(x) {
            *held = x.map(|s| s as f32);
        }
        (self.held_need, self.gain) = (need, end);
    }
}

/// Catches clicks and pops. A sample that jumps far past its neighbours in a single
/// step and jumps straight back is a spike, and gets replaced by the middle of the
/// samples around it. The threshold follows how much the music itself jumps, so loud
/// passages never trigger it.
struct Declick {
    prev: [f64; 2],
    env: [f64; 2],
    primed: bool,
}

const CLICK_FLOOR: f64 = 0.02;
const CLICK_MARGIN: f64 = 8.0;

impl Declick {
    fn new() -> Self {
        Self { prev: [0.0; 2], env: [0.0; 2], primed: false }
    }

    fn run(&mut self, x: &mut [[f64; 2]]) {
        for i in 0..x.len() {
            let frame = x[i];
            if !self.primed {
                self.prev = [f64::from(frame[0]), f64::from(frame[1])];
                self.primed = true;
                continue;
            }
            if i + 1 < x.len() {
                let next = x[i + 1];
                let mut fixed = frame;
                for c in 0..2 {
                    let s = f64::from(frame[c]);
                    let jump = s - self.prev[c];
                    self.env[c] += (jump.abs() - self.env[c]) * 0.00002;
                    let back = f64::from(next[c]) - s;
                    let over = (CLICK_MARGIN * self.env[c]).max(CLICK_FLOOR);
                    if jump.abs() > over && back.abs() > over && jump * back < 0.0 {
                        fixed[c] = (self.prev[c] + f64::from(next[c])) / 2.0;
                    }
                }
                x[i] = fixed;
            }
            self.prev = [f64::from(x[i][0]), f64::from(x[i][1])];
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    pub gain_db: f64,
    pub rumble: bool,
    pub declick: bool,
    pub mono: bool,
    pub eq_on: bool,
    pub eq: Vec<Band>,
}

/// Gain, de-click, rumble filter, EQ, limiter.
pub struct Chain {
    gain: Option<f32>,
    declick: Declick,
    rumble: Biquad,
    eq: Vec<(Band, Biquad)>,
    limiter: Limiter,
}

impl Chain {
    pub fn new() -> Self {
        Self {
            gain: None,
            declick: Declick::new(),
            rumble: cut(Shape::LowCut, 25.0, 0.707), // motor rumble and warp wobble
            eq: Vec::with_capacity(MAX_BANDS * 2),
            limiter: Limiter { held: [[0.0; 2]; BLOCK], held_need: 1.0, gain: 1.0 },
        }
    }

    pub fn limiting(&self) -> bool {
        self.limiter.gain < 0.98
    }

    pub fn process(&mut self, set: &Settings, input: &[Frame; BLOCK], out: &mut [Frame; BLOCK]) {
        let target = db_to_gain(set.gain_db);
        let start = self.gain.replace(target).unwrap_or(target);
        let mut x = [[0f64; 2]; BLOCK];
        for (i, (x, frame)) in x.iter_mut().zip(input).enumerate() {
            let g = f64::from(start + (target - start) * i as f32 / (BLOCK - 1) as f32);
            *x = frame.map(|s| f64::from(s) * g);
            if set.mono {
                *x = [(x[0] + x[1]) / 2.0; 2];
            }
        }
        if set.declick {
            self.declick.run(&mut x);
        }
        if set.rumble {
            self.rumble.run(&mut x);
        }
        self.follow(set);
        for (_, filter) in &mut self.eq {
            filter.run(&mut x);
        }
        self.limiter.process(&x, out);
    }

    /// Glide the running filters towards the wanted bands, fading new ones in and removed ones out.
    fn follow(&mut self, set: &Settings) {
        for want in &set.eq {
            if !self.eq.iter().any(|(b, _)| b.id == want.id) && self.eq.len() < self.eq.capacity() {
                let mut filter = Biquad::default();
                filter.tune(&want.neutral());
                self.eq.push((want.neutral(), filter));
            }
        }
        self.eq.retain_mut(|(band, filter)| {
            let want = set.eq.iter().find(|w| w.id == band.id);
            let target = match want {
                Some(w) if w.shape != band.shape => {
                    // Fade the old shape out before starting the new one.
                    if *band == band.neutral() {
                        *band = w.neutral();
                    }
                    band.neutral()
                }
                Some(w) if set.eq_on => *w,
                _ => band.neutral(),
            };
            if *band != target {
                band.glide(&target);
            }
            filter.tune(band);
            want.is_some() || *band != target
        });
    }
}

/// Is there sound beyond noise? Ignores the lows, where mains hum can be as loud as music.
pub fn has_music(mono: &[f32]) -> bool {
    // Fourth-order Butterworth slopes on both sides of 300-5000 Hz.
    let mut x: Vec<[f64; 2]> = mono.iter().map(|&s| [f64::from(s), 0.0]).collect();
    for q in [0.541, 1.307] {
        cut(Shape::LowCut, 300.0, q).run(&mut x);
        cut(Shape::HighCut, 5000.0, q).run(&mut x);
    }
    let settled = &x[(RATE / 10).min(x.len())..];
    let power = settled.iter().map(|s| s[0] * s[0]).sum::<f64>() / settled.len().max(1) as f64;
    power.sqrt() > 10f64.powf(-58.0 / 20.0)
}

/// FIFO between two devices with separate clocks.
///
/// When the fill level drifts away from the target, each read takes slightly more or
/// fewer frames and resamples, instead of dropping audio with a click.
pub struct JitterBuffer {
    target: usize,
    buf: Vec<Frame>,
    r: usize,
    w: usize,
    primed: bool,
    level: f64,
    correcting: i32,
    /// How often the sound broke: the buffer ran dry, or the reader stalled.
    pub breaks: u32,
}

impl JitterBuffer {
    pub fn new(target: usize) -> Self {
        Self { target, buf: vec![[0.0; 2]; RATE], r: 0, w: 0, primed: false, level: target as f64, correcting: 0, breaks: 0 }
    }

    pub fn clear(&mut self) {
        (self.r, self.w, self.primed, self.level, self.correcting) = (0, 0, false, self.target as f64, 0);
    }

    pub fn write(&mut self, x: &[Frame]) {
        let size = self.buf.len();
        for f in x {
            self.buf[self.w % size] = *f;
            self.w += 1;
        }
        if self.w - self.r > self.target * 4 {
            self.r = self.w - self.target; // the reader stalled
            self.breaks += u32::from(self.primed);
            self.level = self.target as f64;
        }
    }

    pub fn read(&mut self, out: &mut [Frame]) {
        let (n, have) = (out.len(), self.w - self.r);
        if n == 0 {
            return;
        }
        if !self.primed {
            if have < self.target + n {
                return out.fill([0.0; 2]);
            }
            self.primed = true;
            self.level = have as f64;
        }
        self.level += (have as f64 - self.level) * 0.05;
        // `have` is measured before a read, so it centres on target + n/2.
        let off = self.level - (self.target as f64 + n as f64 / 2.0);
        if off.abs() > self.target as f64 * 0.3 {
            self.correcting = if off > 0.0 { 1 } else { -1 };
        } else if off * f64::from(self.correcting) <= 0.0 {
            self.correcting = 0;
        }
        let take = (n as i64 + i64::from(self.correcting) * (n / 400).max(1) as i64) as usize;
        if have < take + 1 {
            self.primed = false;
            self.breaks += 1;
            return out.fill([0.0; 2]);
        }
        let (step, size) = (take as f64 / n as f64, self.buf.len());
        for (k, out) in out.iter_mut().enumerate() {
            let pos = k as f64 * step;
            let (i, f) = (pos as usize, pos.fract() as f32);
            let a = self.buf[(self.r + i) % size];
            let b = self.buf[(self.r + i + 1) % size];
            *out = [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f];
        }
        self.r += take;
    }
}

/// The latest output, for the display to analyse.
pub struct Recent {
    ring: Vec<f32>,
    pos: usize,
}

impl Recent {
    const SIZE: usize = 4096;

    pub fn new() -> Self {
        Self { ring: vec![0.0; Self::SIZE], pos: 0 }
    }

    pub fn push(&mut self, x: &[Frame]) {
        for f in x {
            self.ring[self.pos] = (f[0] + f[1]) / 2.0;
            self.pos = (self.pos + 1) % Self::SIZE;
        }
    }

    pub fn copy(&self) -> Vec<f32> {
        [&self.ring[self.pos..], &self.ring[..self.pos]].concat()
    }
}

/// Turns recent output into a spectrum, away from the audio thread.
pub struct Analyzer {
    fft: Arc<dyn RealToComplex<f32>>,
    window: Vec<f32>,
    scale: f32,
    edges: Vec<f64>,
}

impl Analyzer {
    pub const COUNT: usize = 96;

    pub fn new() -> Self {
        let n = Recent::SIZE;
        let window: Vec<f32> =
            (0..n).map(|i| (0.5 - 0.5 * (2.0 * PI * i as f64 / (n - 1) as f64).cos()) as f32).collect();
        Self {
            fft: RealFftPlanner::new().plan_fft_forward(n),
            scale: 2.0 / window.iter().sum::<f32>(),
            window,
            edges: (0..=Self::COUNT)
                .map(|i| 20.0 * 1000f64.powf(i as f64 / Self::COUNT as f64) * n as f64 / RATE as f64)
                .collect(),
        }
    }

    /// Peak level per log-spaced band, in dBFS.
    pub fn bands(&self, mut x: Vec<f32>) -> Vec<f32> {
        x.iter_mut().zip(&self.window).for_each(|(x, w)| *x *= w);
        let mut out = vec![Complex::default(); Recent::SIZE / 2 + 1];
        if self.fft.process(&mut x, &mut out).is_err() {
            return vec![-120.0; Self::COUNT];
        }
        let mag: Vec<f32> = out.iter().map(|c| c.norm() * self.scale).collect();
        self.edges
            .windows(2)
            .map(|e| {
                let mid = (e[0] * e[1]).sqrt();
                let i = mid as usize;
                let between = mag[i] + (mag[i + 1] - mag[i]) * mid.fract() as f32;
                let (lo, hi) = (e[0].ceil() as usize, e[1].floor() as usize + 1);
                let peak = mag[lo..hi.max(lo)].iter().fold(between, |m, x| m.max(*x));
                20.0 * peak.max(1e-6).log10()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine(freq: f64, seconds: f64, level: f64) -> Vec<Frame> {
        (0..(RATE as f64 * seconds) as usize)
            .map(|i| [(level * (2.0 * PI * freq * i as f64 / RATE as f64).sin()) as f32; 2])
            .collect()
    }

    fn settings(eq: Vec<Band>) -> Settings {
        Settings { gain_db: 0.0, rumble: false, declick: false, mono: false, eq_on: true, eq }
    }

    fn run(set: &Settings, x: &[Frame]) -> Vec<Frame> {
        let (mut chain, mut out) = (Chain::new(), [[0.0; 2]; BLOCK]);
        x.as_chunks::<BLOCK>().0.iter()
            .flat_map(|b| {
                chain.process(set, b, &mut out);
                out
            })
            .collect()
    }

    fn level(x: &[Frame]) -> f64 {
        let half = &x[x.len() / 2..];
        10.0 * (half.iter().map(|f| f64::from(f[0]).powi(2)).sum::<f64>() / half.len() as f64).log10()
    }

    fn biggest_jump(x: &[Frame]) -> f32 {
        x.windows(2).map(|w| (w[1][0] - w[0][0]).abs()).fold(0.0, f32::max)
    }

    /// How much the settings change a sine, in dB.
    fn change(set: &Settings, freq: f64) -> f64 {
        let x = sine(freq, 1.0, 0.1);
        level(&run(set, &x)) - level(&x)
    }

    #[test]
    fn bands_shape_the_right_frequencies() {
        let band = |shape, freq, gain, q| settings(vec![Band { id: 7, shape, freq, gain, q }]);
        for (set, freq, expected) in [
            (band(Shape::Bell, 31.0, 9.0, 1.41), 31.0, 9.0),
            (band(Shape::Bell, 740.0, -9.0, 4.0), 740.0, -9.0),
            (band(Shape::Bell, 740.0, -9.0, 4.0), 5000.0, 0.0),
            (band(Shape::LowShelf, 200.0, 6.0, 0.7), 30.0, 6.0),
            (band(Shape::LowShelf, 200.0, 6.0, 0.7), 4000.0, 0.0),
            (band(Shape::HighShelf, 4000.0, -6.0, 0.7), 15000.0, -6.0),
            (band(Shape::LowCut, 100.0, 0.0, 0.707), 100.0, -3.0),
            (band(Shape::HighCut, 8000.0, 0.0, 0.707), 1000.0, 0.0),
            (Settings { eq_on: false, ..band(Shape::Bell, 1000.0, 12.0, 1.0) }, 1000.0, 0.0),
        ] {
            let got = change(&set, freq);
            assert!((got - expected).abs() < 0.3, "{:?} at {freq} Hz: {got}", set.eq);
        }
        let rumble = Settings { rumble: true, ..settings(vec![]) };
        assert!(change(&rumble, 8.0) < -15.0);
    }

    #[test]
    fn editing_bands_while_playing_does_not_click() {
        let x = sine(440.0, 1.5, 0.1);
        let (mut chain, mut out, mut y) = (Chain::new(), [[0.0; 2]; BLOCK], vec![]);
        let band = |shape, freq, q| settings(vec![Band { id: 3, shape, freq, gain: 12.0, q }]);
        for (i, block) in x.as_chunks::<BLOCK>().0.iter().enumerate() {
            let set = match i {
                0..30 => settings(octave_bands(&[3.0; 10])),
                30..60 => band(Shape::Bell, 3000.0, 1.0),
                60..90 => band(Shape::Bell, 300.0, 5.0),
                90..120 => band(Shape::LowCut, 1000.0, 0.7),
                _ => settings(vec![]),
            };
            chain.process(&set, block, &mut out);
            y.extend(out);
        }
        assert!(chain.eq.is_empty());
        // At most 12 dB louder than the sine, with a little room for transients.
        let steepest = 0.1 * 4.0 * 2.0 * PI as f32 * 440.0 / RATE as f32;
        assert!(biggest_jump(&y) < steepest * 1.2);
    }

    #[test]
    fn limiter_never_overshoots() {
        let mut x = sine(700.0, 1.0, 0.3);
        x[20000..20010].fill([8.0; 2]);
        x[30000..36000].iter_mut().for_each(|f| *f = f.map(|s| s * 30.0));
        let peak = run(&settings(vec![]), &x).iter().flatten().fold(0f32, |m, s| m.max(s.abs()));
        assert!(peak <= CEILING + 1e-5, "{peak}");
    }

    #[test]
    fn declick_removes_spikes_without_touching_music() {
        let mut x = sine(440.0, 2.0, 0.2);
        x[48_000] = [5.0, -5.0]; // one-sample clicks
        x[95_000] = [-4.0, 4.0];
        let mut set = settings(vec![]);
        set.declick = true;
        let (clean, raw) = (run(&set, &x), run(&settings(vec![]), &x));
        // With the de-clicker off, the limiter merely tames the clicks; the jumps remain.
        assert!(biggest_jump(&raw) > 0.5, "{}", biggest_jump(&raw));
        // With it on, only the sine's own slope is left.
        let steepest = 0.2 * 2.0 * std::f64::consts::PI * 440.0 / RATE as f64;
        assert!(biggest_jump(&clean) < (steepest * 1.5) as f32, "{}", biggest_jump(&clean));
        // The music itself is untouched.
        assert!((level(&clean) - level(&sine(440.0, 2.0, 0.2))).abs() < 0.1);
    }

    #[test]
    fn jitter_buffer_absorbs_clock_drift_without_gaps() {
        for ppm in [-500.0, 500.0] {
            let (mut buf, x) = (JitterBuffer::new(2880), sine(440.0, 122.0, 0.5));
            let (mut due, mut pos, mut y) = (0.0, 0, vec![]);
            for _ in 0..6000 {
                due += 960.0 * (1.0 + ppm / 1e6);
                while (pos + 480) as f64 <= due {
                    buf.write(&x[pos..pos + 480]);
                    pos += 480;
                }
                let mut out = [[0.0; 2]; 960];
                buf.read(&mut out);
                y.extend(out);
            }
            let y = &y[RATE..];
            // A gap or splice would jump further than the sine's own slope.
            assert!(biggest_jump(y) < 0.5 * 2.0 * PI as f32 * 440.0 / RATE as f32 * 1.1, "{ppm}");
            assert!(level(y) > -9.2);
        }
    }

    #[test]
    fn spectrum_peak_lands_in_the_right_band() {
        let analyzer = Analyzer::new();
        for freq in [60.0, 1000.0, 10000.0] {
            let mut recent = Recent::new();
            recent.push(&sine(freq, 0.2, 0.5));
            let bands = analyzer.bands(recent.copy());
            let (i, peak) = bands.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1)).unwrap();
            let edge = |i: usize| analyzer.edges[i] * RATE as f64 / Recent::SIZE as f64;
            assert!(edge(i) * 0.85 < freq && freq < edge(i + 1) * 1.15, "{freq} in {i}");
            assert!((peak + 6.0).abs() < 1.5, "{peak}");
        }
    }

    #[test]
    fn hum_is_not_music() {
        let mix = |tone: f64| -> Vec<f32> {
            (0..RATE * 4)
                .map(|i| {
                    let t = 2.0 * PI * i as f64 / RATE as f64;
                    (0.03 * (60.0 * t).sin() + 0.0003 * (420.0 * t).sin() + tone * (880.0 * t).sin()) as f32
                })
                .collect()
        };
        assert!(!has_music(&mix(0.0)));
        assert!(has_music(&mix(0.01)));
    }
}
