//! Watches for the user's own mouse and keyboard. Moving or typing means
//! hands off; Esc twice means stop. Breeze's own input carries a tag and its
//! own windows don't count, so clicking its Stop button is not a takeover.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use freefall_client_core::safety::{EVENT_TAG, KillSwitch, UserEventKind};
use freefall_windows::win::{monitor::Monitor, probe};
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, WindowFromPoint};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sign {
    /// The pointer moved.
    Moved,
    /// A click, a key or the wheel: the screen may have changed.
    Touched,
    /// Esc twice within a second.
    Stop,
}

fn over_own_window(pid: u32) -> bool {
    let mut p = POINT::default();
    // SAFETY: plain queries.
    unsafe { GetCursorPos(&mut p).is_ok() && probe::pid_of(WindowFromPoint(p)) == pid }
}

fn own_in_front(pid: u32) -> bool {
    // SAFETY: a plain query.
    probe::pid_of(unsafe { GetForegroundWindow() }) == pid
}

/// Runs for the life of the app. `busy` is true while a task runs.
pub fn start(busy: Arc<AtomicBool>, tell: impl Fn(Sign) + Send + 'static) -> Result<(), String> {
    let monitor = Monitor::start()?;
    std::thread::Builder::new()
        .name("breeze-watch".into())
        .spawn(move || {
            let pid = std::process::id();
            let mut kill = KillSwitch::new();
            let mut moves: Vec<f64> = vec![];
            loop {
                let working = busy.load(Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(if working { 8 } else { 60 }));
                for e in monitor.drain() {
                    if e.tag == EVENT_TAG || !working {
                        continue;
                    }
                    match e.kind {
                        // In Breeze's own text box Esc closes the box.
                        UserEventKind::KeyDown { escape: true } if !own_in_front(pid) => {
                            if kill.on_escape(e.t) {
                                kill.reset();
                                tell(Sign::Stop);
                            } else {
                                tell(Sign::Touched);
                            }
                        }
                        UserEventKind::KeyDown { .. } if !own_in_front(pid) => tell(Sign::Touched),
                        UserEventKind::MouseDown | UserEventKind::Scroll if !over_own_window(pid) => tell(Sign::Touched),
                        UserEventKind::MouseMove => {
                            // One stray event is a bumped desk, not a person.
                            moves.retain(|t| e.t - t <= 0.25);
                            moves.push(e.t);
                            if moves.len() >= 3 && !over_own_window(pid) {
                                tell(Sign::Moved);
                            }
                        }
                        _ => {}
                    }
                }
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}
