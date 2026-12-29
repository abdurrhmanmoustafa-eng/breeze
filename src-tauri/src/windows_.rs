//! Breeze's windows: the bar, one see-through overlay per monitor, and the
//! settings.

use std::sync::atomic::Ordering;
use std::time::Duration;

use breeze_core::config::{Dock, Ears};
use breeze_core::event::{Event, Phase};
use breeze_core::{eyes, opener};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmGetWindowAttribute, DwmSetWindowAttribute,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GW_HWNDPREV, GWL_EXSTYLE, GetCursorPos, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId,
    HWND_TOPMOST, IsWindowVisible, SW_HIDE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, SetWindowLongPtrW, SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TRANSPARENT,
};

use crate::App;

fn hwnd(w: &WebviewWindow) -> Option<HWND> {
    w.hwnd().ok().map(|h| HWND(h.0))
}

/// Switch a window's extra styles on or off, in place at once. The window
/// library's own calls for this (`set_focusable`, `set_ignore_cursor_events`)
/// write all styles anew from what it remembers. It doesn't know that
/// `show_quietly` showed the window, so they would hide it.
fn style(w: &WebviewWindow, bits: WINDOW_EX_STYLE, on: bool) {
    let Some(h) = hwnd(w) else { return };
    // SAFETY: our own window; plain style bits.
    unsafe {
        let old = GetWindowLongPtrW(h, GWL_EXSTYLE);
        let new = if on { old | bits.0 as isize } else { old & !(bits.0 as isize) };
        if new != old {
            SetWindowLongPtrW(h, GWL_EXSTYLE, new);
        }
    }
}

/// Let clicks through to what is below, or take them. Both styles go
/// together. Without the layered one, Windows does not pass clicks on to
/// another program. But a window that keeps it takes clicks only where it was
/// when it got the style: whatever it grows by later is dead.
pub fn click_through(w: &WebviewWindow, on: bool) {
    style(w, WS_EX_LAYERED | WS_EX_TRANSPARENT, on);
}

/// Show without taking the focus.
fn show_quietly(w: &WebviewWindow) {
    if let Some(h) = hwnd(w) {
        // SAFETY: our own window.
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        }
    }
}

fn hide(w: &WebviewWindow) {
    if let Some(h) = hwnd(w) {
        // SAFETY: our own window.
        unsafe {
            let _ = ShowWindow(h, SW_HIDE);
        }
    }
}

/// Keep Breeze out of the model's pictures and, unless the user wants it,
/// out of recordings.
pub fn set_capture(app: &AppHandle) {
    let visible = std::env::var_os("BREEZE_VISIBLE_TO_CAPTURE").is_some() || app.state::<App>().store.get().visible_in_capture;
    for (_, w) in app.webview_windows() {
        if let Some(h) = hwnd(&w) {
            let _ = eyes::hide_from_capture(h.0 as isize, !visible);
        }
    }
}

fn base(app: &AppHandle, label: &str) -> tauri::Result<WebviewWindow> {
    WebviewWindowBuilder::new(app, label, WebviewUrl::App("index.html".into()))
        .title("Breeze")
        .decorations(false)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .visible(false)
        .focused(false)
        .focusable(label == "bar")
        .build()
}

pub fn create(app: &tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let h = app.handle();
    fit_overlays(h);
    let bar = base(h, "bar")?;
    bar.set_size(PhysicalSize::new(640u32, 90u32))?;
    square(&bar);
    set_capture(h);
    follow_pointer(h.clone());
    Ok(())
}

/// One overlay per monitor, exactly over it. Run again now and then: a
/// monitor may be plugged in, or its resolution or scaling changed.
fn fit_overlays(app: &AppHandle) {
    let all = eyes::monitors();
    let mut changed = false;
    for (i, m) in all.iter().enumerate() {
        let [x, y, w, h] = m.region();
        let label = format!("overlay-{}", i + 1);
        let o = match app.get_webview_window(&label) {
            Some(o) => o,
            None => {
                let Ok(o) = base(app, &label) else { continue };
                click_through(&o, true);
                square(&o);
                set_capture(app);
                o
            }
        };
        // One pixel short: Windows treats an exact fit as a full-screen app
        // and holds back notifications.
        let (at, size) = (PhysicalPosition::new(x as i32, y as i32), PhysicalSize::new(w as u32, h as u32 - 1));
        if o.outer_position().ok() != Some(at) || o.outer_size().ok() != Some(size) {
            let _ = o.set_position(at);
            let _ = o.set_size(size);
            changed = true;
        }
    }
    for o in overlays(app) {
        let n: usize = o.label()["overlay-".len()..].parse().unwrap_or(0);
        if n > all.len() && !all.is_empty() && o.is_visible().unwrap_or(false) {
            hide(&o);
        }
    }
    if changed {
        let _ = app.emit("breeze", Event::Settings);
    }
}

/// The windows draw their own corners.
fn square(w: &WebviewWindow) {
    if let Some(h) = hwnd(w) {
        let v = DWMWCP_DONOTROUND;
        // SAFETY: a plain attribute of our own window.
        unsafe {
            let _ = DwmSetWindowAttribute(h, DWMWA_WINDOW_CORNER_PREFERENCE, &v as *const _ as *const _, size_of_val(&v) as u32);
        }
    }
}

fn overlays(app: &AppHandle) -> Vec<WebviewWindow> {
    app.webview_windows().into_iter().filter(|(l, _)| l.starts_with("overlay-")).map(|(_, w)| w).collect()
}

/// The bar sits over the user's apps. While Breeze itself clicks something
/// under it, the bar lets the click through.
fn let_through(app: &AppHandle, on: bool) {
    let Some(a) = app.try_state::<App>() else { return };
    if a.through.swap(on, Ordering::SeqCst) == on {
        return;
    }
    if let Some(bar) = app.get_webview_window("bar") {
        click_through(&bar, on);
    }
}

/// The face leaves the bar to travel with the cursor, and comes back. Tell
/// the overlays where its place is: `x` from the middle of the bar's window,
/// which stays put while the window changes its width, `y` from its top. Null
/// when the bar is closed.
pub fn face_at(app: &AppHandle, x: f64, y: f64) {
    let open = app.state::<App>().open.load(Ordering::SeqCst);
    let at = app.get_webview_window("bar").filter(|_| open).and_then(|bar| {
        let (p, size, s) = (bar.outer_position().ok()?, bar.outer_size().ok()?, bar.scale_factor().ok()?);
        Some([p.x as f64 + size.width as f64 / 2.0 + x * s, p.y as f64 + y * s])
    });
    let _ = app.emit("home", at);
}

fn under_bar(app: &AppHandle, x: f64, y: f64) -> bool {
    let Some(bar) = app.get_webview_window("bar") else { return false };
    let mut r = RECT::default();
    // SAFETY: a plain query of our own window.
    if hwnd(&bar).is_none_or(|h| unsafe { GetWindowRect(h, &mut r) }.is_err()) {
        return false;
    }
    x >= r.left as f64 && x < r.right as f64 && y >= r.top as f64 && y < r.bottom as f64
}

/// Called for every event before the windows get it.
pub fn before(app: &AppHandle, e: &Event) {
    match e {
        Event::Cursor { act: "look", .. } => {}
        Event::Cursor { x, y, .. } => let_through(app, under_bar(app, *x, *y)),
        Event::Activity { .. } => {
            let_through(app, false);
            // What was clicked may just have come forward.
            raise(app);
        }
        Event::Phase { phase, .. } => {
            if *phase != Phase::Working {
                let_through(app, false);
            }
            crate::tray::show(app, *phase);
        }
        _ => {}
    }
    match e {
        Event::Cursor { .. } | Event::Draw { .. } | Event::Say { .. } | Event::Tasks { .. } => raise(app),
        Event::Phase { phase: Phase::Confirming | Phase::Asking, .. } | Event::Error { .. } => show_bar(app),
        // Called by its name, or with a task: it comes out.
        Event::Heard { whose: "mine" | "name", .. } => show_bar(app),
        _ => {}
    }
}

/// Bring the cursor's layer back above everything, and show it.
fn raise(app: &AppHandle) {
    let n = eyes::monitors().len();
    for o in overlays(app).into_iter().filter(|o| o.label()["overlay-".len()..].parse::<usize>().is_ok_and(|i| i <= n)) {
        show_quietly(&o);
    }
}

/// A visible window of another program that lies above this one and over part
/// of it.
fn covering(w: &WebviewWindow) -> Option<isize> {
    let mut at = hwnd(w)?;
    let (mut own, mut r) = (RECT::default(), RECT::default());
    // SAFETY: plain queries. A window that goes away on the way ends the walk.
    unsafe {
        GetWindowRect(at, &mut own).ok()?;
        for _ in 0..200 {
            at = GetWindow(at, GW_HWNDPREV).ok().filter(|h| !h.is_invalid())?;
            let mut pid = 0;
            GetWindowThreadProcessId(at, Some(&mut pid));
            let mut cloaked = 0u32;
            let _ = DwmGetWindowAttribute(at, DWMWA_CLOAKED, &mut cloaked as *mut _ as *mut _, 4);
            if pid != std::process::id()
                && cloaked == 0
                && IsWindowVisible(at).as_bool()
                && GetWindowRect(at, &mut r).is_ok()
                && r.left.max(own.left) < r.right.min(own.right)
                && r.top.max(own.top) < r.bottom.min(own.bottom)
            {
                return Some(at.0 as isize);
            }
        }
    }
    None
}

/// While drawings are up the overlay hears where the pointer is, so it can
/// show a close button on the one under it. The overlay itself is
/// click-through and gets no mouse events.
fn follow_pointer(app: AppHandle) {
    std::thread::spawn(move || {
        let mut last = (i32::MIN, i32::MIN);
        let mut fitted = std::time::Instant::now();
        let (mut worked, mut raised, mut stays) = (None, std::time::Instant::now(), None);
        loop {
            // Other programs have windows that stay on top too, and those come
            // forward when they are clicked. During a task, and until its
            // cursor is back home, Breeze stays above them.
            if let Some(a) = app.try_state::<App>() {
                if a.session.busy().load(Ordering::SeqCst) {
                    worked = Some(std::time::Instant::now());
                }
                if worked.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
                    let bar = app.get_webview_window("bar").filter(|_| a.open.load(Ordering::SeqCst));
                    let above = || bar.as_ref().and_then(covering).or_else(|| overlays(&app).iter().find_map(covering));
                    let over = above();
                    // Some of Windows' own windows can't be passed; no use in
                    // trying all the time.
                    if over.is_some() && (over != stays || raised.elapsed() > Duration::from_millis(500)) {
                        raise(&app);
                        if let Some(bar) = &bar {
                            show_quietly(bar);
                            raise(&app);
                        }
                        raised = std::time::Instant::now();
                        stays = above();
                    }
                }
            }
            if fitted.elapsed() > Duration::from_secs(2) {
                fit_overlays(&app);
                fitted = std::time::Instant::now();
            }
            let on = app.try_state::<App>().is_some_and(|a| a.drawings.load(Ordering::SeqCst));
            let soon = on || worked.is_some_and(|t| t.elapsed() < Duration::from_secs(3));
            std::thread::sleep(Duration::from_millis(if soon { 33 } else { 150 }));
            if !on {
                continue;
            }
            let mut p = POINT::default();
            // SAFETY: a plain query.
            if unsafe { GetCursorPos(&mut p) }.is_ok() && (p.x, p.y) != last {
                last = (p.x, p.y);
                let _ = app.emit("pointer", last);
            }
        }
    });
}

/// Where the bar goes: the top of the monitor the user is on.
fn place(app: &AppHandle, bar: &WebviewWindow, w: u32, h: u32) {
    let all = eyes::monitors();
    let dock = app.state::<App>().store.get().dock;
    let from = app.state::<App>().came_from.load(Ordering::SeqCst);
    let n = eyes::monitor_of_window(from, &all).unwrap_or(1) as usize;
    let Some(m) = all.get(n - 1).or(all.first()) else { return };
    let [mx, my, mw, _] = m.region();
    let gap = 14.0 * bar.scale_factor().unwrap_or(1.0);
    let x = match dock {
        Dock::Left => mx + gap,
        Dock::Center => mx + (mw - w as f64) / 2.0,
        Dock::Right => mx + mw - w as f64 - gap,
    };
    if let Some(hw) = hwnd(bar) {
        // SAFETY: our own window; moved and sized in one step.
        unsafe {
            let _ = SetWindowPos(hw, Some(HWND_TOPMOST), x as i32, my as i32, w as i32, h as i32, SWP_NOACTIVATE);
        }
    }
}

pub fn size_bar(app: &AppHandle, w: f64, h: f64) {
    let Some(bar) = app.get_webview_window("bar") else { return };
    let s = bar.scale_factor().unwrap_or(1.0);
    place(app, &bar, (w * s).ceil().clamp(40.0, 1400.0) as u32, (h * s).ceil().clamp(20.0, 1400.0) as u32);
}

fn remember_window(app: &AppHandle) {
    let f = breeze_core::body::front(std::process::id());
    if f.hwnd != 0 {
        app.state::<App>().came_from.store(f.hwnd, Ordering::SeqCst);
    }
}

/// Show the bar without the keyboard. If it was away, it only visits: it
/// leaves by itself when all is done.
fn show_bar(app: &AppHandle) {
    let Some(bar) = app.get_webview_window("bar") else { return };
    if !app.state::<App>().open.swap(true, Ordering::SeqCst) {
        remember_window(app);
        if let Ok(size) = bar.outer_size() {
            place(app, &bar, size.width, size.height);
        }
        let _ = app.emit("bar-visit", ());
        hear(app);
    }
    let _ = app.emit("bar-shown", true);
    show_quietly(&bar);
}

/// Listen or don't, as things are now. On this PC the ears are always open:
/// what they hear stays here. The other ways send sound away or cost money,
/// so they listen while the bar is open.
pub fn hear(app: &AppHandle) {
    let a = app.state::<App>();
    let v = a.store.get().voice;
    a.voice.set(v.listen && (v.ears == Ears::Local || a.open.load(Ordering::SeqCst)));
}

pub fn settings_open(app: &AppHandle) -> bool {
    app.get_webview_window("settings").is_some_and(|w| w.is_visible().unwrap_or(true))
}

/// Show the bar with the cursor in its text field.
pub fn open_bar(app: &AppHandle) {
    let Some(bar) = app.get_webview_window("bar") else { return };
    remember_window(app);
    app.state::<App>().open.store(true, Ordering::SeqCst);
    let Ok(size) = bar.outer_size() else { return };
    place(app, &bar, size.width, size.height);
    let _ = app.emit("bar-shown", true);
    show_quietly(&bar);
    style(&bar, WS_EX_NOACTIVATE, false);
    let _ = bar.set_focus();
    if let Some(w) = hwnd(&bar) {
        opener::focus(w.0 as isize);
    }
    let _ = app.emit("bar-open", ());
    let session = app.state::<App>().session.clone();
    tauri::async_runtime::spawn(async move { session.get_ready() });
    hear(app);
}

/// The bar has a small job to do without the keyboard: give the user's app
/// its focus back.
pub fn give_focus_back(app: &AppHandle) {
    let Some(bar) = app.get_webview_window("bar") else { return };
    // SAFETY: a plain query.
    let front = unsafe { GetForegroundWindow() };
    let mine = hwnd(&bar) == Some(front);
    style(&bar, WS_EX_NOACTIVATE, true);
    if mine {
        let from = app.state::<App>().came_from.load(Ordering::SeqCst);
        if from != 0 {
            opener::focus(from);
        }
    }
}

pub fn close_bar(app: &AppHandle) {
    let a = app.state::<App>();
    a.open.store(false, Ordering::SeqCst);
    hear(app);
    give_focus_back(app);
    if let Some(bar) = app.get_webview_window("bar") {
        hide(&bar);
        let _ = app.emit("bar-shown", false);
    }
}

/// The shortcut: open; when open with the keyboard in it, close; otherwise
/// (Breeze is at work) come back to the text field.
pub fn toggle(app: &AppHandle) {
    let a = app.state::<App>();
    let open = a.open.load(Ordering::SeqCst);
    let busy = a.session.busy().load(Ordering::SeqCst);
    let focused = app.get_webview_window("bar").and_then(|b| hwnd(&b)).is_some_and(|h| {
        // SAFETY: a plain query.
        h == unsafe { GetForegroundWindow() }
    });
    if open && focused && !busy {
        close_bar(app);
    } else {
        open_bar(app);
    }
}

pub fn settings(app: &AppHandle, tab: &str) {
    if let Some(w) = app.get_webview_window("settings") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        let _ = app.emit("tab", tab);
        return;
    }
    // On its own thread: building a window inside a command or a menu event
    // would wait for the very loop it blocks.
    let (app, page) = (app.clone(), format!("index.html#{tab}"));
    std::thread::spawn(move || {
        let built = WebviewWindowBuilder::new(&app, "settings", WebviewUrl::App(page.into()))
            .title("Breeze settings")
            .inner_size(860.0, 620.0)
            .min_inner_size(700.0, 480.0)
            .center()
            .build();
        if let Ok(w) = built {
            set_capture(&app);
            crate::icon::dress(&w, app.state::<App>().store.get().hue());
            let _ = w.set_focus();
        }
    });
}
