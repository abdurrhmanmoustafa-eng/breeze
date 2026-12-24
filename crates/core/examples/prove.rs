//! Checks the parts of Windows that Breeze depends on, on the real desktop.
//! Uses only a small window of its own; it never clicks anywhere else.
use std::time::{Duration, Instant};

use breeze_core::eyes::{Eyes, hide_from_capture, monitors};
use freefall_client_core::backend::Input;
use freefall_client_core::plan::PlannedEvent as E;
use freefall_client_core::protocol::Mode;
use freefall_client_core::safety::EVENT_TAG;
use freefall_windows::win;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

const MAGENTA: u32 = 0x00FF00FF;
const X: i32 = 300;
const Y: i32 = 300;
const W: i32 = 220;
const H: i32 = 160;
static CLICKS: std::sync::Mutex<Vec<(i32, i32)>> = std::sync::Mutex::new(Vec::new());

extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_LBUTTONDOWN {
        CLICKS.lock().unwrap().push(((l.0 & 0xFFFF) as i16 as i32, ((l.0 >> 16) & 0xFFFF) as i16 as i32));
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(h, m, w, l) }
}

fn pump(ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        let mut msg = MSG::default();
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
            unsafe { DispatchMessageW(&msg) };
        }
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn magenta(eyes: &mut Eyes) -> usize {
    let img = eyes.pixels(monitors()[0]).unwrap();
    img.data.chunks_exact(4).filter(|p| p[0] > 240 && p[1] < 15 && p[2] > 240).count()
}

fn main() {
    win::init().unwrap();
    let all = monitors();
    println!("monitors: {all:?}");
    let hwnd = unsafe {
        let class = w!("BreezeProof");
        RegisterClassW(&WNDCLASSW {
            lpfnWndProc: Some(proc),
            lpszClassName: class,
            hbrBackground: CreateSolidBrush(COLORREF(MAGENTA)),
            ..Default::default()
        });
        CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, class, w!("Breeze proof"),
            WS_POPUP | WS_VISIBLE, X, Y, W, H, None, None, None, None).unwrap()
    };
    pump(150);
    let t = Instant::now();
    let mut eyes = Eyes::new().unwrap();
    let seen = magenta(&mut eyes);
    println!("first frame {:?}; window visible to capture: {seen} px (expected {})", t.elapsed(), W * H);
    hide_from_capture(hwnd.0 as isize, true).unwrap();
    pump(250);
    let hidden = magenta(&mut eyes);
    println!("after hiding: {hidden} px; still on screen: {}", unsafe { IsWindowVisible(hwnd) }.as_bool());
    let t = Instant::now();
    let shot = eyes.shoot(all[0], None, 1920).unwrap();
    println!("shot {}x{} {} KB in {:?}", shot.width, shot.height, shot.jpeg.len() / 1024, t.elapsed());

    // Clicks land on the asked pixel, and the monitor can tell ours from the user's.
    let monitor = win::monitor::Monitor::start().unwrap();
    let mut before = POINT::default();
    unsafe { GetCursorPos(&mut before).unwrap() };
    let mut input = win::input::WinInput::default();
    let targets = [(3, 5), (110, 80), (216, 155)];
    for (dx, dy) in targets {
        let (x, y) = ((X + dx) as f64, (Y + dy) as f64);
        if unsafe { WindowFromPoint(POINT { x: X + dx, y: Y + dy }) } != hwnd {
            println!("skipped a click: another window covers the test window");
            continue;
        }
        input.post(&[E::MouseMove { x, y }, E::Sleep { ms: 10 },
            E::MouseDown { button: freefall_client_core::lines::Button::Left },
            E::MouseUp { button: freefall_client_core::lines::Button::Left }], Mode::Drive, None).unwrap();
        pump(60);
    }
    let _ = input.post(&[E::MouseMove { x: before.x as f64, y: before.y as f64 }], Mode::Drive, None);
    pump(60);
    let clicks = CLICKS.lock().unwrap().clone();
    println!("clicks landed at {clicks:?}, asked for {targets:?}");
    let events = monitor.drain();
    let ours = events.iter().filter(|e| e.tag == EVENT_TAG).count();
    println!("input seen by the monitor: {} events, {ours} tagged as Breeze's own", events.len());
    unsafe { let _ = DestroyWindow(hwnd); }
    let ok = seen as i32 == W * H && hidden == 0 && clicks == targets && ours >= 9;
    println!("{}", if ok { "PROVED" } else { "FAILED" });
}
