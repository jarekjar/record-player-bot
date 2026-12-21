//! Shows the app's own window as a webcam, through the OBS virtual camera.

use anyhow::{Context as _, Result, anyhow, bail};
use parking_lot::Mutex;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::atomic::{Ordering, fence};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, INVALID_HANDLE_VALUE, POINT, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, FILE_MAP_READ, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    OpenFileMappingW, PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::UI::WindowsAndMessaging::GetClientRect;
use windows::core::HSTRING;
use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings,
    SecondaryWindowSettings, Settings,
};
use windows_capture::window::Window;

const WIDTH: usize = 1920;
const HEIGHT: usize = 1080;
const FPS: u64 = 30;

/// The page as captured, in BGRA.
struct Page {
    width: usize,
    height: usize,
    pixels: Vec<u8>,
}

/// OBS's virtual camera reads frames from this shared memory, laid out as in
/// obs-studio/shared/obs-shared-memory-queue.
struct ObsQueue {
    handle: HANDLE,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
}

// SAFETY: the mapping belongs to the process, not to a thread.
unsafe impl Send for ObsQueue {}

impl ObsQueue {
    const FRAME: usize = WIDTH * HEIGHT * 3 / 2;
    const HEADER: usize = 96;
    const SLOT: usize = (Self::FRAME + 32).next_multiple_of(32);
    const SIZE: usize = Self::HEADER + Self::SLOT * 3;

    fn create(name: &str) -> Result<Self> {
        let name = HSTRING::from(name);
        // SAFETY: plain Win32 calls; every offset written below is inside SIZE.
        unsafe {
            if let Ok(other) = OpenFileMappingW(FILE_MAP_READ.0, false, &name) {
                let _ = CloseHandle(other);
                bail!("Another app is using the OBS virtual camera. Stop it there first.");
            }
            let handle =
                CreateFileMappingW(INVALID_HANDLE_VALUE, None, PAGE_READWRITE, 0, Self::SIZE as u32, &name)?;
            let view = MapViewOfFile(handle, FILE_MAP_ALL_ACCESS, 0, 0, 0);
            if view.Value.is_null() {
                let _ = CloseHandle(handle);
                bail!("Couldn't open the OBS virtual camera.");
            }
            let queue = Self { handle, view };
            for i in 0..3 {
                queue.set(3 + i, (Self::HEADER + Self::SLOT * i) as u32);
            }
            queue.set(7, WIDTH as u32);
            queue.set(8, HEIGHT as u32);
            queue.set(10, (10_000_000 / FPS) as u32); // 100 ns units; the high half stays zero
            queue.set(2, 1); // starting
            Ok(queue)
        }
    }

    /// Header words: 0 write index, 1 read index, 2 state, 3-5 offsets, 7 width, 8 height, 10 interval.
    unsafe fn set(&self, word: usize, value: u32) {
        unsafe { self.view.Value.cast::<u32>().add(word).write_volatile(value) }
    }

    fn send(&self, count: u32, nv12: &[u8], time: Duration) {
        assert_eq!(nv12.len(), Self::FRAME);
        // SAFETY: the slot is inside the mapping, and the length was just checked.
        unsafe {
            self.set(0, count);
            let slot = self.view.Value.cast::<u8>().add(Self::HEADER + Self::SLOT * (count as usize % 3));
            slot.cast::<u64>().write_volatile(time.as_nanos() as u64);
            slot.add(32).copy_from_nonoverlapping(nv12.as_ptr(), nv12.len());
            fence(Ordering::Release);
            self.set(1, count);
            self.set(2, 2); // ready
        }
    }
}

impl Drop for ObsQueue {
    fn drop(&mut self) {
        // SAFETY: both were opened in `create` and are closed once.
        unsafe {
            self.set(2, 3); // stopping
            let _ = UnmapViewOfFile(self.view);
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Where the page sits in a captured frame, leaving out the title bar and borders.
fn client_area(hwnd: HWND, width: u32, height: u32) -> Option<[u32; 4]> {
    let (mut outer, mut inner, mut origin) = (RECT::default(), RECT::default(), POINT::default());
    // SAFETY: the structs match the sizes passed.
    unsafe {
        let size = size_of::<RECT>() as u32;
        DwmGetWindowAttribute(hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut outer).cast(), size).ok()?;
        GetClientRect(hwnd, &mut inner).ok()?;
        let _ = ClientToScreen(hwnd, &mut origin);
    }
    if inner.right < 2 || inner.bottom < 2 || outer.right <= outer.left {
        return None; // minimized
    }
    let x = (origin.x - outer.left).max(0) as u32;
    let y = (origin.y - outer.top).max(0) as u32;
    let (right, bottom) = (width.min(x + inner.right as u32), height.min(y + inner.bottom as u32));
    (right > x + 1 && bottom > y + 1).then_some([x, y, right, bottom])
}

/// Scale the page into the 16:9 picture, fill the rest with its edge colour, and convert to NV12.
fn draw(page: &Page, flip: bool, out: &mut [u8]) {
    let scale = (WIDTH as f32 / page.width as f32).min(HEIGHT as f32 / page.height as f32);
    let (w, h) = ((page.width as f32 * scale) as usize, (page.height as f32 * scale) as usize);
    let (left, top) = ((WIDTH - w) / 2, (HEIGHT - h) / 2);
    // Each output position as (source pixel, how far towards the next one, 0-256).
    let map = |size: usize, start: usize, len: usize, source: usize| -> Vec<Option<(usize, i32)>> {
        (0..size)
            .map(|i| {
                let i = i.checked_sub(start).filter(|i| *i < len)?;
                let pos = ((i as f32 + 0.5) / scale - 0.5).clamp(0.0, (source - 1) as f32 - 0.001);
                Some((pos as usize, (pos.fract() * 256.0) as i32))
            })
            .collect()
    };
    let mut columns = map(WIDTH, left, w, page.width);
    if flip {
        columns.reverse();
    }
    let rows = map(HEIGHT, top, h, page.height);
    let stride = page.width * 4;
    let edge = [0, 1, 2].map(|c| i32::from(page.pixels[2 * stride + 8 + c]));
    let pixel = |row: Option<(usize, i32)>, column: Option<(usize, i32)>| -> [i32; 3] {
        let (Some((y, fy)), Some((x, fx))) = (row, column) else { return edge };
        let i = y * stride + x * 4;
        [0, 1, 2].map(|c| {
            let at = |o: usize| i32::from(page.pixels[i + o + c]);
            let (a, b) = (at(0) * (256 - fx) + at(4) * fx, at(stride) * (256 - fx) + at(stride + 4) * fx);
            (a * (256 - fy) + b * fy) >> 16
        })
    };

    // Two rows of luma share one row of chroma, so work in strips of whole pairs.
    let (luma, chroma) = out.split_at_mut(WIDTH * HEIGHT);
    let strip = HEIGHT / 4;
    thread::scope(|s| {
        for (n, (luma, chroma)) in
            luma.chunks_mut(WIDTH * strip).zip(chroma.chunks_mut(WIDTH * strip / 2)).enumerate()
        {
            let (rows, columns, pixel) = (&rows, &columns, &pixel);
            s.spawn(move || {
                for (y, line) in luma.as_chunks_mut::<WIDTH>().0.iter_mut().enumerate() {
                    let row = rows[n * strip + y];
                    let uv = y / 2 * WIDTH;
                    for (x, luma) in line.iter_mut().enumerate() {
                        let [b, g, r] = pixel(row, columns[x]);
                        // BT.709, studio range.
                        *luma = ((47 * r + 157 * g + 16 * b + 128) / 256 + 16) as u8;
                        if x % 2 == 0 && y % 2 == 0 {
                            chroma[uv + x] = ((-26 * r - 86 * g + 112 * b + 128) / 256 + 128) as u8;
                            chroma[uv + x + 1] = ((112 * r - 102 * g - 10 * b + 128) / 256 + 128) as u8;
                        }
                    }
                }
            });
        }
    });
}

struct Capture {
    hwnd: isize,
    page: Arc<Mutex<Option<Page>>>,
    closed: Arc<AtomicBool>,
}

impl GraphicsCaptureApiHandler for Capture {
    type Flags = (isize, Arc<Mutex<Option<Page>>>, Arc<AtomicBool>);
    type Error = anyhow::Error;

    fn new(ctx: Context<Self::Flags>) -> Result<Self> {
        let (hwnd, page, closed) = ctx.flags;
        Ok(Self { hwnd, page, closed })
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, _: InternalCaptureControl) -> Result<()> {
        let hwnd = HWND(self.hwnd as *mut _);
        if let Some([x0, y0, x1, y1]) = client_area(hwnd, frame.width(), frame.height()) {
            let buffer = frame.buffer_crop(x0, y0, x1, y1)?;
            let (width, height) = ((x1 - x0) as usize, (y1 - y0) as usize);
            let mut pixels = vec![];
            let tight = buffer.as_nopadding_buffer(&mut pixels);
            let pixels = tight[..width * height * 4].to_vec();
            *self.page.lock() = Some(Page { width, height, pixels });
        }
        Ok(())
    }

    fn on_closed(&mut self) -> Result<()> {
        self.closed.store(true, Relaxed);
        Ok(())
    }
}

struct Running {
    stop: Arc<AtomicBool>,
    capture: Option<CaptureControl<Capture, anyhow::Error>>,
    sender: Option<JoinHandle<()>>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(c) = self.capture.take() {
            let _ = c.stop();
        }
        if let Some(s) = self.sender.take() {
            let _ = s.join();
        }
    }
}

#[derive(Default)]
pub struct Camera {
    running: Mutex<Option<Running>>,
    pub flip: Arc<AtomicBool>,
}

impl Camera {
    pub fn on(&self) -> bool {
        self.running.lock().as_ref().is_some_and(|r| !r.stop.load(Relaxed))
    }

    pub fn stop(&self) {
        *self.running.lock() = None;
    }

    pub fn start(&self, hwnd: isize) -> Result<()> {
        if self.on() {
            return Ok(());
        }
        if !obs_installed() {
            bail!("The camera needs OBS Studio, which provides the virtual camera. Install it, then try again.");
        }
        *self.running.lock() = Some(self.run(hwnd, "OBSVirtualCamVideo")?);
        Ok(())
    }

    fn run(&self, hwnd: isize, name: &str) -> Result<Running> {
        let queue = ObsQueue::create(name)?;
        let page = Arc::new(Mutex::new(None));
        let stop = Arc::new(AtomicBool::new(false));
        let settings = Settings::new(
            Window::from_raw_hwnd(hwnd as *mut _),
            CursorCaptureSettings::WithoutCursor,
            DrawBorderSettings::WithoutBorder,
            SecondaryWindowSettings::Default,
            MinimumUpdateIntervalSettings::Custom(Duration::from_millis(900 / FPS)),
            DirtyRegionSettings::Default,
            ColorFormat::Bgra8,
            (hwnd, page.clone(), stop.clone()),
        );
        let capture = Capture::start_free_threaded(settings).map_err(|e| anyhow!("Couldn't capture the window. ({e})"))?;
        let (flip, stopped) = (self.flip.clone(), stop.clone());
        let sender = thread::Builder::new().name("camera".into()).spawn(move || {
            let mut picture = vec![16u8; ObsQueue::FRAME];
            picture[WIDTH * HEIGHT..].fill(128);
            let started = Instant::now();
            for count in 1u32.. {
                if stopped.load(Relaxed) {
                    return;
                }
                let new = page.lock().take();
                if let Some(page) = new {
                    draw(&page, flip.load(Relaxed), &mut picture);
                }
                queue.send(count, &picture, started.elapsed());
                let next = Duration::from_micros(1_000_000 / FPS) * count;
                thread::sleep(next.saturating_sub(started.elapsed()));
            }
        });
        Ok(Running { stop, capture: Some(capture), sender: Some(sender.context("Couldn't start the camera.")?) })
    }
}

/// OBS registers its camera as a DirectShow device with a fixed id.
fn obs_installed() -> bool {
    use windows::Win32::System::Registry::{HKEY_CLASSES_ROOT, KEY_READ, RegCloseKey, RegOpenKeyExW};
    let path = windows::core::w!("CLSID\\{A3FCE0F5-3493-419F-958A-ABA1250EC20B}");
    let mut key = Default::default();
    // SAFETY: the key is closed only if it was opened.
    unsafe {
        let found = RegOpenKeyExW(HKEY_CLASSES_ROOT, path, None, KEY_READ, &mut key).is_ok();
        if found {
            let _ = RegCloseKey(key);
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn draws_the_page_in_the_middle_and_can_flip_it() {
        // Left half white, right half black, and half as wide as the picture.
        let (width, height) = (480, 540);
        let pixels = (0..width * height).flat_map(|i| [if i % width < 240 { 255 } else { 0 }; 4]).collect();
        let page = Page { width, height, pixels };
        let mut out = vec![0; ObsQueue::FRAME];
        for (flip, left, right) in [(false, 235, 16), (true, 16, 235)] {
            draw(&page, flip, &mut out);
            let middle = &out[540 * WIDTH..541 * WIDTH];
            assert_eq!((middle[600], middle[1300]), (left, right));
            assert_eq!(middle[100], 235, "the sides take the page's edge colour");
        }
        assert!(out[WIDTH * HEIGHT..].iter().all(|c| (127..=129).contains(c)), "grey has no colour");
    }

    #[test]
    fn other_programs_can_read_the_frames() {
        let name = format!("RecordPlayerTest{}", std::process::id());
        let queue = ObsQueue::create(&name).unwrap();
        assert!(ObsQueue::create(&name).is_err(), "one writer at a time");
        queue.send(4, &vec![77; ObsQueue::FRAME], Duration::from_nanos(9));
        // SAFETY: reads stay inside the mapping made above.
        unsafe {
            let words = std::slice::from_raw_parts(queue.view.Value.cast::<u32>(), 24);
            assert_eq!((words[0], words[1], words[2]), (4, 4, 2));
            assert_eq!((words[7], words[8], words[10]), (1920, 1080, 333_333));
            let slot = queue.view.Value.cast::<u8>().add(words[3 + 4 % 3] as usize);
            assert_eq!((slot.cast::<u64>().read(), slot.add(32).read()), (9, 77));
        }
    }

    /// Run with CAMERA_TEST_WINDOW set to a window handle. Writes camera.nv12, 1920x1080.
    #[test]
    #[ignore = "captures a real window"]
    fn captures_a_real_window() {
        let hwnd = std::env::var("CAMERA_TEST_WINDOW").unwrap().parse().unwrap();
        let name = format!("RecordPlayerWindowTest{}", std::process::id());
        let _running = Camera::default().run(hwnd, &name).unwrap();
        thread::sleep(Duration::from_secs(3));
        // SAFETY: the mapping was just made by `run`, which keeps it open.
        unsafe {
            let handle = OpenFileMappingW(FILE_MAP_READ.0, false, &HSTRING::from(name)).unwrap();
            let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, ObsQueue::SIZE).Value.cast::<u8>();
            let words = std::slice::from_raw_parts(view.cast::<u32>(), 24);
            assert!((60..=95).contains(&words[1]), "{} frames in 3 seconds", words[1]);
            let frame = view.add(words[3 + words[1] as usize % 3] as usize + 32);
            std::fs::write("camera.nv12", std::slice::from_raw_parts(frame, ObsQueue::FRAME)).unwrap();
        }
    }
}
