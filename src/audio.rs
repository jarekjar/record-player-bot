//! Capture, processing, and playback through Windows WASAPI.

use crate::dsp::{self, Analyzer, BLOCK, Chain, Frame, JitterBuffer, RATE, Recent, to_db};
use anyhow::{Context, Result, anyhow, bail};
use parking_lot::Mutex;
use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use wasapi::{AudioClient, Device, DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};
use windows::Win32::System::Threading::AvSetMmThreadCharacteristicsW;
use windows::core::w;

const SONG_SECONDS: usize = 12;

#[derive(Default)]
struct Meters {
    rms: [f32; 2],
    in_peak: f32,
    out_peak: f32,
    limiting: bool,
}

/// What the audio threads and the rest of the app both touch.
struct Shared {
    settings: Mutex<dsp::Settings>,
    meters: Mutex<Meters>,
    recent: Mutex<Recent>,
    discord: Mutex<JitterBuffer>,
    monitor: Mutex<JitterBuffer>,
    /// The latest input, mono, for song recognition.
    heard: Mutex<VecDeque<f32>>,
    volume: Mutex<f32>,
    discord_on: AtomicBool,
    monitor_on: AtomicBool,
    last_block: Mutex<Option<Instant>>,
}

/// A device in use by its own thread, which keeps trying to get it back if it disappears.
struct Stream {
    stop: Arc<AtomicBool>,
    error: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[derive(Default, Clone)]
pub struct Devices {
    pub inputs: Vec<String>,
    pub outputs: Vec<String>,
    pub default_input: Option<String>,
    pub default_output: Option<String>,
}

impl Devices {
    /// A virtual audio cable, as (the input apps record from, the output apps play to).
    pub fn cable(&self) -> Option<(String, String)> {
        self.inputs.iter().find_map(|input| {
            let lower = input.to_lowercase();
            if !(lower.starts_with("cable") || lower.starts_with("hi-fi cable")) {
                return None;
            }
            let output = input.replacen("Output", "Input", 1);
            (output != *input && self.outputs.contains(&output)).then(|| (input.clone(), output))
        })
    }
}

pub struct Levels {
    pub rms: [f32; 2],
    pub in_peak: f32,
    pub out_peak: f32,
    pub limiting: bool,
    pub spectrum: Vec<f32>,
}

pub struct Engine {
    shared: Arc<Shared>,
    analyzer: Analyzer,
    input: Mutex<Option<Stream>>,
    output: Mutex<Option<Stream>>,
    pub devices: Mutex<Devices>,
}

impl Engine {
    pub fn new(settings: dsp::Settings, volume: f32) -> Self {
        Self {
            shared: Arc::new(Shared {
                settings: Mutex::new(settings),
                meters: Mutex::default(),
                recent: Mutex::new(Recent::new()),
                discord: Mutex::new(JitterBuffer::new(RATE * 60 / 1000)),
                monitor: Mutex::new(JitterBuffer::new(RATE * 30 / 1000)),
                heard: Mutex::new(VecDeque::with_capacity(RATE * SONG_SECONDS + BLOCK)),
                volume: Mutex::new(volume),
                discord_on: AtomicBool::new(false),
                monitor_on: AtomicBool::new(false),
                last_block: Mutex::new(None),
            }),
            analyzer: Analyzer::new(),
            input: Mutex::new(None),
            output: Mutex::new(None),
            devices: Mutex::default(),
        }
    }

    pub fn settings(&self) -> dsp::Settings {
        self.shared.settings.lock().clone()
    }

    pub fn change(&self, f: impl FnOnce(&mut dsp::Settings)) {
        f(&mut self.shared.settings.lock());
    }

    pub fn volume(&self) -> f32 {
        *self.shared.volume.lock()
    }

    pub fn set_volume(&self, v: f32) {
        *self.shared.volume.lock() = v;
    }

    pub fn scan(&self) -> Result<Devices> {
        let found = thread::spawn(scan).join().map_err(|_| anyhow!("Couldn't list the audio devices."))??;
        *self.devices.lock() = found.clone();
        Ok(found)
    }

    pub fn open_input(&self, name: Option<String>) {
        let mut slot = self.input.lock();
        *slot = None; // release the device before opening the next
        *self.shared.last_block.lock() = None;
        self.shared.heard.lock().clear();
        *slot = name.map(|n| start("audio-in", n, self.shared.clone(), capture));
    }

    /// Plays what Discord hears, or stops with `None`. Fails if the device can't be opened.
    pub fn open_monitor(&self, name: Option<String>) -> Result<()> {
        let mut slot = self.output.lock();
        *slot = None;
        self.shared.monitor_on.store(false, Relaxed);
        self.shared.monitor.lock().clear();
        let Some(name) = name else { return Ok(()) };
        let stream = start("audio-out", name, self.shared.clone(), playback);
        if let Some(e) = stream.error.lock().clone() {
            bail!(e);
        }
        self.shared.monitor_on.store(true, Relaxed);
        *slot = Some(stream);
        Ok(())
    }

    pub fn monitoring(&self) -> bool {
        self.shared.monitor_on.load(Relaxed)
    }

    pub fn input_error(&self) -> Option<String> {
        self.input.lock().as_ref()?.error.lock().clone()
    }

    pub fn output_error(&self) -> Option<String> {
        self.output.lock().as_ref()?.error.lock().clone()
    }

    pub fn input_ok(&self) -> bool {
        self.shared.last_block.lock().is_some_and(|t| t.elapsed() < Duration::from_secs(1))
    }

    pub fn set_discord(&self, on: bool) {
        if on {
            self.shared.discord.lock().clear();
        }
        self.shared.discord_on.store(on, Relaxed);
    }

    /// Reads the audio meant for Discord.
    pub fn discord_feed(&self) -> impl Fn(&mut [Frame]) + Send + Sync + 'static {
        let shared = self.shared.clone();
        move |out| shared.discord.lock().read(out)
    }

    pub fn levels(&self) -> Option<Levels> {
        if !self.input_ok() {
            return None;
        }
        let (rms, limiting, in_peak, out_peak) = {
            let mut m = self.shared.meters.lock();
            (m.rms, m.limiting, std::mem::take(&mut m.in_peak), std::mem::take(&mut m.out_peak))
        };
        let recent = self.shared.recent.lock().copy();
        Some(Levels {
            rms: rms.map(|v| to_db(v.sqrt())),
            limiting,
            in_peak: to_db(in_peak),
            out_peak: to_db(out_peak),
            spectrum: self.analyzer.bands(recent),
        })
    }

    /// The last 12 seconds of input, once that much has arrived.
    pub fn heard(&self) -> Option<Vec<f32>> {
        let heard = self.shared.heard.lock();
        (heard.len() >= RATE * SONG_SECONDS).then(|| heard.iter().copied().collect())
    }

    pub fn forget_heard(&self) {
        self.shared.heard.lock().clear();
    }

    pub fn close(&self) {
        *self.input.lock() = None;
        *self.output.lock() = None;
    }
}

fn scan() -> Result<Devices> {
    let _ = wasapi::initialize_mta();
    let e = DeviceEnumerator::new()?;
    let names = |direction| -> Result<Vec<String>> {
        let mut names: Vec<String> = vec![];
        for d in &e.get_device_collection(direction)? {
            let name = d?.get_friendlyname()?;
            if !names.contains(&name) {
                names.push(name);
            }
        }
        Ok(names)
    };
    let default = |direction| e.get_default_device(direction).ok()?.get_friendlyname().ok();
    Ok(Devices {
        inputs: names(Direction::Capture)?,
        outputs: names(Direction::Render)?,
        default_input: default(Direction::Capture),
        default_output: default(Direction::Render),
    })
}

/// Uses a device until told to stop, calling the last argument once it is open.
type Job = fn(&str, &Shared, &AtomicBool, &dyn Fn()) -> Result<()>;

/// Runs a device on its own thread and waits until it is open or has failed once.
fn start(thread_name: &str, device: String, shared: Arc<Shared>, job: Job) -> Stream {
    let stop = Arc::new(AtomicBool::new(false));
    let error = Arc::new(Mutex::new(None));
    let (opened, wait) = mpsc::channel();
    let run = {
        let (stop, error) = (stop.clone(), error.clone());
        move || {
            let _ = wasapi::initialize_mta();
            // Ask Windows for audio-priority scheduling. Harmless if refused.
            let _ = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut 0) };
            while !stop.load(Relaxed) {
                let ready = || {
                    *error.lock() = None;
                    let _ = opened.send(());
                };
                if let Err(e) = job(&device, &shared, &stop, &ready) {
                    let mut error = error.lock();
                    if error.is_none() {
                        log::warn!("{device}: {e:#}");
                    }
                    *error = Some(e.to_string());
                }
                let _ = opened.send(());
                for _ in 0..10 {
                    if stop.load(Relaxed) {
                        return;
                    }
                    thread::sleep(Duration::from_millis(100));
                }
            }
        }
    };
    let thread = thread::Builder::new().name(thread_name.into()).spawn(run).ok();
    let _ = wait.recv_timeout(Duration::from_secs(5));
    Stream { stop, error, thread }
}

fn open(name: &str, direction: Direction) -> Result<(AudioClient, wasapi::Handle, usize)> {
    let find = || -> Result<Option<Device>> {
        for d in &DeviceEnumerator::new()?.get_device_collection(direction)? {
            let d = d?;
            if d.get_friendlyname()? == name {
                return Ok(Some(d));
            }
        }
        Ok(None)
    };
    let device = find()?.with_context(|| format!("{name} isn't connected."))?;
    let client = || -> Result<_> {
        let mut client = device.get_iaudioclient()?;
        let channels = usize::from(client.get_mixformat()?.get_nchannels()).clamp(1, 2);
        let format = WaveFormat::new(32, 32, SampleType::Float, RATE, channels, None);
        let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: 300_000 };
        client.initialize_client(&format, direction, mode, None)?;
        let event = client.set_get_eventhandle()?;
        Ok((client, event, channels))
    };
    client().context("Windows couldn't open this device. Another app may be using it.")
}

fn capture(name: &str, shared: &Shared, stop: &AtomicBool, ready: &dyn Fn()) -> Result<()> {
    let (client, event, channels) = open(name, Direction::Capture)?;
    let reader = client.get_audiocaptureclient()?;
    client.start_stream()?;
    ready();
    let mut chain = Chain::new();
    let mut bytes = VecDeque::<u8>::new();
    let (mut block, mut filled, mut out) = ([[0f32; 2]; BLOCK], 0, [[0f32; 2]; BLOCK]);
    let (mut last, mut gaps, mut reported) = (Instant::now(), 0u32, Instant::now());
    let mut first = true;
    let stride = 4 * channels;
    while !stop.load(Relaxed) {
        let _ = event.wait_for_event(200);
        while reader.get_next_packet_size()?.unwrap_or(0) > 0 {
            let packet = reader.read_from_device_to_deque(&mut bytes)?;
            gaps += u32::from(packet.flags.data_discontinuity && !std::mem::take(&mut first));
            last = Instant::now();
        }
        if reported.elapsed() > Duration::from_secs(60) {
            reported = Instant::now();
            report(shared, std::mem::take(&mut gaps));
        }
        if last.elapsed() > Duration::from_secs(3) {
            bail!("{name} stopped sending audio.");
        }
        let whole = bytes.len() / stride * stride;
        for frame in bytes.make_contiguous()[..whole].chunks_exact(stride) {
            let sample = |c: usize| f32::from_le_bytes([0, 1, 2, 3].map(|i| frame[c * 4 + i]));
            block[filled] = [sample(0), sample(channels - 1)];
            filled += 1;
            if filled == BLOCK {
                filled = 0;
                process(shared, &mut chain, &block, &mut out);
            }
        }
        bytes.drain(..whole);
    }
    let _ = client.stop_stream();
    Ok(())
}

/// Notes any breaks in the sound over the last minute, to tell where crackling comes from.
fn report(shared: &Shared, input: u32) {
    let breaks = |buffer: &Mutex<JitterBuffer>| std::mem::take(&mut buffer.lock().breaks);
    let (discord, listen) = (breaks(&shared.discord), breaks(&shared.monitor));
    if input + discord + listen > 0 {
        log::warn!("Sound broke up in the last minute: input {input}, Discord {discord}, Live listen {listen}");
    }
}

fn process(shared: &Shared, chain: &mut Chain, x: &[Frame; BLOCK], y: &mut [Frame; BLOCK]) {
    *shared.last_block.lock() = Some(Instant::now());
    {
        let mut heard = shared.heard.lock();
        heard.extend(x.iter().map(|f| (f[0] + f[1]) / 2.0));
        let extra = heard.len().saturating_sub(RATE * SONG_SECONDS);
        heard.drain(..extra);
    }
    let settings = shared.settings.lock().clone();
    chain.process(&settings, x, y);
    if shared.discord_on.load(Relaxed) {
        shared.discord.lock().write(y);
    }
    if shared.monitor_on.load(Relaxed) {
        shared.monitor.lock().write(y);
    }
    shared.recent.lock().push(y);
    let peak = |x: &[Frame]| x.iter().flatten().fold(0f32, |m, s| m.max(s.abs()));
    let mut m = shared.meters.lock();
    m.in_peak = m.in_peak.max(peak(x) * dsp::db_to_gain(settings.gain_db));
    m.out_peak = m.out_peak.max(peak(y));
    m.limiting = chain.limiting();
    // About 65 ms of averaging here; the needle adds the rest of the VU ballistics.
    for (c, rms) in m.rms.iter_mut().enumerate() {
        *rms += (y.iter().map(|f| f[c] * f[c]).sum::<f32>() / BLOCK as f32 - *rms) * 0.15;
    }
}

fn playback(name: &str, shared: &Shared, stop: &AtomicBool, ready: &dyn Fn()) -> Result<()> {
    let (client, event, channels) = open(name, Direction::Render)?;
    let writer = client.get_audiorenderclient()?;
    client.start_stream()?;
    ready();
    let (mut frames, mut bytes) = (vec![], vec![]);
    while !stop.load(Relaxed) {
        let _ = event.wait_for_event(200);
        let space = client.get_available_space_in_frames()? as usize;
        if space == 0 {
            continue;
        }
        frames.resize(space, [0f32; 2]);
        shared.monitor.lock().read(&mut frames);
        let volume = shared.volume.lock().powi(2);
        bytes.clear();
        for f in &frames {
            if channels == 2 {
                f.iter().for_each(|s| bytes.extend((s * volume).to_le_bytes()));
            } else {
                bytes.extend(((f[0] + f[1]) / 2.0 * volume).to_le_bytes());
            }
        }
        writer.write_to_device(&bytes, None)?;
    }
    let _ = client.stop_stream();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_both_ends_of_a_virtual_cable() {
        let mut d = Devices {
            inputs: ["Line In (Realtek)", "CABLE Output (VB-Audio Virtual Cable)"].map(String::from).into(),
            outputs: ["Speakers", "CABLE Input (VB-Audio Virtual Cable)"].map(String::from).into(),
            ..Default::default()
        };
        let (input, output) = d.cable().unwrap();
        assert!(input.starts_with("CABLE Output") && output.starts_with("CABLE Input"));
        d.outputs.pop();
        assert_eq!(d.cable(), None);
    }
}
