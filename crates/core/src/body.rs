//! Eyes and hands: one thread that captures the screen and sends input, and
//! a second one for UI Automation, which can be slow in some apps.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use freefall_client_core::backend::{Accessibility, AxAction, Input};
use freefall_client_core::lines::Button;
use freefall_client_core::plan::{PlannedEvent as E, scroll_lines};
use freefall_client_core::privacy::{TargetBinding, element_table, types_into_secure};
use freefall_client_core::protocol::{AxElement, Mode};
use freefall_lines::commands::Elements;
use freefall_windows::win::{self, ax::WinAx, input::WinInput, probe};
use freefall_windows::winlist;
use serde_json::{Value, json};
use tokio::sync::oneshot;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumChildWindows, GW_OWNER, GWL_EXSTYLE, GetCursorPos, GetForegroundWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, IsWindowVisible,
    WINDOW_EX_STYLE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
};
use windows::core::BOOL;

use crate::event::{Emit, Event};
use crate::config::Pace;
use crate::eyes::{self, Eyes, Shot, monitor_of_point, monitor_of_window, monitors};
use crate::opener;

/// The longest side of the picture sent to a model.
pub const MAX_EDGE: u32 = 1920;
/// How long a turn waits for the control list before going on without it.
const AX_WAIT: Duration = Duration::from_millis(650);
/// The longest wait for a browser that has not listed its page yet.
const PAGE_WAIT: Duration = Duration::from_millis(500);

#[derive(Clone, Debug, Default)]
pub struct Front {
    pub hwnd: isize,
    /// Program name without `.exe`, lower case.
    pub app: String,
    pub title: String,
    pub target: Option<TargetBinding>,
    /// On the user's list of apps to keep out of.
    pub private: bool,
}

/// The controls of the front app, numbered.
#[derive(Clone, Debug, Default)]
pub struct Controls {
    pub items: Vec<AxElement>,
    pub password_focused: bool,
}

impl Controls {
    pub fn get(&self, n: i64) -> Option<&AxElement> {
        self.items.get(usize::try_from(n).ok()?.checked_sub(1)?)
    }

    /// The smallest control under a point of the picture.
    pub fn at(&self, x: i64, y: i64) -> Option<&AxElement> {
        self.items
            .iter()
            .filter(|e| x >= e.x && y >= e.y && x < e.x + e.w && y < e.y + e.h)
            .min_by_key(|e| e.w * e.h)
    }

    pub fn table(&self) -> Elements {
        Elements {
            table: json!("t"),
            items: self
                .items
                .iter()
                .enumerate()
                .map(|(i, e)| (i as i64 + 1, serde_json::to_value(e).unwrap_or(Value::Null)))
                .collect::<BTreeMap<_, _>>(),
        }
    }
}

pub fn name_of(e: &AxElement) -> String {
    [&e.title, &e.label, &e.placeholder]
        .into_iter()
        .flatten()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .unwrap_or("")
        .to_string()
}

/// One look at the screen.
#[derive(Clone, Debug)]
pub struct Look {
    pub shot: Shot,
    pub display: u32,
    pub displays: u32,
    pub front: Front,
    /// The user's pointer, in pixels of the picture.
    pub pointer: Option<(i64, i64)>,
    pub controls: Option<Controls>,
}

impl Look {
    /// A point of the picture in desktop pixels.
    pub fn to_desktop(&self, x: i64, y: i64) -> (f64, f64) {
        let [rx, ry, rw, rh] = self.shot.region;
        (
            rx + (x as f64 + 0.5) * rw / self.shot.width as f64,
            ry + (y as f64 + 0.5) * rh / self.shot.height as f64,
        )
    }
    pub fn scale(&self) -> f64 {
        self.shot.region[2] / self.shot.width as f64
    }
}

/// Points are desktop pixels.
#[derive(Clone, Debug)]
pub enum Act {
    Move { x: f64, y: f64 },
    Click { x: f64, y: f64, button: Button, count: u32 },
    Drag { x1: f64, y1: f64, x2: f64, y2: f64 },
    Scroll { x: f64, y: f64, dx: i64, dy: i64 },
    Type { text: String },
    Press { keys: Vec<String> },
    Hold { key: String },
    Release { key: String },
    /// Press or focus a control through UI Automation; the point is the
    /// fallback, and where Breeze's cursor goes.
    Control { el: AxElement, focus: bool, x: f64, y: f64 },
    Open { name: String },
}

#[derive(Clone, Copy, Debug)]
pub struct Manner {
    pub pace: Pace,
    pub keep_pointer: bool,
    /// A mouse button is held: moves are parts of one line.
    pub held: bool,
}

pub enum Job {
    /// `glance`: only where things are, without a picture or controls.
    Look { display: Option<u32>, settle: bool, glance: bool, reply: oneshot::Sender<Result<Look, String>> },
    Zoom { area: [f64; 4], display: u32, reply: oneshot::Sender<Result<Shot, String>> },
    Act { act: Act, manner: Manner, reply: oneshot::Sender<Result<String, String>> },
    /// Role and name of the control at a desktop point, or of the one with
    /// the keyboard focus.
    NameAt { at: Option<(f64, f64)>, reply: oneshot::Sender<Option<(String, String)>> },
    /// Let go of everything and stop looking.
    Rest,
}

/// Handle to the body thread. Cheap to clone.
#[derive(Clone)]
pub struct Body {
    tx: Sender<Job>,
    /// Set to cut the current action short; cleared when the next turn starts.
    pub halt: Arc<AtomicBool>,
}

const GONE: &str = "the part of Breeze that uses the screen stopped; restart Breeze";

impl Body {
    pub fn start(emit: Emit) -> Result<Body, String> {
        let halt = Arc::new(AtomicBool::new(false));
        let stop = halt.clone();
        let (tx, rx) = channel();
        std::thread::Builder::new()
            .name("breeze-body".into())
            .spawn(move || {
                let ready = win::init();
                Worker::new(emit, stop, ready.err()).run(rx);
            })
            .map_err(|e| e.to_string())?;
        Ok(Body { tx, halt })
    }

    /// A body whose jobs go to `f` instead of the real screen (tests).
    pub fn fake(mut f: impl FnMut(Job) + Send + 'static) -> Body {
        let (tx, rx) = channel();
        std::thread::spawn(move || rx.into_iter().for_each(&mut f));
        Body { tx, halt: Arc::new(AtomicBool::new(false)) }
    }

    async fn ask<T>(&self, make: impl FnOnce(oneshot::Sender<T>) -> Job) -> Option<T> {
        let (tx, rx) = oneshot::channel();
        self.tx.send(make(tx)).ok()?;
        rx.await.ok()
    }

    pub async fn look(&self, display: Option<u32>, settle: bool) -> Result<Look, String> {
        self.ask(|reply| Job::Look { display, settle, glance: false, reply }).await.unwrap_or(Err(GONE.into()))
    }
    /// Enough for a key press or for opening an app, and much quicker.
    pub async fn glance(&self) -> Result<Look, String> {
        self.ask(|reply| Job::Look { display: None, settle: false, glance: true, reply }).await.unwrap_or(Err(GONE.into()))
    }
    pub async fn zoom(&self, area: [f64; 4], display: u32) -> Result<Shot, String> {
        self.ask(|reply| Job::Zoom { area, display, reply }).await.unwrap_or(Err(GONE.into()))
    }
    pub async fn act(&self, act: Act, manner: Manner) -> Result<String, String> {
        self.ask(|reply| Job::Act { act, manner, reply }).await.unwrap_or(Err(GONE.into()))
    }
    pub async fn name_at(&self, at: Option<(f64, f64)>) -> Option<(String, String)> {
        self.ask(|reply| Job::NameAt { at, reply }).await.flatten()
    }
    pub fn rest(&self) {
        let _ = self.tx.send(Job::Rest);
    }
}

/// The app the user is in: the front window, or the topmost one that is
/// neither Breeze's nor the shell's when Breeze's bar has the focus.
pub fn front(own_pid: u32) -> Front {
    // SAFETY: a plain query.
    let fg = unsafe { GetForegroundWindow() }.0 as isize;
    let all = probe::windows();
    let usable = |h: isize, pid: u32| pid != own_pid && !winlist::is_shell_window(&probe::class_name(probe::hwnd(h)));
    let found = all
        .iter()
        .find(|(h, w)| *h == fg && w.owner.pid != own_pid)
        .or_else(|| all.iter().find(|(h, w)| usable(*h, w.owner.pid) && !probe::title(*h).is_empty()));
    let Some((h, w)) = found else { return Front::default() };
    let app = probe::image_path(w.owner.pid)
        .and_then(|p| p.rsplit('\\').next().map(|f| f.to_ascii_lowercase().trim_end_matches(".exe").to_string()))
        .unwrap_or_default();
    let private = eyes::is_private(&app);
    // Even its title may say too much.
    // A bubble has no title of its own: use the one of its app's window.
    let title = || {
        let own = probe::title(*h);
        if own.is_empty() { all.iter().filter(|(_, o)| o.owner == w.owner).map(|(h, _)| probe::title(*h)).find(|t| !t.is_empty()).unwrap_or_default() } else { own }
    };
    let (title, target) = if private { (String::new(), None) } else { (title(), Some(w.owner)) };
    Front { hwnd: *h, app, title, target, private }
}

/// The window shows a web page: a browser, or an app built like one.
fn shows_page(hwnd: isize) -> bool {
    unsafe extern "system" fn each(h: HWND, found: LPARAM) -> BOOL {
        let page = probe::class_name(h) == "Chrome_RenderWidgetHostHWND";
        if page {
            // SAFETY: `found` points at the bool below, which outlives the call.
            unsafe { *(found.0 as *mut bool) = true };
        }
        BOOL::from(!page)
    }
    let mut found = false;
    // SAFETY: a query; the callback only writes to `found`.
    let _ = unsafe { EnumChildWindows(Some(probe::hwnd(hwnd)), Some(each), LPARAM(&raw mut found as isize)) };
    found
}

/// A window the user knows about: Windows shows it in the taskbar.
fn in_taskbar(h: HWND) -> bool {
    let mut cloaked = 0u32;
    // SAFETY: plain queries; the out value and its size belong together.
    unsafe {
        let _ = DwmGetWindowAttribute(h, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32);
        let style = WINDOW_EX_STYLE(GetWindowLongPtrW(h, GWL_EXSTYLE) as u32);
        let owned = GetWindow(h, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        IsWindowVisible(h).as_bool()
            && cloaked == 0
            && (style.contains(WS_EX_APPWINDOW) || !owned && !style.contains(WS_EX_TOOLWINDOW) && !style.contains(WS_EX_NOACTIVATE))
    }
}

/// A program that has a window open: for the list of private apps.
pub fn open_apps(own_pid: u32) -> Vec<String> {
    let mut out: Vec<String> = probe::windows()
        .iter()
        .filter(|(h, w)| w.owner.pid != own_pid && in_taskbar(probe::hwnd(*h)) && !winlist::is_shell_window(&probe::class_name(probe::hwnd(*h))) && !probe::title(*h).is_empty())
        .filter_map(|(_, w)| probe::image_path(w.owner.pid))
        .map(|p| eyes::app_name(&p))
        .filter(|a| !a.is_empty() && a != "breeze" && a != "applicationframehost")
        .collect();
    out.sort();
    out.dedup();
    out
}

/// A window of process `pid` whose title starts with `title`.
pub fn window_of(pid: u32, title: &str) -> Option<isize> {
    probe::windows().iter().find(|(h, w)| w.owner.pid == pid && probe::title(*h).starts_with(title)).map(|(h, _)| *h)
}

pub fn window_title(pid: u32, title: &str) -> Option<String> {
    window_of(pid, title).map(probe::title)
}

// ---------------------------------------------------------------- UI Automation

enum AxJob {
    Read { target: TargetBinding, region: [f64; 4], frame: [u32; 2], reply: Sender<Result<Controls, String>> },
    Act { target: TargetBinding, el: AxElement, focus: bool, reply: Sender<Result<(), String>> },
    Name { at: Option<(f64, f64)>, reply: Sender<Named> },
}

/// Role and name of a control, and its place on the desktop: x, y, w, h.
type Named = (Option<(String, String)>, Option<[f64; 4]>);

/// An app that does not answer blocks its UI Automation calls. The thread is
/// then left behind and a new one takes over.
struct Ax {
    tx: Sender<AxJob>,
}

impl Ax {
    fn start() -> Ax {
        let (tx, rx) = channel();
        let _ = std::thread::Builder::new().name("breeze-controls".into()).spawn(move || ax_thread(rx));
        Ax { tx }
    }

    fn call<T>(&mut self, wait: Duration, make: impl FnOnce(Sender<T>) -> AxJob) -> Option<T> {
        let (tx, rx) = channel();
        if self.tx.send(make(tx)).is_err() {
            *self = Ax::start();
            return None;
        }
        match rx.recv_timeout(wait) {
            Ok(v) => Some(v),
            Err(RecvTimeoutError::Timeout) => {
                *self = Ax::start();
                None
            }
            Err(_) => None,
        }
    }
}

fn ax_thread(rx: Receiver<AxJob>) {
    if win::init().is_err() {
        return;
    }
    let Ok(mut ax) = WinAx::new(false).map(WinAx::with_helpers) else { return };
    // SAFETY: COM is initialized on this thread.
    let uia: Option<IUIAutomation> = unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER) }.ok();
    for job in rx {
        match job {
            AxJob::Read { target, region, frame, reply } => {
                let _ = reply.send(ax.tree(target, region, frame).map(|roots| {
                    let (items, _) = element_table(&roots, target, frame);
                    Controls { items, password_focused: types_into_secure(&roots, target, None) }
                }));
            }
            AxJob::Act { target, el, focus, reply } => {
                let action = if focus { AxAction::Focus } else { AxAction::Press };
                let _ = reply.send(ax.act(target, &el, &action).map(|_| ()));
            }
            AxJob::Name { at, reply } => {
                let hidden = at.is_some_and(|(x, y)| eyes::private_at(x, y).is_some());
                let _ = reply.send(uia.as_ref().filter(|_| !hidden).map(|u| name_at(u, at)).unwrap_or_default());
            }
        }
    }
}

/// The control at a point; a nameless part (an icon in a button) answers
/// with the first named control around it.
fn name_at(uia: &IUIAutomation, at: Option<(f64, f64)>) -> Named {
    // SAFETY: plain UI Automation reads on this thread.
    unsafe {
        let found = match at {
            Some((x, y)) => uia.ElementFromPoint(POINT { x: x as i32, y: y as i32 }),
            None => uia.GetFocusedElement(),
        };
        let Ok(mut e) = found else { return (None, None) };
        let place = e
            .CurrentBoundingRectangle()
            .ok()
            .map(|r| [r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64])
            .filter(|r| r[2] >= 4.0 && r[3] >= 4.0);
        let Ok(walker) = uia.ControlViewWalker() else { return (None, place) };
        for _ in 0..4 {
            let role = freefall_windows::uia::role(e.CurrentControlType().map(|c| c.0).unwrap_or(0));
            if e.CurrentIsPassword().is_ok_and(|b| b.as_bool()) {
                return (Some(("password".into(), String::new())), place);
            }
            let name = e.CurrentName().map(|s| s.to_string()).unwrap_or_default();
            if !name.trim().is_empty() && role != "group" {
                return (Some((role.to_string(), name)), place);
            }
            let Ok(up) = walker.GetParentElement(&e) else { break };
            e = up;
        }
        (None, place)
    }
}

/// A shortcut the way it is printed on the keys: `Ctrl + Shift + T`.
fn caps(keys: &[String]) -> String {
    let cap = |k: &String| -> String {
        let low = k.to_ascii_lowercase().replace(['_', ' '], "");
        match low.as_str() {
            "ctrl" | "control" => "Ctrl",
            "win" | "cmd" | "command" | "super" | "meta" => "Win",
            "enter" | "return" => "Enter",
            "esc" | "escape" => "Esc",
            "del" | "delete" => "Delete",
            "pageup" | "pgup" => "Page Up",
            "pagedown" | "pgdn" => "Page Down",
            "up" | "arrowup" => "↑",
            "down" | "arrowdown" => "↓",
            "left" | "arrowleft" => "←",
            "right" | "arrowright" => "→",
            _ => {
                let mut c = k.chars();
                return c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
            }
        }
        .into()
    };
    keys.iter().map(cap).collect::<Vec<_>>().join(" + ")
}

/// Where its cursor goes in the field it types into: near the start of a
/// line, in the upper part of a page.
fn typing_spot([x, y, w, h]: [f64; 4]) -> (f64, f64) {
    if h <= 110.0 { (x + (w * 0.5).min(200.0), y + h * 0.62) } else { (x + w * 0.5, y + h * 0.36) }
}

// ---------------------------------------------------------------- the body thread

struct Worker {
    emit: Emit,
    halt: Arc<AtomicBool>,
    broken: Option<String>,
    eyes: Option<Eyes>,
    input: WinInput,
    ax: Ax,
    apps: Vec<opener::App>,
    /// Where Breeze's own cursor is.
    ghost: Option<(f64, f64)>,
    /// The control with the keyboard focus, when it was last asked about.
    field: Option<[f64; 4]>,
    /// The app being worked in, to give it back the focus.
    front: Front,
    own_pid: u32,
    /// Browser windows that were asked for their controls before.
    asked: HashSet<isize>,
}

fn pointer() -> Option<(f64, f64)> {
    let mut p = POINT::default();
    // SAFETY: a plain query.
    unsafe { GetCursorPos(&mut p) }.ok()?;
    Some((p.x as f64, p.y as f64))
}

impl Worker {
    fn new(emit: Emit, halt: Arc<AtomicBool>, broken: Option<String>) -> Worker {
        Worker {
            emit,
            halt,
            broken,
            eyes: None,
            input: WinInput::default(),
            ax: Ax::start(),
            apps: vec![],
            ghost: None,
            field: None,
            front: Front::default(),
            own_pid: std::process::id(),
            asked: HashSet::new(),
        }
    }

    fn run(&mut self, rx: Receiver<Job>) {
        for job in rx {
            match job {
                Job::Look { display, settle, glance, reply } => {
                    let _ = reply.send(self.look(display, settle, glance));
                }
                Job::Zoom { area, display, reply } => {
                    let _ = reply.send(self.zoom(area, display));
                }
                Job::Act { act, manner, reply } => {
                    let r = self.act(act, manner);
                    if r.is_err() {
                        let _ = self.input.let_go();
                    }
                    let _ = reply.send(r);
                }
                Job::NameAt { at, reply } => {
                    let (name, place) = self.ax.call(Duration::from_millis(350), |r| AxJob::Name { at, reply: r }).unwrap_or_default();
                    if at.is_none() {
                        self.field = place;
                    }
                    let _ = reply.send(name);
                }
                Job::Rest => {
                    let _ = self.input.let_go();
                    if let Some(e) = &mut self.eyes {
                        e.close();
                    }
                    (self.ghost, self.field) = (None, None);
                    (self.emit)(Event::CursorHide);
                }
            }
        }
    }

    fn eyes(&mut self) -> Result<&mut Eyes, String> {
        if let Some(b) = &self.broken {
            return Err(b.clone());
        }
        if self.eyes.is_none() {
            self.eyes = Some(Eyes::new()?);
        }
        Ok(self.eyes.as_mut().unwrap())
    }

    fn look(&mut self, display: Option<u32>, settle: bool, glance: bool) -> Result<Look, String> {
        let all = monitors();
        self.front = front(self.own_pid);
        let front = self.front.clone();
        let display = display
            .filter(|d| (1..=all.len() as u32).contains(d))
            .or_else(|| (front.hwnd != 0).then(|| monitor_of_window(front.hwnd, &all)).flatten())
            .or_else(|| pointer().and_then(|(x, y)| monitor_of_point(x as i32, y as i32, &all)))
            .unwrap_or(1);
        let monitor = *all.get(display as usize - 1).ok_or("no display is connected")?;
        let shot = if glance {
            let region = monitor.region();
            let scale = (MAX_EDGE as f64 / region[2].max(region[3])).min(1.0);
            Shot { jpeg: vec![], width: (region[2] * scale).round() as u32, height: (region[3] * scale).round() as u32, region }
        } else {
            let halt = self.halt.clone();
            let eyes = self.eyes()?;
            if settle {
                let stop = || halt.load(Ordering::SeqCst);
                eyes.settle(monitor, Duration::from_millis(140), Duration::from_millis(1100), &stop);
            }
            eyes.shoot(monitor, None, MAX_EDGE)?
        };
        // The front app may have changed while the screen settled.
        self.front = self::front(self.own_pid);
        let front = self.front.clone();
        if self.ghost.is_none() && !glance {
            // A task began: its cursor comes out and waits where the work is.
            let at = self.stage();
            self.show(at, "look", 620, String::new());
        }
        let (region, frame) = (shot.region, [shot.width, shot.height]);
        let controls = front.target.filter(|_| !glance).and_then(|target| {
            let mut read = || self.ax.call(AX_WAIT, |reply| AxJob::Read { target, region, frame, reply }).and_then(Result::ok);
            let mut found = read()?;
            // A browser lists the controls of its page only from the moment
            // somebody asks: give it a little time, once per window.
            if shows_page(front.hwnd) && self.asked.insert(front.hwnd) {
                let end = Instant::now() + PAGE_WAIT;
                while !found.items.iter().any(|e| e.role == "document") && Instant::now() < end && !self.halt.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(60));
                    found = read()?;
                }
            }
            Some(found)
        });
        let pointer = pointer().and_then(|(x, y)| {
            let (px, py) = ((x - region[0]) * frame[0] as f64 / region[2], (y - region[1]) * frame[1] as f64 / region[3]);
            let inside = px >= 0.0 && py >= 0.0 && px < frame[0] as f64 && py < frame[1] as f64;
            inside.then_some((px as i64, py as i64))
        });
        Ok(Look { shot, display, displays: all.len() as u32, front, pointer, controls })
    }

    fn zoom(&mut self, area: [f64; 4], display: u32) -> Result<Shot, String> {
        let all = monitors();
        let monitor = *all.get(display as usize - 1).ok_or("that display is gone")?;
        let [mx, my, mw, mh] = monitor.region();
        let x = area[0].clamp(mx, mx + mw - 8.0).floor();
        let y = area[1].clamp(my, my + mh - 8.0).floor();
        let w = area[2].min(mx + mw - x).max(8.0).floor();
        let h = area[3].min(my + mh - y).max(8.0).floor();
        self.eyes()?.shoot(monitor, Some([x, y, w, h]), MAX_EDGE)
    }

    fn halted(&self) -> bool {
        self.halt.load(Ordering::SeqCst)
    }

    /// Sleep in small steps so Stop lands at once.
    fn nap(&self, ms: u64) -> Result<(), String> {
        let end = Instant::now() + Duration::from_millis(ms);
        loop {
            if self.halted() {
                return Err("interrupted".into());
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(());
            }
            std::thread::sleep(left.min(Duration::from_millis(10)));
        }
    }

    /// Breeze's cursor goes to a point and does `act` there. Nobody waits.
    fn show(&mut self, (x, y): (f64, f64), act: &'static str, ms: u64, label: String) {
        self.ghost = Some((x, y));
        (self.emit)(Event::Cursor { x, y, act, ms, label });
    }

    /// Where its cursor is, or where it waits until there is something to
    /// point at: the middle of the window being worked in.
    fn stage(&self) -> (f64, f64) {
        if let Some(g) = self.ghost {
            return g;
        }
        let all = monitors();
        let n = (self.front.hwnd != 0).then(|| monitor_of_window(self.front.hwnd, &all)).flatten().unwrap_or(1);
        let Some([mx, my, mw, mh]) = all.get(n as usize - 1).map(|m| m.region()) else { return (400.0, 300.0) };
        let mut r = RECT::default();
        // SAFETY: a plain query; a stale handle only fails.
        let known = self.front.hwnd != 0 && unsafe { GetWindowRect(probe::hwnd(self.front.hwnd), &mut r) }.is_ok();
        let (l, t, right, b) = if known {
            ((r.left as f64).max(mx), (r.top as f64).max(my), (r.right as f64).min(mx + mw), (r.bottom as f64).min(my + mh))
        } else {
            (mx, my, mx + mw, my + mh)
        };
        if right - l < 40.0 || b - t < 40.0 {
            return (mx + mw * 0.5, my + mh * 0.45);
        }
        (l + (right - l) * 0.5, t + (b - t) * 0.45)
    }

    /// Go to the field the keys end up in, unless the cursor is there.
    fn to_field(&mut self, m: Manner) -> Result<(), String> {
        let inside = |[x, y, w, h]: [f64; 4], (px, py): (f64, f64)| px >= x && py >= y && px < x + w && py < y + h;
        let mut r = RECT::default();
        // SAFETY: a plain query; a stale handle only fails.
        let _ = unsafe { GetWindowRect(probe::hwnd(self.front.hwnd), &mut r) };
        let window = [r.left as f64, r.top as f64, (r.right - r.left) as f64, (r.bottom - r.top) as f64];
        // Not one of another window, and not one scrolled out of sight.
        let spot = self.field.take().map(|f| (f, typing_spot(f))).filter(|(_, at)| inside(window, *at));
        match spot {
            Some((f, (x, y))) if !self.ghost.is_some_and(|g| inside(f, g)) => self.glide(x, y, "move", m),
            _ => Ok(()),
        }
    }

    /// Glide Breeze's cursor to a point, slow enough to follow.
    fn glide(&mut self, x: f64, y: f64, act: &'static str, m: Manner) -> Result<(), String> {
        let from = self.ghost.or_else(pointer).unwrap_or((x, y));
        let far = (x - from.0).hypot(y - from.1);
        let factor = match m.pace {
            Pace::Deliberate => 1.6,
            Pace::Balanced => 1.0,
            Pace::Fast => 0.35,
        };
        let ms = match m.held {
            true => far.min(24.0),
            false if far < 3.0 => 0.0,
            false => (190.0 + far * 0.3).min(620.0) * factor,
        } as u64;
        self.show((x, y), act, ms, String::new());
        self.nap(ms)
    }

    fn send(&mut self, events: &[E]) -> Result<(), String> {
        let start = Instant::now();
        loop {
            match self.input.post(events, Mode::Drive, None) {
                Ok(_) => return Ok(()),
                // The user still holds a shortcut key: wait for it to go up.
                Err(e) if e.contains("release Shift") && start.elapsed() < Duration::from_secs(4) => self.nap(40)?,
                Err(e) if e.contains("release Shift") => return Err("a Shift, Ctrl, Alt or Win key is held down".into()),
                Err(e) if e.contains("SendInput was blocked") => {
                    return Err("Windows blocked the input: the window in front runs as administrator".into());
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Put the pointer back where the user had it.
    fn give_back(&mut self, was: Option<(f64, f64)>, m: Manner) {
        if let (true, Some((x, y))) = (m.keep_pointer, was) {
            std::thread::sleep(Duration::from_millis(35));
            let _ = self.input.post(&[E::MouseMove { x, y }], Mode::Drive, None);
        }
    }

    /// Keys go to the front window: it must be the user's app, not the bar.
    fn aim_keys(&mut self) -> Result<(), String> {
        // SAFETY: a plain query.
        let fg = unsafe { GetForegroundWindow() };
        if probe::pid_of(fg) != self.own_pid && !fg.0.is_null() {
            return Ok(());
        }
        let f = front(self.own_pid);
        if f.hwnd == 0 || !opener::focus(f.hwnd) {
            return Err("no app is in front to type into: click its window first".into());
        }
        self.nap(60)
    }

    /// Nothing is clicked or typed in an app the user keeps private.
    fn keep_out(&self, act: &Act) -> Result<(), String> {
        let app = match act {
            Act::Click { x, y, .. } | Act::Scroll { x, y, .. } | Act::Control { x, y, .. } => eyes::private_at(*x, *y),
            Act::Drag { x1, y1, x2, y2 } => eyes::private_at(*x1, *y1).or_else(|| eyes::private_at(*x2, *y2)),
            Act::Type { .. } | Act::Press { .. } | Act::Hold { .. } => Some(front(self.own_pid)).filter(|f| f.private).map(|f| f.app),
            Act::Open { name } => Some(name.clone()).filter(|n| eyes::is_private(n)),
            Act::Move { .. } | Act::Release { .. } => None,
        };
        match app {
            Some(a) => Err(format!("{a} is on the user's list of private apps; leave it alone")),
            None => Ok(()),
        }
    }

    fn act(&mut self, act: Act, m: Manner) -> Result<String, String> {
        if self.halted() {
            return Err("interrupted".into());
        }
        let after = match m.pace {
            Pace::Deliberate => 280,
            Pace::Balanced => 110,
            Pace::Fast => 15,
        };
        self.keep_out(&act)?;
        let was = pointer();
        let done = match act {
            Act::Move { x, y } => {
                self.glide(x, y, "move", m)?;
                self.send(&[E::MouseMove { x, y }])?;
                "moved".to_string()
            }
            Act::Click { x, y, button, count } => {
                let how = match button {
                    Button::Right => "right",
                    _ if count > 1 => "double",
                    _ => "click",
                };
                self.glide(x, y, how, m)?;
                self.click(x, y, button, count)?;
                self.give_back(was, m);
                "clicked".into()
            }
            Act::Drag { x1, y1, x2, y2 } => {
                self.glide(x1, y1, "press", m)?;
                self.send(&[E::MouseMove { x: x1, y: y1 }, E::Sleep { ms: 25 }, E::MouseDown { button: Button::Left }, E::Sleep { ms: 40 }])?;
                let far = (x2 - x1).hypot(y2 - y1);
                let steps = (far / 24.0).clamp(6.0, 45.0) as u64;
                self.show((x2, y2), "drag", steps * 9, String::new());
                for i in 1..=steps {
                    let t = i as f64 / steps as f64;
                    self.send(&[E::MouseMove { x: x1 + (x2 - x1) * t, y: y1 + (y2 - y1) * t }])?;
                    self.nap(9)?;
                }
                self.nap(50)?;
                self.send(&[E::MouseUp { button: Button::Left }])?;
                self.give_back(was, m);
                "dragged".into()
            }
            Act::Scroll { x, y, dx, dy } => {
                self.glide(x, y, "scroll", m)?;
                self.send(&[E::MouseMove { x, y }, E::Sleep { ms: 10 }])?;
                // A few wheel steps at a time, so the page visibly rolls.
                let (mut lx, mut ly) = (scroll_lines(dx), scroll_lines(dy));
                while lx != 0 || ly != 0 {
                    let (sx, sy) = (lx.clamp(-3, 3), ly.clamp(-3, 3));
                    self.send(&[E::Scroll { dx: sx, dy: sy }])?;
                    (lx, ly) = (lx - sx, ly - sy);
                    self.nap(14)?;
                }
                self.give_back(was, m);
                "scrolled".into()
            }
            Act::Type { text } => {
                self.aim_keys()?;
                self.to_field(m)?;
                self.show(self.stage(), "type", 0, "Typing".into());
                // Short runs, so Stop lands between them.
                let chars: Vec<char> = text.chars().collect();
                for part in chars.chunks(24) {
                    if self.halted() {
                        return Err("interrupted while typing".into());
                    }
                    self.send(&[E::Unicode { text: part.iter().collect() }])?;
                    std::thread::sleep(Duration::from_millis(15));
                }
                "typed".into()
            }
            Act::Press { keys } => {
                self.aim_keys()?;
                let ms = if self.ghost.is_none() { 360 } else { 0 };
                self.show(self.stage(), "key", ms, caps(&keys));
                let mut ev: Vec<E> = keys.iter().map(|k| E::KeyDown { key: k.clone() }).collect();
                ev.push(E::Sleep { ms: 18 });
                ev.extend(keys.iter().rev().map(|k| E::KeyUp { key: k.clone() }));
                self.send(&ev)?;
                "pressed".into()
            }
            Act::Hold { key } => {
                let mouse = freefall_client_core::plan::mouse_button(&key).is_some();
                let label = if mouse { String::new() } else { caps(std::slice::from_ref(&key)) };
                self.show(self.stage(), if mouse { "press" } else { "key" }, 0, label);
                self.send(&[match freefall_client_core::plan::mouse_button(&key) {
                    Some(button) => E::MouseDown { button },
                    None => E::KeyDown { key },
                }])?;
                "holding".into()
            }
            Act::Release { key } if key == "all" => {
                self.input.release_all()?;
                "released".into()
            }
            Act::Release { key } => {
                self.send(&[match freefall_client_core::plan::mouse_button(&key) {
                    Some(button) => E::MouseUp { button },
                    None => E::KeyUp { key },
                }])?;
                "released".into()
            }
            Act::Control { el, focus, x, y } => {
                self.glide(x, y, if focus { "move" } else { "click" }, m)?;
                // Fields and menus want a real click; the rest can be pressed
                // without touching the user's pointer.
                let quiet = !focus && matches!(el.role.as_str(), "button" | "link" | "checkbox" | "radio" | "tab" | "cell");
                let pressed = quiet
                    && self.front.target.is_some_and(|target| {
                        let el = el.clone();
                        match self.ax.call(Duration::from_millis(900), |reply| AxJob::Act { target, el, focus, reply }) {
                            Some(r) => r.is_ok(),
                            // No answer in time: the press went out and opened
                            // something that keeps the app busy.
                            None => true,
                        }
                    });
                if !pressed {
                    self.click(x, y, Button::Left, 1)?;
                    self.give_back(was, m);
                }
                "pressed".into()
            }
            Act::Open { name } => {
                let ms = if self.ghost.is_none() { 360 } else { 0 };
                self.show(self.stage(), "open", ms, format!("Opening {}", crate::prompt::one_line(&name, 40)));
                opener::open(&name, &mut self.apps)?
            }
        };
        self.nap(if m.held { 0 } else { after })?;
        Ok(done)
    }

    fn click(&mut self, x: f64, y: f64, button: Button, count: u32) -> Result<(), String> {
        let mut ev = vec![E::MouseMove { x, y }, E::Sleep { ms: 16 }];
        for i in 0..count.max(1) {
            if i > 0 {
                ev.push(E::Sleep { ms: 45 });
            }
            ev.extend([E::MouseDown { button }, E::Sleep { ms: 14 }, E::MouseUp { button }]);
        }
        self.send(&ev)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn look(region: [f64; 4], width: u32, height: u32) -> Look {
        Look {
            shot: Shot { jpeg: vec![], width, height, region },
            display: 1,
            displays: 1,
            front: Front::default(),
            pointer: None,
            controls: None,
        }
    }

    #[test]
    fn keys_read_like_a_keyboard() {
        let k = |s: &str| caps(&s.split('+').map(String::from).collect::<Vec<_>>());
        assert_eq!(k("ctrl+shift+t"), "Ctrl + Shift + T");
        assert_eq!(k("win+up"), "Win + ↑");
        assert_eq!(k("escape"), "Esc");
        assert_eq!(k("f5"), "F5");
        assert_eq!(k("é"), "É");
    }

    #[test]
    fn it_types_inside_the_field() {
        for f in [[100.0, 40.0, 900.0, 32.0], [0.0, 0.0, 60.0, 20.0], [0.0, 0.0, 1920.0, 1000.0]] {
            let (x, y) = typing_spot(f);
            assert!(x > f[0] && x < f[0] + f[2] && y > f[1] && y < f[1] + f[3]);
        }
    }

    /// The picture is in physical pixels, so Windows' scaling must not shift
    /// a click: whatever the size, a spot in the picture is the same spot on
    /// the monitor.
    #[test]
    fn a_click_lands_where_the_picture_shows_it() {
        for (region, w, h, what) in [
            ([0.0, 0.0, 1920.0, 1080.0], 1920, 1080, "full HD at 100 %"),
            ([0.0, 0.0, 2560.0, 1440.0], 1920, 1080, "QHD at 150 %, shrunk"),
            ([0.0, 0.0, 3840.0, 2160.0], 1920, 1080, "4K at 200 %, shrunk"),
            ([-1920.0, 0.0, 1920.0, 1080.0], 1920, 1080, "a second monitor on the left"),
            ([1920.0, -360.0, 2560.0, 1440.0], 1920, 1080, "one on the right, higher up"),
            ([-1080.0, 120.0, 1080.0, 1920.0], 1080, 1920, "an upright one"),
        ] {
            let l = look(region, w, h);
            for (fx, fy) in [(0.0, 0.0), (0.25, 0.75), (0.5, 0.5), (0.999, 0.999)] {
                let (x, y) = (region[0] + region[2] * fx, region[1] + region[3] * fy);
                let px = ((x - region[0]) * w as f64 / region[2]) as i64;
                let py = ((y - region[1]) * h as f64 / region[3]) as i64;
                let (bx, by) = l.to_desktop(px, py);
                let off = (bx - x).abs().max((by - y).abs());
                assert!(off <= l.scale(), "{what}: {off} pixels off");
                assert!(bx >= region[0] && bx < region[0] + region[2] && by >= region[1] && by < region[1] + region[3], "{what}: outside");
            }
        }
    }
}
