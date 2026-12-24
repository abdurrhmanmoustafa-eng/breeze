//! The speed test and its practice window. The window is a second, tiny run of
//! Breeze: the engine never works in windows of its own process.

use std::process::{Child, Command};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use breeze_core::event::Event;
use breeze_core::store::Store;
use breeze_core::session::Said;
use breeze_core::speed::{self, Report, Watch};
use breeze_core::{body, opener};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::App;

pub const FLAG: &str = "--practice";

/// The second run: only the practice window.
pub fn window() {
    tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![practice_done])
        .setup(|app| {
            // In the colour the user picked.
            let own = Store::open().get().hue();
            let hue = serde_json::to_string(&own)?;
            let w = WebviewWindowBuilder::new(app, "practice", WebviewUrl::App("index.html".into()))
                .initialization_script(format!("window.BREEZE_HUE={hue}"))
                .title(speed::TITLE)
                .inner_size(620.0, 470.0)
                .center()
                .resizable(false)
                .build()?;
            crate::icon::dress(&w, own);
            // Nobody wants to find it still open tomorrow.
            std::thread::spawn(|| {
                std::thread::sleep(Duration::from_secs(300));
                std::process::exit(0);
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("the practice window could not open");
}

/// The page checked its own form.
#[tauri::command]
fn practice_done(window: WebviewWindow) {
    let _ = window.set_title(&format!("{}: {}", speed::TITLE, speed::FINISHED));
}

struct Page(Child);

impl Drop for Page {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// The front window when it is the practice page.
fn front() -> Option<body::Front> {
    Some(body::front(std::process::id())).filter(|f| f.title.starts_with(speed::TITLE))
}

pub async fn run(app: &AppHandle) -> Result<Report, String> {
    static ONE: AtomicBool = AtomicBool::new(false);
    let a = app.state::<App>();
    if a.session.busy().load(Ordering::SeqCst) {
        return Err("Breeze is working on something. Try again when it is done.".into());
    }
    if ONE.swap(true, Ordering::SeqCst) {
        return Err("The speed test is already running.".into());
    }
    let (tx, mut rx) = unbounded_channel();
    *a.ears.lock().unwrap() = Some(tx);
    let r = test(app, &mut rx).await;
    *a.ears.lock().unwrap() = None;
    ONE.store(false, Ordering::SeqCst);
    r
}

async fn test(app: &AppHandle, rx: &mut UnboundedReceiver<(Instant, Event)>) -> Result<Report, String> {
    let a = app.state::<App>();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let page = Page(Command::new(exe).arg(FLAG).spawn().map_err(|e| format!("The practice window did not open: {e}"))?);
    let start = Instant::now();
    let mut seen = false;
    while start.elapsed() < Duration::from_secs(12) {
        tokio::time::sleep(Duration::from_millis(120)).await;
        if let Some(h) = body::window_of(page.0.id(), speed::TITLE) {
            opener::focus(h);
            if front().is_some() {
                seen = true;
                break;
            }
        }
    }
    if !seen {
        return Err("The practice window did not come to the front.".into());
    }
    // Let the page draw itself.
    tokio::time::sleep(Duration::from_millis(900)).await;

    let mut quick = vec![];
    for _ in 0..3 {
        let w = one(&a, rx, speed::QUICK, Duration::from_secs(5)).await;
        if let Some(s) = &w.snag {
            return Ok(Report { message: s.clone(), ..Default::default() });
        }
        quick.extend(w.first);
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    quick.sort_by(f64::total_cmp);
    let quick = quick.get(quick.len() / 2).copied();

    let w = one(&a, rx, speed::TASK, Duration::from_secs(90)).await;
    let done = body::window_title(page.0.id(), speed::TITLE).is_some_and(|t| t.ends_with(speed::FINISHED));
    Ok(speed::report(quick, &w, done))
}

async fn one(a: &App, rx: &mut UnboundedReceiver<(Instant, Event)>, text: &str, max: Duration) -> Watch {
    while rx.try_recv().is_ok() {}
    let mut w = Watch::new(Instant::now());
    a.session.say(Said { text: text.into(), spoken: false, phrase: None });
    let over = async {
        while let Some((at, e)) = rx.recv().await {
            if w.take(at, &e) {
                break;
            }
        }
    };
    let late = tokio::time::timeout(max, over).await.is_err();
    if late {
        w.snag = Some(format!("It took longer than {} seconds.", max.as_secs()));
    }
    if w.snag.is_some() {
        a.session.stop();
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    w
}
