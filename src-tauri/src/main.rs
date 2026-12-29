#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod autostart;
mod commands;
mod icon;
mod practice;
mod tray;
mod update;
mod windows_;

use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use breeze_core::body::Body;
use breeze_core::event::{Emit, Event};
use breeze_core::session::Session;
use breeze_core::store::Store;
use breeze_core::voice::Voice;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::webview::{PermissionKind, PermissionResponse};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

pub struct App {
    pub store: Arc<Store>,
    pub session: Session,
    pub voice: Voice,
    /// The window the user was in when the bar opened, to go back to.
    pub came_from: AtomicIsize,
    /// The bar is on screen.
    pub open: AtomicBool,
    /// The version of Breeze that waits to be put in place.
    pub waiting: Mutex<Option<String>>,
    /// Drawings are on screen: the overlay wants to know the pointer.
    pub drawings: Arc<AtomicBool>,
    pub shortcut_problem: Mutex<Option<String>>,
    /// Clicks go through the bar just now.
    pub through: AtomicBool,
    /// The speed test listens in while it runs.
    pub ears: Mutex<Option<tokio::sync::mpsc::UnboundedSender<(Instant, Event)>>>,
}

/// Make `keys` the shortcut that opens Breeze, in place of the current one.
pub fn use_shortcut(app: &AppHandle, keys: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    let wanted: tauri_plugin_global_shortcut::Shortcut =
        keys.parse().map_err(|_| format!("“{keys}” is not a shortcut Windows can use."))?;
    if gs.is_registered(wanted) {
        return Ok(());
    }
    gs.on_shortcut(wanted, |app, _, e| {
        if e.state == ShortcutState::Pressed {
            windows_::toggle(app);
        }
    })
    .map_err(|_| format!("Another program already uses {keys}. Choose a different shortcut."))?;
    if let Ok(old) = app.state::<App>().store.get().shortcut.parse::<tauri_plugin_global_shortcut::Shortcut>()
        && old != wanted
    {
        let _ = gs.unregister(old);
    }
    Ok(())
}

/// The menu of the icon near the clock.
fn menu(app: &AppHandle) -> tauri::Result<Menu<tauri::Wry>> {
    let a = app.state::<App>();
    let hears = a.store.get().voice.listen;
    // Copied: the menu is made on the main thread, which may want it too.
    let waiting = a.waiting.lock().unwrap().clone();
    let listen = MenuItem::with_id(app, "listen", if hears { "Pause listening" } else { "Listen again" }, true, None::<&str>)?;
    let open = MenuItem::with_id(app, "open", "Open Breeze", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let stop = MenuItem::with_id(app, "stop", "Stop what it is doing", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Breeze", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &stop, &listen, &settings, &PredefinedMenuItem::separator(app)?, &quit])?;
    if let Some(v) = waiting {
        menu.prepend(&MenuItem::with_id(app, "update", format!("Restart to update to {v}"), true, None::<&str>)?)?;
    }
    Ok(menu)
}

/// After something it names has changed.
pub fn new_menu(app: &AppHandle) {
    if let Some(tray) = app.tray_by_id("breeze")
        && let Ok(menu) = menu(app)
    {
        let _ = tray.set_menu(Some(menu));
        let hears = app.state::<App>().store.get().voice.listen;
        let _ = tray.set_tooltip(Some(if hears { "Breeze, listening" } else { "Breeze, not listening" }));
    }
}

fn tray(app: &tauri::App) -> tauri::Result<()> {
    let menu = menu(app.handle())?;
    TrayIconBuilder::with_id("breeze")
        .icon(tauri::include_image!("icons/tray-rest.png"))
        .tooltip("Breeze")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => windows_::open_bar(app),
            "settings" => windows_::settings(app, ""),
            "stop" => app.state::<App>().session.stop(),
            "listen" => {
                let on = !app.state::<App>().store.get().voice.listen;
                let _ = commands::mic(app.clone(), app.state::<App>(), on);
            }
            "update" => {
                let _ = update::install(app);
            }
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, e| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                windows_::open_bar(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn main() {
    if std::env::args().any(|a| a == practice::FLAG) {
        return practice::window();
    }
    let mut app = tauri::Builder::default();
    // A test run with keys of its own works next to the user's Breeze.
    if std::env::var_os("BREEZE_KEY_SPACE").is_none() {
        app = app.plugin(tauri_plugin_single_instance::init(|app, _, _| windows_::open_bar(app)));
    }
    app.plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .manage(update::Updates::default())
        // Live voice hears the user through the bar. Nothing else gets anything.
        .on_permission_request(|w, kind| match kind {
            PermissionKind::Microphone if w.label() == "bar" => PermissionResponse::Allow,
            _ => PermissionResponse::Deny,
        })
        .invoke_handler(tauri::generate_handler![
            commands::boot,
            commands::say,
            commands::stop,
            commands::answer,
            commands::resume,
            commands::dismiss,
            commands::mic,
            commands::speaking,
            commands::save_settings,
            commands::save_endpoint,
            commands::claude_code,
            commands::delete_endpoint,
            commands::fetch_models,
            commands::add_model,
            commands::remove_model,
            commands::test_model,
            commands::pick,
            commands::languages,
            commands::bar_size,
            commands::bar_close,
            commands::face_at,
            commands::bar_type,
            commands::bar_dock,
            commands::open_settings,
            commands::windows_settings,
            commands::overlay_solid,
            commands::overlay_drawings,
            commands::live_offer,
            commands::live_in,
            commands::live_audio,
            commands::live_lost,
            commands::use_voice,
            commands::costs,
            commands::reset_costs,
            commands::set_price,
            commands::autostart,
            commands::set_autostart,
            commands::open_apps,
            commands::speed_test,
            commands::update,
            commands::update_look,
            commands::update_now,
            commands::update_page,
        ])
        .setup(|app| {
            let h = app.handle().clone();
            let out = h.clone();
            let emit: Emit = Arc::new(move |e: Event| {
                // Nobody sees the face move then.
                if matches!(e, Event::Level { .. }) && !out.try_state::<App>().is_some_and(|a| a.open.load(Ordering::SeqCst)) {
                    return;
                }
                windows_::before(&out, &e);
                if let Some(a) = out.try_state::<App>() {
                    a.voice.live.engine(&e);
                    if let Some(t) = &*a.ears.lock().unwrap() {
                        let _ = t.send((Instant::now(), e.clone()));
                    }
                }
                let _ = out.emit(if e.only_bar() { "live" } else { "breeze" }, &e);
            });
            let store = Arc::new(Store::open());
            let body = Body::start(emit.clone())?;
            let rt = tauri::async_runtime::handle().inner().clone();
            let session = {
                let _in = rt.enter();
                Session::start(store.clone(), body, emit.clone())
            };
            let hands = session.clone();
            breeze_core::watch::start(session.busy(), move |s| hands.sign(s))?;
            let voice = Voice::start(store.clone(), session.clone(), emit, rt);
            app.manage(App {
                store: store.clone(),
                session,
                voice,
                came_from: AtomicIsize::new(0),
                open: AtomicBool::new(false),
                waiting: Mutex::new(None),
                drawings: Arc::default(),
                shortcut_problem: Mutex::new(None),
                through: AtomicBool::new(false),
                ears: Mutex::new(None),
            });
            autostart::follow();
            windows_::create(app)?;
            tray(app)?;
            new_menu(app.handle());
            tray::repaint(app.handle());
            icon::repaint(app.handle());
            // Never from a test run.
            if std::env::var_os("BREEZE_KEY_SPACE").is_none() {
                update::start(app.handle());
            }
            // Claude Code may have learned about new models since last time.
            for e in store.get().endpoints.into_iter().filter(|e| e.api == breeze_core::config::Api::ClaudeCode) {
                let h = h.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let _ = commands::fetch_models(h.clone(), h.state::<App>(), e.id).await;
                });
            }
            let keys = store.get().shortcut;
            if let Err(e) = use_shortcut(&h, &keys) {
                *app.state::<App>().shortcut_problem.lock().unwrap() = Some(e);
            }
            // The first start shows where to begin. `--quiet` stays in the
            // tray, for starting with Windows.
            if std::env::args().any(|a| a == "--quiet") {
            } else if store.get().endpoints.is_empty() {
                windows_::settings(&h, "models");
            } else {
                windows_::open_bar(&h);
            }
            windows_::hear(&h);
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Breeze could not start")
        .run(|app, e| match e {
            // Closing the settings window leaves Breeze in the tray.
            tauri::RunEvent::ExitRequested { code: None, api, .. } => api.prevent_exit(),
            tauri::RunEvent::Exit => {
                if let Some(a) = app.try_state::<App>() {
                    a.session.stop();
                    a.voice.set(false);
                    a.open.store(false, Ordering::SeqCst);
                }
            }
            _ => {}
        });
}
