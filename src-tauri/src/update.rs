//! New versions of Breeze: look for one on GitHub, fetch it, and put it in
//! place while nobody is using Breeze. An update counts only with the
//! signature of Breeze's own key, over the file and its version number.

use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use breeze_core::config::data_dir;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};
use windows::Win32::System::SystemInformation::GetTickCount;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};

use crate::{App, windows_};

pub const PAGE: &str = "https://github.com/abdurrhmanmoustafa-eng/breeze/releases/latest";

/// The start of Breeze, and of the PC, comes first.
const FIRST: Duration = Duration::from_secs(20);
const EVERY: Duration = Duration::from_secs(6 * 3600);
/// After no luck, such as without internet.
const AGAIN: Duration = Duration::from_secs(30 * 60);
const TICK: Duration = Duration::from_secs(10);
/// Nobody has touched the PC for this long.
const AWAY: Duration = Duration::from_secs(60);
/// A version that did not get in by itself this often waits for the user.
const TRIES: u32 = 2;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    #[default]
    Unknown,
    Looking,
    Current,
    /// `part` of 1 is here.
    Fetching { version: String, part: f64 },
    Ready { version: String },
    /// This copy was not installed, so there is nothing to put it in place of.
    Found { version: String },
    Problem { message: String },
}

#[derive(Default)]
pub struct Updates {
    state: Mutex<State>,
    ready: Mutex<Option<(Update, Vec<u8>)>>,
    looking: tokio::sync::Mutex<()>,
}

impl Updates {
    pub fn state(&self) -> State {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

fn set(app: &AppHandle, s: State) {
    let version = match &s {
        State::Ready { version } => Some(version.clone()),
        _ => None,
    };
    let menu_changes = matches!(s, State::Ready { .. }) || matches!(app.state::<Updates>().state(), State::Ready { .. });
    *app.state::<Updates>().state.lock().unwrap_or_else(|e| e.into_inner()) = s.clone();
    if menu_changes
        && let Some(tray) = app.tray_by_id("breeze")
        && let Ok(menu) = crate::menu(app, version.as_deref())
    {
        let _ = tray.set_menu(Some(menu));
    }
    let _ = app.emit("update", s);
}

/// The installer puts its uninstaller next to the program.
fn installed() -> bool {
    std::env::current_exe().is_ok_and(|e| e.with_file_name("uninstall.exe").exists())
}

/// Look for a new version and fetch it. False: that did not work.
pub async fn look(app: &AppHandle) -> bool {
    let updates = app.state::<Updates>();
    let Ok(_one) = updates.looking.try_lock() else { return true };
    if matches!(updates.state(), State::Ready { .. }) {
        return true;
    }
    set(app, State::Looking);
    let end = fetch(app).await;
    let fine = end.is_ok();
    set(app, end.unwrap_or_else(|message| State::Problem { message }));
    fine
}

async fn fetch(app: &AppHandle) -> Result<State, String> {
    let away = || "Breeze could not look for a new version. Check your internet connection and try again.".to_string();
    // After the update Breeze waits in the tray, like after a start of Windows.
    let updater = app.updater_builder().installer_arg("--quiet").build().map_err(|_| away())?;
    let found = tokio::time::timeout(Duration::from_secs(30), updater.check()).await.map_err(|_| away())?;
    let Some(update) = found.map_err(|_| away())? else { return Ok(State::Current) };
    let version = update.version.clone();
    if !installed() {
        return Ok(State::Found { version });
    }
    let (mut here, mut shown) = (0, -1.0);
    let part = |n: usize, all: Option<u64>| {
        here += n;
        let part = all.filter(|a| *a > 0).map_or(0.0, |a| (here as f64 / a as f64).min(1.0));
        if part - shown >= 0.02 {
            shown = part;
            set(app, State::Fetching { version: version.clone(), part });
        }
    };
    let bytes = tokio::time::timeout(Duration::from_secs(20 * 60), update.download(part, || {}))
        .await
        .map_err(|_| "The new version took too long to arrive. Breeze will try again later.".to_string())?
        .map_err(|e| match e {
            tauri_plugin_updater::Error::Network(_) | tauri_plugin_updater::Error::Reqwest(_) => {
                "The new version did not arrive. Breeze will try again later.".to_string()
            }
            _ => "The new version is not signed by Breeze, so it was not installed.".to_string(),
        })?;
    let version = update.version.clone();
    *app.state::<Updates>().ready.lock().unwrap_or_else(|e| e.into_inner()) = Some((update, bytes));
    Ok(State::Ready { version })
}

/// Put the fetched version in place. Breeze ends here, and the installer
/// starts the new one.
pub fn install(app: &AppHandle) -> Result<(), String> {
    let Some((update, bytes)) = app.state::<Updates>().ready.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return Err("There is no new version waiting.".into());
    };
    let a = app.state::<App>();
    a.session.stop();
    a.voice.set(false);
    let e = update.install(bytes).err().map(|e| e.to_string()).unwrap_or_default();
    let message = format!("Windows did not start the installer. {e}");
    set(app, State::Problem { message: message.clone() });
    Err(message)
}

fn tries_file() -> PathBuf {
    data_dir().join("update-tries.txt")
}

fn tries(version: &str) -> u32 {
    count(&std::fs::read_to_string(tries_file()).unwrap_or_default(), version)
}

/// The file holds one version and how often it was tried.
fn count(text: &str, version: &str) -> u32 {
    text.split_once(' ').filter(|(v, _)| *v == version).and_then(|(_, n)| n.trim().parse().ok()).unwrap_or(0)
}

/// Nothing of Breeze is on screen or at work, and the user is not at the PC.
fn nobody_minds(app: &AppHandle) -> bool {
    let a = app.state::<App>();
    let busy = a.session.busy().load(Ordering::SeqCst) || a.open.load(Ordering::SeqCst) || a.drawings.load(Ordering::SeqCst);
    !busy && !a.voice.is_on() && !windows_::settings_open(app) && untouched() > AWAY
}

fn untouched() -> Duration {
    let mut l = LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
    // SAFETY: plain queries.
    unsafe {
        if !GetLastInputInfo(&mut l).as_bool() {
            return Duration::ZERO;
        }
        Duration::from_millis(GetTickCount().wrapping_sub(l.dwTime) as u64)
    }
}

/// The updater leaves each installer behind in the temporary folder.
fn tidy(app: &AppHandle) {
    let mine = format!("{}-", app.package_info().name);
    for f in std::fs::read_dir(std::env::temp_dir()).into_iter().flatten().flatten() {
        let n = f.file_name().to_string_lossy().into_owned();
        if n.starts_with(&mine) && n.contains("-updater-") {
            let _ = std::fs::remove_dir_all(f.path());
        }
    }
}

/// Look now and then, for as long as Breeze runs.
pub fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST).await;
        tidy(&app);
        let mut next = Instant::now();
        loop {
            if app.state::<App>().store.get().auto_update {
                if let State::Ready { version } = app.state::<Updates>().state() {
                    let n = tries(&version);
                    if n < TRIES && nobody_minds(&app) {
                        let _ = std::fs::write(tries_file(), format!("{version} {}", n + 1));
                        let _ = install(&app);
                    }
                } else if Instant::now() >= next {
                    let fine = look(&app).await;
                    next = Instant::now() + if fine { EVERY } else { AGAIN };
                }
            }
            tokio::time::sleep(TICK).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_that_will_not_go_in_is_not_tried_for_ever() {
        assert_eq!(count("0.4.0 2", "0.4.0"), 2);
        assert_eq!(count("0.4.0 2", "0.4.1"), 0);
        assert_eq!(count("", "0.4.0"), 0);
        assert_eq!(count("0.4.0 many", "0.4.0"), 0);
    }

    #[test]
    fn the_windows_hear_the_state_by_name() {
        let s = |s: State| serde_json::to_string(&s).unwrap();
        assert_eq!(s(State::Current), r#"{"state":"current"}"#);
        assert_eq!(s(State::Ready { version: "1.0.0".into() }), r#"{"state":"ready","version":"1.0.0"}"#);
    }
}
