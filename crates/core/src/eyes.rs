//! Screen capture. Adapted from Freefall's `win/capture.rs` (MIT, Copyright
//! (c) 2026 Freefall contributors): Windows.Graphics.Capture of one monitor,
//! D3D11 readback, WIC JPEG.
//!
//! Breeze's own windows ask Windows to leave them out of capture
//! (`hide_from_capture`), so the model never sees the bar or its own drawings.
//! Password manager windows are blacked out before anything is encoded.

use std::sync::RwLock;
use std::time::{Duration, Instant};

use freefall_client_core::privacy::{black_out, visible_vaults};
use freefall_windows::frame::{self, Bgra};
use freefall_windows::win::jpeg::Jpeg;
use freefall_windows::win::probe;
use freefall_windows::winlist::{self, RawWindow};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{HMODULE, HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
    ID3D11Multithread, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
    MonitorFromWindow,
};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    MONITORINFOF_PRIMARY, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
};
use windows::core::{BOOL, Interface};

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;
const FIRST_FRAME_WAIT: Duration = Duration::from_secs(2);
/// Every `STEP`th pixel each way is compared to tell whether the screen moved.
const STEP: usize = 16;

fn err(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| format!("screen capture: {what}: {e}")
}

/// Leave a window out of screenshots, screen sharing and recordings, or put
/// it back. Needs Windows 10 version 2004 or later.
pub fn hide_from_capture(hwnd: isize, hide: bool) -> Result<(), String> {
    let affinity = if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: a window handle of this process; a stale one only fails.
    unsafe { SetWindowDisplayAffinity(HWND(hwnd as *mut _), affinity) }.map_err(err("display affinity"))
}

/// Apps the user keeps from Breeze, by program name.
static PRIVATE: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub fn set_private(apps: &[String]) {
    let l = apps.iter().map(|a| app_name(a)).filter(|a| !a.is_empty()).collect();
    *PRIVATE.write().unwrap_or_else(|e| e.into_inner()) = l;
}

/// `C:\\Apps\\Outlook.EXE` and `Outlook` are both `outlook`.
pub fn app_name(path: &str) -> String {
    let f = path.trim().rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
    f.trim_end_matches(".exe").to_string()
}

pub fn is_private(app: &str) -> bool {
    let l = PRIVATE.read().unwrap_or_else(|e| e.into_inner());
    !l.is_empty() && l.contains(&app_name(app))
}

fn program(pid: u32) -> String {
    probe::image_path(pid).map(|p| app_name(&p)).unwrap_or_default()
}

/// The visible parts of the private apps' windows.
fn private_windows() -> Vec<[f64; 4]> {
    if PRIVATE.read().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return vec![];
    }
    let all = probe::raw_windows();
    visible_vaults(
        &all,
        |w| w.on_screen() && is_private(&program(winlist::owner(w).0)),
        |w| w.on_screen() && !w.see_through && !w.excluded_from_capture,
        RawWindow::rect,
    )
}

/// The private app a click at this point would land in, if any.
pub fn private_at(x: f64, y: f64) -> Option<String> {
    let inside = |r: [f64; 4]| x >= r[0] && y >= r[1] && x < r[0] + r[2] && y < r[1] + r[3];
    if PRIVATE.read().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return None;
    }
    let me = std::process::id();
    let all = probe::raw_windows();
    let hit = all.iter().find(|w| w.pid != me && w.on_screen() && !w.see_through && inside(w.rect()))?;
    Some(program(winlist::owner(hit).0)).filter(|a| is_private(a))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Monitor {
    handle: isize,
    /// `[left, top, right, bottom]`, physical pixels.
    pub rect: [i32; 4],
    pub primary: bool,
}

impl Monitor {
    /// `[x, y, w, h]` in global physical pixels.
    pub fn region(&self) -> [f64; 4] {
        let [l, t, r, b] = self.rect;
        [l as f64, t as f64, (r - l) as f64, (b - t) as f64]
    }
}

unsafe extern "system" fn collect(m: HMONITOR, _: HDC, _: *mut RECT, lparam: LPARAM) -> BOOL {
    // SAFETY: lparam is the &mut Vec passed below, alive for the call.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<Monitor>) };
    let mut info = MONITORINFO {
        cbSize: size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    // SAFETY: a monitor handle from the enumeration and a sized struct.
    if unsafe { GetMonitorInfoW(m, &mut info) }.as_bool() {
        let r = info.rcMonitor;
        out.push(Monitor {
            handle: m.0 as isize,
            rect: [r.left, r.top, r.right, r.bottom],
            primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
        });
    }
    BOOL(1)
}

/// Connected monitors, the primary one first.
pub fn monitors() -> Vec<Monitor> {
    let mut found: Vec<Monitor> = Vec::new();
    // SAFETY: the callback only pushes into `found`, which outlives the call.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(collect), LPARAM(&mut found as *mut _ as isize)) };
    found.sort_by_key(|m| (!m.primary, m.rect[0], m.rect[1]));
    found
}

/// The number (from 1) of the monitor a window is on.
pub fn monitor_of_window(hwnd: isize, all: &[Monitor]) -> Option<u32> {
    // SAFETY: a plain query; a stale handle answers the primary monitor.
    let m = unsafe { MonitorFromWindow(HWND(hwnd as *mut _), MONITOR_DEFAULTTOPRIMARY) };
    number_of(m, all)
}

pub fn monitor_of_point(x: i32, y: i32, all: &[Monitor]) -> Option<u32> {
    // SAFETY: a plain query.
    let m = unsafe { MonitorFromPoint(POINT { x, y }, MONITOR_DEFAULTTOPRIMARY) };
    number_of(m, all)
}

fn number_of(m: HMONITOR, all: &[Monitor]) -> Option<u32> {
    all.iter().position(|x| x.handle == m.0 as isize).map(|i| i as u32 + 1)
}

struct D3d {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt: IDirect3DDevice,
}

impl D3d {
    fn new() -> Result<D3d, String> {
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        // SAFETY: out pointers are valid for the call.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(err("graphics device"))?;
        let device = device.ok_or("screen capture: no graphics device")?;
        let context = context.ok_or("screen capture: no graphics context")?;
        // The frame pool uses this device from Windows' own thread.
        let guard: ID3D11Multithread = context.cast().map_err(err("multithread"))?;
        // SAFETY: a valid context; the call only sets a flag.
        let _ = unsafe { guard.SetMultithreadProtected(true) };
        let dxgi: IDXGIDevice = device.cast().map_err(err("DXGI device"))?;
        // SAFETY: a valid DXGI device.
        let winrt: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .and_then(|i| i.cast())
            .map_err(err("WinRT device"))?;
        Ok(D3d { device, context, winrt })
    }

    fn read(&self, texture: &ID3D11Texture2D, size: SizeInt32) -> Result<Bgra, String> {
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: valid out pointers; the staging texture is created, copied,
        // mapped and unmapped on this thread, and read only while mapped.
        unsafe {
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging: Option<ID3D11Texture2D> = None;
            self.device
                .CreateTexture2D(&desc, None, Some(&mut staging))
                .map_err(err("staging texture"))?;
            let staging = staging.ok_or("screen capture: no staging texture")?;
            self.context.CopyResource(&staging, texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(err("map"))?;
            let w = (size.Width.max(1) as u32).min(desc.Width);
            let h = (size.Height.max(1) as u32).min(desc.Height);
            let pitch = mapped.RowPitch as usize;
            let row = w as usize * 4;
            // The last row may end right after its pixels: never claim more.
            let img = if mapped.pData.is_null() || pitch < row {
                Err("screen capture: short texture".into())
            } else {
                let len = pitch * (h as usize - 1) + row;
                Bgra::from_rows(w, h, pitch, std::slice::from_raw_parts(mapped.pData as *const u8, len))
            };
            self.context.Unmap(&staging, 0);
            img
        }
    }
}

/// One open monitor capture and its last frame (Windows sends a frame only
/// when something on the monitor changed).
struct Stream {
    monitor: Monitor,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    last: Option<Bgra>,
}

impl Stream {
    fn open(d3d: &D3d, monitor: Monitor) -> Result<Stream, String> {
        let interop =
            windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(err("interop"))?;
        // SAFETY: a monitor handle from EnumDisplayMonitors.
        let item: GraphicsCaptureItem =
            unsafe { interop.CreateForMonitor(HMONITOR(monitor.handle as *mut _)) }.map_err(err("monitor"))?;
        let size = item.Size().map_err(err("size"))?;
        let pool =
            Direct3D11CaptureFramePool::CreateFreeThreaded(&d3d.winrt, FORMAT, 2, size).map_err(err("frame pool"))?;
        let session = pool.CreateCaptureSession(&item).map_err(err("session"))?;
        // Windows' yellow frame around the screen: Breeze shows its own bar
        // for as long as it can see the screen. Older systems keep the frame.
        let _ = session.SetIsBorderRequired(false);
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture().map_err(err("start"))?;
        Ok(Stream { monitor, pool, session, size, last: None })
    }

    /// Take in what Windows queued; true when a newer frame arrived.
    fn pump(&mut self, d3d: &D3d) -> Result<bool, String> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(f) {
                let _ = old.Close();
            }
        }
        let Some(f) = newest else { return Ok(false) };
        let content = f.ContentSize().map_err(err("content size"))?;
        if !frame::has_pixels(content.Width, content.Height) {
            let _ = f.Close();
            return Ok(false);
        }
        let surface = f.Surface().map_err(err("surface"))?;
        let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(err("surface access"))?;
        // SAFETY: the surface wraps a D3D11 texture on our device.
        let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(err("texture"))?;
        let img = d3d.read(&texture, content);
        let _ = f.Close();
        if content.Width != self.size.Width || content.Height != self.size.Height {
            self.pool.Recreate(&d3d.winrt, FORMAT, 2, content).map_err(err("recreate"))?;
            self.size = content;
        }
        self.last = Some(img?);
        Ok(true)
    }

    fn latest(&mut self, d3d: &D3d) -> Result<&Bgra, String> {
        let deadline = Instant::now() + FIRST_FRAME_WAIT;
        self.pump(d3d)?;
        while self.last.is_none() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(8));
            self.pump(d3d)?;
        }
        self.last.as_ref().ok_or_else(|| "screen capture: Windows sent no picture".into())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// One encoded picture of a monitor, or of part of it.
#[derive(Clone, Debug)]
pub struct Shot {
    pub jpeg: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The area shown, `[x, y, w, h]` in global physical pixels.
    pub region: [f64; 4],
}

/// Lives on one thread with COM initialized (`freefall_windows::win::init`).
pub struct Eyes {
    d3d: D3d,
    jpeg: Jpeg,
    stream: Option<Stream>,
    motion: Motion,
    born: Instant,
}

impl Eyes {
    pub fn new() -> Result<Eyes, String> {
        let supported =
            GraphicsCaptureSession::IsSupported().map_err(|e| format!("{} ({:#010x})", e.message(), e.code().0));
        if !matches!(supported, Ok(true)) {
            return Err("screen capture is not available in this Windows session".into());
        }
        Ok(Eyes { d3d: D3d::new()?, jpeg: Jpeg::new()?, stream: None, motion: Motion::default(), born: Instant::now() })
    }

    /// Stop looking: closes the capture, so nothing is read while idle.
    pub fn close(&mut self) {
        self.stream = None;
    }

    fn stream(&mut self, monitor: Monitor) -> Result<&mut Stream, String> {
        if self.stream.as_ref().is_none_or(|s| s.monitor != monitor) {
            self.stream = None;
            self.stream = Some(Stream::open(&self.d3d, monitor)?);
        }
        Ok(self.stream.as_mut().unwrap())
    }

    /// The raw pixels of a monitor now.
    pub fn pixels(&mut self, monitor: Monitor) -> Result<Bgra, String> {
        self.stream(monitor)?;
        let d3d = &self.d3d;
        self.stream.as_mut().unwrap().latest(d3d).cloned()
    }

    /// A JPEG of `area` of the monitor (all of it when None), at most
    /// `max_edge` pixels on its long side.
    pub fn shoot(&mut self, monitor: Monitor, area: Option<[f64; 4]>, max_edge: u32) -> Result<Shot, String> {
        let region = area.unwrap_or(monitor.region());
        let img = self.pixels(monitor)?;
        let mut img = frame::crop(&img, [monitor.rect[0] as f64, monitor.rect[1] as f64], region)?;
        let mut hide = probe::password_manager_windows();
        hide.extend(private_windows());
        black_out(&mut img.data, img.width, img.height, 4, region, &hide);
        let img = frame::fit(img, max_edge);
        Ok(Shot { jpeg: self.jpeg.encode(&img)?, width: img.width, height: img.height, region })
    }

    /// Wait until the picture stops changing: `quiet` without a visible
    /// change, or `max` in total. A video never settles, so areas that have
    /// moved for a while on end don't count.
    pub fn settle(&mut self, monitor: Monitor, quiet: Duration, max: Duration, stop: &dyn Fn() -> bool) {
        let start = Instant::now();
        let mut before = match self.pixels(monitor) {
            Ok(img) => sample(&img),
            Err(_) => return,
        };
        let mut still_since = Instant::now();
        while start.elapsed() < max && still_since.elapsed() < quiet && !stop() {
            std::thread::sleep(Duration::from_millis(16));
            let d3d = &self.d3d;
            let Some(s) = self.stream.as_mut() else { return };
            if !s.pump(d3d).unwrap_or(false) {
                continue;
            }
            let Some(img) = s.last.as_ref() else { return };
            let (now, cols) = (sample(img), columns(img.width as usize));
            if self.motion.feed(&before, &now, cols, self.born.elapsed()) > 0.004 {
                still_since = Instant::now();
            }
            before = now;
        }
    }

    pub fn encode(&self, img: &Bgra) -> Result<Vec<u8>, String> {
        self.jpeg.encode(img)
    }
}

fn sample(img: &Bgra) -> Vec<u8> {
    let (w, h) = (img.width as usize, img.height as usize);
    let mut out = Vec::with_capacity((w / STEP + 1) * (h / STEP + 1));
    for y in (STEP / 2..h).step_by(STEP) {
        for x in (STEP / 2..w).step_by(STEP) {
            let i = (y * w + x) * 4;
            let p = &img.data[i..i + 3];
            out.push(((p[0] as u16 + 2 * p[1] as u16 + p[2] as u16) / 4) as u8);
        }
    }
    out
}

fn columns(width: usize) -> usize {
    (width.saturating_sub(STEP / 2)).div_ceil(STEP)
}

/// Tells a change (a page opening) from motion that goes on and on (a video).
#[derive(Default)]
struct Motion {
    tiles: Vec<Tile>,
}

#[derive(Clone, Default)]
struct Tile {
    /// When the current stretch of motion began and was last seen.
    since: Duration,
    seen: Duration,
    /// Its motion doesn't count until then.
    ignored: Duration,
}

impl Motion {
    /// Sampled points per side of a tile.
    const SIDE: usize = 8;
    /// Longer than a menu opening or a page scrolling.
    const ON_AND_ON: Duration = Duration::from_millis(350);
    /// Long enough to cover the model's next turn.
    const REMEMBER: Duration = Duration::from_secs(5);

    /// The share of sampled points that differ visibly, without the areas
    /// that never stop. `t` is any clock that only goes forward.
    fn feed(&mut self, a: &[u8], b: &[u8], cols: usize, t: Duration) -> f64 {
        if a.len() != b.len() || a.is_empty() || cols == 0 {
            self.tiles.clear();
            return 1.0;
        }
        let wide = cols.div_ceil(Self::SIDE);
        let n = wide * a.len().div_ceil(cols).div_ceil(Self::SIDE);
        if self.tiles.len() != n {
            self.tiles = vec![Tile::default(); n];
        }
        let mut moved = vec![0u32; n];
        for (i, (x, y)) in a.iter().zip(b).enumerate() {
            if x.abs_diff(*y) > 10 {
                moved[i / cols / Self::SIDE * wide + i % cols / Self::SIDE] += 1;
            }
        }
        let mut counted = 0;
        for (tile, m) in self.tiles.iter_mut().zip(moved).filter(|(_, m)| *m > 0) {
            if t.saturating_sub(tile.seen) > Duration::from_millis(200) {
                tile.since = t;
            }
            tile.seen = t;
            if t - tile.since > Self::ON_AND_ON {
                tile.ignored = t + Self::REMEMBER;
            }
            if tile.ignored <= t {
                counted += m;
            }
        }
        counted as f64 / a.len() as f64
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLS: usize = 120;
    const ROWS: usize = 67;

    /// Feeds frames 33 ms apart; `paint(frame, column, row)` is a pixel.
    /// Answers when nothing had counted as a change for 140 ms.
    fn settles(m: &mut Motion, from: u64, paint: impl Fn(u64, usize, usize) -> u8) -> Option<u64> {
        let frame = |f: u64| -> Vec<u8> { (0..COLS * ROWS).map(|i| paint(f, i % COLS, i / COLS)).collect() };
        let mut still = 0;
        for f in 1..34 {
            if m.feed(&frame(f - 1), &frame(f), COLS, Duration::from_millis(from + f * 33)) > 0.004 {
                still = f;
            }
            if (f - still) * 33 >= 140 {
                return Some(f * 33);
            }
        }
        None
    }

    #[test]
    fn private_apps_are_known_by_program() {
        assert_eq!(app_name(r"C:\Program Files\Mail\OUTLOOK.EXE"), "outlook");
        assert_eq!(app_name(" Signal "), "signal");
        set_private(&["Signal.exe".into(), " ".into()]);
        assert!(is_private(r"C:\Apps\signal.exe") && is_private("Signal"));
        assert!(!is_private("signaller") && !is_private(""));
        set_private(&[]);
        assert!(!is_private("signal"));
    }

    #[test]
    fn a_video_does_not_hold_things_up() {
        let video = |f: u64, x: usize, y: usize| if (50..80).contains(&x) && (20..52).contains(&y) { (f * 40 % 256) as u8 } else { 9 };
        let mut m = Motion::default();
        let first = settles(&mut m, 1000, video).expect("settles at all");
        assert!(first < 600, "{first} ms");
        // The next step already knows about it.
        let next = settles(&mut m, 3500, video).unwrap();
        assert!(next <= 170, "{next} ms");
    }

    #[test]
    fn a_page_that_scrolls_is_waited_for() {
        let mut m = Motion::default();
        // Everything moves for 300 ms, next to a video.
        let page = |f: u64, x: usize, y: usize| if x > 90 { (f * 40 % 256) as u8 } else { ((f.min(9) * 50 + y as u64 * 31) % 256) as u8 };
        settles(&mut m, 1000, |f, x, _| if x > 90 { (f * 40 % 256) as u8 } else { 9 });
        let t = settles(&mut m, 2500, page).unwrap();
        assert!((400..500).contains(&t), "{t} ms");
    }
}
