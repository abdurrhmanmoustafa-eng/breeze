//! What the windows can ask for. Keys go in, and never come back out.

use std::sync::atomic::Ordering;

use breeze_core::config::{Config, Endpoint, Model, Pick};
use breeze_core::event::Event;
use breeze_core::llm::{Learned, catalog, probe};
use breeze_core::secrets;
use breeze_core::session::Said;
use breeze_core::meter::{self, Cost, Used};
use breeze_core::speed;
use serde::Serialize;
use serde_json::{Map, Value};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::{App, update, windows_};

type Res<T> = Result<T, String>;

#[derive(Serialize)]
pub struct Boot {
    config: Config,
    /// The colours to choose from.
    colors: [breeze_core::config::Hue; 12],
    /// Endpoints that have a key saved.
    keys: Vec<String>,
    /// How each model is shown, by `endpoint/model`.
    cards: Map<String, Value>,
    problem: Option<String>,
    version: String,
    /// This window's monitor, in physical pixels: x, y, w, h.
    screen: [f64; 4],
    hearing: breeze_core::event::Hearing,
    cost: Cost,
}

#[tauri::command]
pub fn boot(window: tauri::WebviewWindow, app: State<App>) -> Boot {
    let config = app.store.get();
    let mut cards = Map::new();
    for e in &config.endpoints {
        for m in &e.models {
            cards.insert(format!("{}/{}", e.id, m.id), card(&config, e, m));
        }
    }
    let all = breeze_core::eyes::monitors();
    let n = window.label().strip_prefix("overlay-").and_then(|n| n.parse::<usize>().ok()).unwrap_or(1);
    Boot {
        keys: config.endpoints.iter().filter(|e| secrets::get(&e.id).is_some()).map(|e| e.id.clone()).collect(),
        cards,
        colors: breeze_core::config::COLORS,
        config,
        problem: app.shortcut_problem.lock().unwrap().clone(),
        version: window.package_info().version.to_string(),
        screen: all.get(n - 1).map(|m| m.region()).unwrap_or_default(),
        hearing: app.voice.hearing(),
        cost: app.store.meter().cost(&app.store.get()),
    }
}

/// The catalog's card, and what the model costs.
fn card(c: &Config, e: &Endpoint, m: &Model) -> Value {
    let mut v = serde_json::to_value(catalog::card(m)).unwrap_or_default();
    v["price"] = serde_json::to_value(meter::price(c, &e.id, &m.id)).unwrap_or_default();
    v
}

fn changed(app: &AppHandle) {
    crate::new_menu(app);
    crate::tray::repaint(app);
    crate::icon::repaint(app);
    let _ = app.emit("breeze", Event::Settings);
}

#[tauri::command]
pub fn say(handle: AppHandle, app: State<App>, text: String) {
    // The user's app must be in front again before Breeze looks.
    windows_::give_focus_back(&handle);
    app.session.say(Said { text, spoken: false, phrase: None });
}

#[tauri::command]
pub fn stop(app: State<App>) {
    app.session.stop();
}

#[tauri::command]
pub fn answer(handle: AppHandle, app: State<App>, id: u64, yes: bool) {
    windows_::give_focus_back(&handle);
    app.session.answer(id, yes);
}

#[tauri::command]
pub fn resume(app: State<App>) {
    app.session.resume();
}

#[tauri::command]
pub fn dismiss(app: State<App>, id: String) {
    app.session.dismiss(id);
}

/// Listen, or don't until told otherwise.
#[tauri::command]
pub fn mic(handle: AppHandle, app: State<App>, on: bool) -> Res<()> {
    app.store.update(|c| c.voice.listen = on)?;
    windows_::hear(&handle);
    changed(&handle);
    Ok(())
}

#[tauri::command]
pub fn speaking(app: State<App>, on: bool) {
    app.voice.set_deaf(on);
}

/// Change some settings. Endpoints have their own commands.
#[tauri::command]
pub fn save_settings(handle: AppHandle, app: State<App>, patch: Map<String, Value>) -> Res<()> {
    let old = app.store.get();
    let mut v = serde_json::to_value(&old).map_err(|e| e.to_string())?;
    for (k, new) in patch {
        if matches!(k.as_str(), "endpoints" | "pick") || v.get(&k).is_none() {
            return Err(format!("{k} can't be changed here"));
        }
        v[k] = new;
    }
    let new: Config = serde_json::from_value(v).map_err(|e| format!("That value does not fit: {e}"))?;
    if new.shortcut != old.shortcut {
        crate::use_shortcut(&handle, &new.shortcut)?;
        *app.shortcut_problem.lock().unwrap() = None;
    }
    let ears = |v: &breeze_core::config::Voice| (v.ears, v.language.clone(), v.live_endpoint.clone(), v.live_model.clone(), v.live_voice.clone());
    let ears = ears(&new.voice) != ears(&old.voice);
    app.store.update(|c| *c = new.clone())?;
    if new.visible_in_capture != old.visible_in_capture {
        windows_::set_capture(&handle);
    }
    if ears && app.voice.is_on() {
        app.voice.set(false);
    }
    windows_::hear(&handle);
    changed(&handle);
    Ok(())
}

/// Is the user's own Claude Code there and signed in, and how?
#[tauri::command]
pub async fn claude_code(use_key: bool) -> Res<breeze_core::llm::claude_code::Found> {
    breeze_core::llm::claude_code::check(use_key).await.map_err(|e| e.message)
}

/// Add or change an endpoint. `key`: None keeps the saved one.
#[tauri::command]
pub fn save_endpoint(handle: AppHandle, app: State<App>, mut endpoint: Endpoint, key: Option<String>) -> Res<String> {
    endpoint.base_url = breeze_core::llm::tidy_base(&endpoint.base_url);
    endpoint.name = endpoint.name.trim().to_string();
    if endpoint.name.is_empty() {
        return Err("Give the endpoint a name.".into());
    }
    endpoint.headers.retain(|(k, _)| !k.trim().is_empty());
    let old = app.store.get().endpoint(&endpoint.id).cloned();
    if old.is_none() {
        let n = breeze_core::voice::next_id() ^ std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_micros() as u64);
        endpoint.id = format!("e{n:x}");
        endpoint.models.clear();
    }
    let line = breeze_core::llm::Line { client: breeze_core::llm::client(), endpoint: endpoint.clone(), key: None };
    line.check().map_err(|e| e.message)?;
    match key.as_deref().map(str::trim) {
        Some("") => secrets::delete(&endpoint.id)?,
        Some(k) => secrets::set(&endpoint.id, k)?,
        None => {}
    }
    let id = endpoint.id.clone();
    app.store.update(|c| match c.endpoints.iter_mut().find(|e| e.id == endpoint.id) {
        Some(e) => {
            let mut models = std::mem::take(&mut e.models);
            if e.base_url != endpoint.base_url || e.api != endpoint.api {
                // What was learned belongs to the old address.
                for m in &mut models {
                    *m = Model { id: m.id.clone(), name: m.name.clone(), manual: m.manual, vision: m.vision, ..Default::default() };
                }
            }
            *e = Endpoint { models, ..endpoint };
        }
        None => c.endpoints.push(endpoint),
    })?;
    changed(&handle);
    Ok(id)
}

#[tauri::command]
pub fn delete_endpoint(handle: AppHandle, app: State<App>, id: String) -> Res<()> {
    secrets::delete(&id)?;
    app.store.update(|c| {
        c.endpoints.retain(|e| e.id != id);
        if c.pick.as_ref().is_some_and(|p| p.endpoint == id) {
            c.pick = None;
        }
        if c.voice.endpoint.as_deref() == Some(&id) {
            c.voice.endpoint = None;
        }
        if c.voice.live_endpoint.as_deref() == Some(&id) {
            c.voice.live_endpoint = None;
            c.voice.live_model.clear();
        }
    })?;
    changed(&handle);
    Ok(())
}

/// Read the endpoint's model list. Models typed in by hand and what was
/// learned about the others stay.
#[tauri::command]
pub async fn fetch_models(handle: AppHandle, app: State<'_, App>, id: String) -> Res<usize> {
    let line = app.store.line(&id).ok_or("That endpoint is gone.")?;
    let found = line.models().await.map_err(|e| e.message)?;
    let n = found.len();
    app.store.update(|c| {
        let Some(e) = c.endpoints.iter_mut().find(|e| e.id == id) else { return };
        let old = std::mem::take(&mut e.models);
        e.models = found
            .into_iter()
            .map(|m| match old.iter().find(|o| o.id == m.id) {
                Some(o) => Model { name: m.name, vision: o.vision.or(m.vision), ..o.clone() },
                None => m,
            })
            .collect();
        let missing: Vec<Model> = old.into_iter().filter(|o| o.manual && !e.models.iter().any(|m| m.id == o.id)).collect();
        e.models.extend(missing);
        if e.api == breeze_core::config::Api::ClaudeCode
            && let Some(p) = c.pick.as_mut().filter(|p| p.endpoint == id && !e.models.iter().any(|m| m.id == p.model))
            && let Some(m) = breeze_core::llm::claude_code::instead(&p.model, &e.models)
        {
            p.model = m.id.clone();
        }
        if c.pick.is_none() {
            // Something that works out of the box beats an empty picker.
            let good = e.models.iter().find(|m| catalog::card(m).blocked.is_none() && catalog::card(m).vision == Some(true) && catalog::card(m).trait_ == "strong");
            let good = good.or_else(|| e.models.iter().find(|m| catalog::card(m).blocked.is_none()));
            c.pick = good.map(|m| Pick { endpoint: id.clone(), model: m.id.clone() });
        }
    })?;
    changed(&handle);
    Ok(n)
}

#[tauri::command]
pub fn add_model(handle: AppHandle, app: State<App>, endpoint: String, model: String) -> Res<()> {
    let model = model.trim().to_string();
    if model.is_empty() {
        return Err("Type the model's name as the endpoint knows it.".into());
    }
    app.store.update(|c| {
        if let Some(e) = c.endpoints.iter_mut().find(|e| e.id == endpoint) {
            if !e.models.iter().any(|m| m.id == model) {
                e.models.push(Model { id: model.clone(), manual: true, ..Default::default() });
            }
            c.pick.get_or_insert(Pick { endpoint, model });
        }
    })?;
    changed(&handle);
    Ok(())
}

#[tauri::command]
pub fn remove_model(handle: AppHandle, app: State<App>, endpoint: String, model: String) -> Res<()> {
    app.store.update(|c| {
        if let Some(e) = c.endpoints.iter_mut().find(|e| e.id == endpoint) {
            e.models.retain(|m| m.id != model);
        }
        if c.pick == Some(Pick { endpoint, model }) {
            c.pick = None;
        }
    })?;
    changed(&handle);
    Ok(())
}

#[tauri::command]
pub async fn test_model(handle: AppHandle, app: State<'_, App>, endpoint: String, model: String) -> Res<probe::Report> {
    let line = app.store.line(&endpoint).ok_or("That endpoint is gone.")?;
    let pick = Pick { endpoint, model };
    let m = app.store.get().model_mut(&pick).cloned().ok_or("That model is gone.")?;
    let jpeg = tauri::async_runtime::spawn_blocking(probe::jpeg).await.map_err(|e| e.to_string())??;
    let mut learned = Learned::of(&m);
    let r = probe::run(&line, &m, jpeg, &mut learned).await;
    app.store.update(|c| {
        if let Some(m) = c.model_mut(&pick) {
            learned.save_to(m);
            m.vision = r.vision.or(m.vision);
            m.space = r.space.or(m.space);
            m.click_error = r.click_error;
        }
    })?;
    changed(&handle);
    Ok(r)
}

#[tauri::command]
pub fn pick(handle: AppHandle, app: State<App>, endpoint: String, model: String) -> Res<()> {
    app.store.update(|c| c.pick = Some(Pick { endpoint, model }))?;
    changed(&handle);
    Ok(())
}

#[tauri::command]
pub async fn languages() -> Vec<(String, String)> {
    tauri::async_runtime::spawn_blocking(breeze_core::voice::languages).await.unwrap_or_default()
}

#[tauri::command]
pub fn bar_size(handle: AppHandle, w: f64, h: f64) {
    windows_::size_bar(&handle, w, h);
}

#[tauri::command]
pub fn bar_close(handle: AppHandle) {
    windows_::close_bar(&handle);
}

/// Where the face belongs in the bar.
#[tauri::command]
pub fn face_at(handle: AppHandle, x: f64, y: f64) {
    windows_::face_at(&handle, x, y);
}

/// Put the keyboard in the bar's text field.
#[tauri::command]
pub fn bar_type(handle: AppHandle) {
    windows_::open_bar(&handle);
}

/// After a drag: snap to the nearest of left, centre and right.
#[tauri::command]
pub fn bar_dock(handle: AppHandle, app: State<App>, dock: breeze_core::config::Dock) -> Res<()> {
    app.store.update(|c| c.dock = dock)?;
    changed(&handle);
    Ok(())
}

#[tauri::command]
pub fn open_settings(handle: AppHandle, tab: String) {
    windows_::settings(&handle, &tab);
}

/// Pages of Windows' own settings that a message may point to.
#[tauri::command]
pub fn windows_settings(page: String) -> Res<()> {
    let uri = match page.as_str() {
        "speech" => "ms-settings:privacy-speech",
        "mic" => "ms-settings:privacy-microphone",
        _ => return Err("unknown page".into()),
    };
    breeze_core::opener::open(uri, &mut vec![]).map(|_| ())
}

/// Let the overlay take clicks: only while the pointer is on a close button.
#[tauri::command]
pub fn overlay_solid(window: tauri::WebviewWindow, on: bool) {
    windows_::click_through(&window, !on);
}

#[tauri::command]
pub fn overlay_drawings(app: State<App>, on: bool) {
    app.drawings.store(on, Ordering::SeqCst);
}

// ---- new versions

#[tauri::command]
pub fn update(updates: State<update::Updates>) -> update::State {
    updates.state()
}

#[tauri::command]
pub async fn update_look(handle: AppHandle) {
    update::look(&handle).await;
}

#[tauri::command]
pub fn update_now(handle: AppHandle) -> Res<()> {
    update::install(&handle)
}

/// The page with all versions, in the user's browser.
#[tauri::command]
pub fn update_page() -> Res<()> {
    breeze_core::opener::open(update::PAGE, &mut vec![]).map(|_| ())
}

// ---- live voice: the bar has the microphone and the speaker

#[tauri::command]
pub async fn live_offer(app: State<'_, App>, sdp: String) -> Res<String> {
    app.voice.live.offer(sdp).await
}

/// A message from the voice model, over the bar's data channel.
#[tauri::command]
pub fn live_in(app: State<App>, text: String) {
    app.voice.live.message(text);
}

/// Microphone sound as raw bytes: 16 kHz, mono, 16 bit.
#[tauri::command]
pub fn live_audio(app: State<App>, request: tauri::ipc::Request<'_>) {
    if let tauri::ipc::InvokeBody::Raw(pcm) = request.body() {
        app.voice.live.pcm(pcm.clone());
    }
}

#[tauri::command]
pub fn live_lost(app: State<App>, why: String, fix: String) {
    app.voice.live.lost(why, if fix == "mic" { "mic" } else { "" });
}

/// Talk through this live voice model, or without one.
#[tauri::command]
pub fn use_voice(handle: AppHandle, app: State<App>, endpoint: Option<String>, model: String) -> Res<()> {
    let mut v = app.store.get().voice;
    v.ears = if endpoint.is_some() { breeze_core::config::Ears::Live } else { breeze_core::config::Ears::Local };
    if endpoint.is_some() {
        if v.live_model != model {
            // A voice of the one is not a voice of the other.
            v.live_voice.clear();
        }
        (v.live_endpoint, v.live_model) = (endpoint, model);
    }
    let patch = Map::from_iter([("voice".to_string(), serde_json::to_value(v).map_err(|e| e.to_string())?)]);
    save_settings(handle, app, patch)
}

// ---- what it costs

#[derive(Serialize)]
pub struct Costs {
    cost: Cost,
    /// This month, the most expensive first.
    models: Vec<Line>,
}

#[derive(Serialize)]
pub struct Line {
    endpoint: String,
    model: String,
    label: String,
    used: Used,
    /// Paid with a plan, not by the token.
    plan: bool,
}

#[tauri::command]
pub fn costs(app: State<App>) -> Costs {
    let c = app.store.get();
    let models = app
        .store
        .meter()
        .month()
        .into_iter()
        .map(|(key, used)| {
            let (id, model) = key.split_once('/').unwrap_or(("", &key));
            let e = c.endpoint(id);
            Line {
                endpoint: e.map_or_else(|| "Removed endpoint".into(), |e| e.name.clone()),
                model: model.into(),
                label: e
                    .and_then(|e| e.models.iter().find(|m| m.id == model)?.name.clone())
                    .unwrap_or_else(|| catalog::pretty(model)),
                plan: e.is_some_and(|e| e.api == breeze_core::config::Api::ClaudeCode) && used.dollars == 0.0 && !used.unpriced,
                used,
            }
        })
        .collect();
    Costs { cost: app.store.meter().cost(&c), models }
}

#[tauri::command]
pub fn reset_costs(handle: AppHandle, app: State<App>) {
    app.store.meter().reset();
    changed(&handle);
}

/// The user's own price for a model; None goes back to the list price.
#[tauri::command]
pub fn set_price(handle: AppHandle, app: State<App>, endpoint: String, model: String, price: Option<breeze_core::config::Price>) -> Res<()> {
    if price.as_ref().is_some_and(|p| ![p.input, p.output, p.cached.unwrap_or(0.0)].iter().all(|n| n.is_finite() && *n >= 0.0)) {
        return Err("A price can't be negative.".into());
    }
    app.store.update(|c| {
        if let Some(m) = c.model_mut(&Pick { endpoint, model }) {
            m.price = price;
        }
    })?;
    changed(&handle);
    Ok(())
}

// ---- the rest

#[tauri::command]
pub fn autostart() -> bool {
    crate::autostart::is_on()
}

#[tauri::command]
pub fn set_autostart(on: bool) -> Res<()> {
    crate::autostart::set(on)
}

#[tauri::command]
pub async fn open_apps() -> Vec<String> {
    tauri::async_runtime::spawn_blocking(|| breeze_core::body::open_apps(std::process::id())).await.unwrap_or_default()
}

/// Time the picked model on the practice page.
#[tauri::command]
pub async fn speed_test(handle: AppHandle, app: State<'_, App>) -> Res<speed::Report> {
    let pick = app.store.get().pick.ok_or("Pick a model first.")?;
    let r = crate::practice::run(&handle).await?;
    if r.ok {
        app.store.update(|c| {
            if let Some(m) = c.model_mut(&pick) {
                m.first_action = r.first;
            }
        })?;
        changed(&handle);
    }
    Ok(r)
}
