//! Settings on disk. Keys are never stored here: see `secrets`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// How an endpoint is spoken to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Api {
    /// Work it out per model on first use, then remember it.
    #[default]
    Auto,
    /// OpenAI Chat Completions, the format most custom endpoints offer.
    Chat,
    /// OpenAI Responses.
    Responses,
    /// Anthropic Messages.
    Anthropic,
    /// Not an address: the user's own Claude Code on this PC.
    ClaudeCode,
}

/// How a model writes screen positions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    #[default]
    Pixels,
    /// A 0-1000 grid over the picture (Gemini and some open models).
    Grid,
}

/// Which name the output limit goes by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LimitField {
    MaxTokens,
    MaxCompletionTokens,
    None,
}

/// Dollars per million tokens.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    /// Input the endpoint still had from before; None: same as `input`.
    #[serde(default)]
    pub cached: Option<f64>,
}

/// What the spending limit counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Per {
    #[default]
    Day,
    Month,
}

/// What Breeze has learned about one model on one endpoint.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Model {
    pub id: String,
    /// Shown instead of the id when the endpoint gives one.
    pub name: Option<String>,
    /// Typed in by hand, so a refresh keeps it.
    pub manual: bool,
    pub api: Option<Api>,
    pub vision: Option<bool>,
    pub space: Option<Space>,
    /// The endpoint refused the reasoning effort setting.
    pub no_effort: bool,
    pub limit: Option<LimitField>,
    /// Average miss in the click test, in pixels of a 1280x720 picture.
    pub click_error: Option<f64>,
    /// Seconds to its first action in the speed test.
    pub first_action: Option<f64>,
    /// Typed in by the user; otherwise the list price is used.
    pub price: Option<Price>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Endpoint {
    pub id: String,
    pub name: String,
    /// `openai`, `anthropic`, `custom`, ...: only used for the icon and defaults.
    pub preset: String,
    pub base_url: String,
    pub api: Api,
    /// Extra request headers. Secret ones belong in the key field.
    pub headers: Vec<(String, String)>,
    pub models: Vec<Model>,
    /// The user accepted sending the key over an unencrypted address.
    pub allow_http: bool,
    /// Claude Code: go with the API key set on this PC and not with the plan.
    pub use_key: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pick {
    pub endpoint: String,
    pub model: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Thinking {
    #[default]
    Quick,
    Balanced,
    Thorough,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Pace {
    Deliberate,
    #[default]
    Balanced,
    Fast,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Dock {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Ears {
    /// A speech model on this PC. English.
    #[default]
    Local,
    /// Windows' own speech recognition. No key needed.
    Windows,
    /// An endpoint's `/audio/transcriptions`.
    Endpoint,
    /// A live voice model that talks with the user and hands the work on.
    Live,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Voice {
    /// Hear the user. With `Ears::Local` that is always, since the sound stays
    /// on this PC. With the others, while the bar is open.
    pub listen: bool,
    /// The user has read that it listens all the time.
    pub told: bool,
    /// Only take what is said with its name.
    pub name_only: bool,
    pub ears: Ears,
    pub endpoint: Option<String>,
    pub model: String,
    /// A BCP 47 tag such as `en-US`; empty follows Windows.
    pub language: String,
    /// Read replies aloud with a Windows voice.
    pub speak: bool,
    pub live_endpoint: Option<String>,
    pub live_model: String,
    /// The voice's name; empty takes the model's own.
    pub live_voice: String,
}

impl Default for Voice {
    fn default() -> Voice {
        Voice {
            listen: true,
            told: false,
            name_only: false,
            ears: Ears::Local,
            endpoint: None,
            model: "gpt-4o-mini-transcribe".into(),
            language: String::new(),
            speak: false,
            live_endpoint: None,
            live_model: String::new(),
            live_voice: String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub endpoints: Vec<Endpoint>,
    pub pick: Option<Pick>,
    pub thinking: Thinking,
    pub pace: Pace,
    pub shortcut: String,
    pub instructions: String,
    pub remember: bool,
    pub memory: Vec<String>,
    pub voice: Voice,
    /// Put the user's pointer back after a click.
    pub keep_pointer: bool,
    /// Carry on by itself once the user stops using the mouse and keyboard.
    pub resume: bool,
    /// Show Breeze in screenshots and recordings (for demos).
    pub visible_in_capture: bool,
    pub theme: String,
    /// Breeze's colour, by its name in `COLORS`.
    pub color: String,
    pub dock: Dock,
    pub max_turns: u32,
    /// Stop when this many dollars are spent; 0 is no limit.
    pub limit: f64,
    pub limit_per: Per,
    /// Fetch new versions of Breeze and put them in place by itself.
    pub auto_update: bool,
    /// Apps Breeze must not see or use, by program name (`outlook`).
    pub private: Vec<String>,
}

/// A colour's name, the colour, and what Breeze turns into when it needs an
/// answer: always easy to tell from its own.
pub type Hue = (&'static str, &'static str, &'static str);

pub const COLORS: [Hue; 12] = [
    ("breeze", "#55cbb1", "#ff8a66"),
    ("white", "#ffffff", "#ff8a66"),
    ("brown", "#7f5e3b", "#ff8a66"),
    ("red", "#cd383c", "#ffd84a"),
    ("orange", "#ec712e", "#ffe06a"),
    ("amber", "#f09d37", "#ff6652"),
    ("green", "#43965e", "#ff8a66"),
    ("teal", "#4aa292", "#ff8a66"),
    ("blue", "#3472d7", "#ff8a66"),
    ("purple", "#7951d8", "#ff8a66"),
    ("pink", "#cf3d86", "#ffd84a"),
    ("gray", "#777777", "#ff8a66"),
];

impl Default for Config {
    fn default() -> Config {
        Config {
            endpoints: vec![],
            pick: None,
            thinking: Thinking::Quick,
            pace: Pace::Balanced,
            shortcut: "Ctrl+Space".into(),
            instructions: String::new(),
            remember: true,
            memory: vec![],
            voice: Voice::default(),
            keep_pointer: true,
            resume: true,
            visible_in_capture: false,
            theme: "auto".into(),
            color: COLORS[0].0.into(),
            dock: Dock::Center,
            max_turns: 60,
            limit: 0.0,
            limit_per: Per::Day,
            auto_update: true,
            private: vec![],
        }
    }
}

impl Config {
    /// The colour picked, or the original when its name is unknown.
    pub fn hue(&self) -> Hue {
        COLORS.into_iter().find(|c| c.0 == self.color).unwrap_or(COLORS[0])
    }

    pub fn endpoint(&self, id: &str) -> Option<&Endpoint> {
        self.endpoints.iter().find(|e| e.id == id)
    }

    pub fn model_mut(&mut self, pick: &Pick) -> Option<&mut Model> {
        let e = self.endpoints.iter_mut().find(|e| e.id == pick.endpoint)?;
        e.models.iter_mut().find(|m| m.id == pick.model)
    }

    /// The endpoint and model that do the work, when both still exist.
    pub fn picked(&self) -> Option<(&Endpoint, &Model)> {
        let pick = self.pick.as_ref()?;
        let e = self.endpoint(&pick.endpoint)?;
        Some((e, e.models.iter().find(|m| m.id == pick.model)?))
    }
}

/// Whose settings, keys and start entry these are. A test build that gets
/// installed next to the real Breeze is built with a name of its own.
pub fn space() -> String {
    std::env::var("BREEZE_KEY_SPACE").unwrap_or_else(|_| option_env!("BREEZE_BUILD_NAME").unwrap_or("Breeze").into())
}

/// `%APPDATA%\Breeze`, or `BREEZE_DATA_DIR` (tests).
pub fn data_dir() -> PathBuf {
    if let Some(d) = std::env::var_os("BREEZE_DATA_DIR") {
        return d.into();
    }
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join(option_env!("BREEZE_BUILD_NAME").unwrap_or("Breeze"))
}

fn file() -> PathBuf {
    data_dir().join("settings.json")
}

/// The saved settings, or the defaults. A file that cannot be read is set
/// aside, never overwritten.
pub fn load() -> Config {
    let path = file();
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Config::default();
    };
    match read(&text) {
        Ok(c) => c,
        Err(_) => {
            let _ = std::fs::rename(&path, path.with_extension("unreadable.json"));
            Config::default()
        }
    }
}

/// An endpoint this version can't use, from another one, is left out; the
/// rest of the settings still count.
fn read(text: &str) -> serde_json::Result<Config> {
    let mut v: serde_json::Value = serde_json::from_str(text)?;
    if let Some(all) = v.get_mut("endpoints").and_then(|e| e.as_array_mut()) {
        all.retain(|e| e.get("api").is_none_or(|a| serde_json::from_value::<Api>(a.clone()).is_ok()));
    }
    if let Some(voice) = v.get_mut("voice").and_then(|e| e.as_object_mut()) {
        let ears = voice.get("ears").and_then(|e| e.as_str()).unwrap_or("windows").to_string();
        // Before 0.5 there was a microphone button, and Windows did the
        // hearing by default. In English the model on this PC does it now.
        if !voice.contains_key("listen") {
            let on = voice.get("on_open").and_then(|b| b.as_bool()).unwrap_or(false);
            voice.insert("listen".into(), on.into());
            let tongue = voice.get("language").and_then(|l| l.as_str()).unwrap_or("").to_lowercase();
            if ears == "windows" && (tongue.is_empty() || tongue.starts_with("en")) {
                voice.remove("ears");
            }
        }
        if serde_json::from_value::<Ears>(ears.into()).is_err() {
            voice.remove("ears");
        }
    }
    let mut c: Config = serde_json::from_value(v)?;
    if c.pick.as_ref().is_some_and(|p| c.endpoint(&p.endpoint).is_none()) {
        c.pick = None;
    }
    Ok(c)
}

pub fn save(c: &Config) -> Result<(), String> {
    let dir = data_dir();
    let fail = |e: std::io::Error| format!("Breeze could not save its settings: {e}");
    std::fs::create_dir_all(&dir).map_err(fail)?;
    let text = serde_json::to_string_pretty(c).map_err(|e| e.to_string())?;
    let tmp = dir.join("settings.json.new");
    std::fs::write(&tmp, text).map_err(fail)?;
    std::fs::rename(&tmp, file()).map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_or_partial_settings_still_load() {
        let c: Config = serde_json::from_str(r#"{"shortcut":"Alt+B","endpoints":[{"id":"a","base_url":"x"}]}"#).unwrap();
        assert_eq!(c.shortcut, "Alt+B");
        assert_eq!(c.endpoints[0].api, Api::Auto);
        assert!(c.keep_pointer);
    }

    #[test]
    fn an_endpoint_of_another_version_does_not_lose_the_rest() {
        let c = read(
            r#"{"shortcut":"Alt+B","pick":{"endpoint":"b","model":"m"},
                "endpoints":[{"id":"a","base_url":"x"},{"id":"b","api":"telepathy"},{"id":"c","api":"chat"}]}"#,
        )
        .unwrap();
        assert_eq!(c.shortcut, "Alt+B");
        assert_eq!(c.endpoints.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["a", "c"]);
        assert_eq!(c.pick, None);
        assert_eq!(read("{}").unwrap().endpoints.len(), 0);
        assert!(read("not json").is_err());
    }

    #[test]
    fn hearing_moves_to_this_pc() {
        let v = |t: &str| read(&format!(r#"{{"voice":{t}}}"#)).unwrap().voice;
        let old = v(r#"{"on_open":true,"ears":"windows","language":""}"#);
        assert!(old.listen && old.ears == Ears::Local, "{old:?}");
        // The microphone was off, and stays off.
        assert!(!v(r#"{"on_open":false,"ears":"windows"}"#).listen);
        // Another language, or a choice of one's own.
        assert_eq!(v(r#"{"on_open":true,"ears":"windows","language":"de-DE"}"#).ears, Ears::Windows);
        assert_eq!(v(r#"{"on_open":true,"ears":"endpoint"}"#).ears, Ears::Endpoint);
        // From then on Windows is a choice too.
        assert_eq!(v(r#"{"listen":true,"ears":"windows"}"#).ears, Ears::Windows);
        assert_eq!(v(r#"{"listen":true,"ears":"telepathy"}"#).ears, Ears::Local);
        assert!(read("{}").unwrap().voice.listen);
    }

    #[test]
    fn colours_fall_back_to_the_original() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c.hue().0, "breeze");
        assert_eq!(Config { color: "blue".into(), ..c.clone() }.hue().1, "#3472d7");
        assert_eq!(Config { color: "plaid".into(), ..c }.hue().0, "breeze");
        // The colour that asks for an answer stands out from its own.
        let rgb = |h: &str| u32::from_str_radix(&h[1..], 16).map(|v| [16, 8, 0].map(|s| (v >> s & 255) as i32)).unwrap();
        for (name, own, ask) in COLORS {
            let far: i32 = rgb(own).iter().zip(rgb(ask)).map(|(a, b)| (a - b).abs()).sum();
            assert!(far > 90, "{name}: {far}");
        }
    }

    #[test]
    fn a_pick_whose_model_is_gone_is_no_pick() {
        let mut c = Config { pick: Some(Pick { endpoint: "a".into(), model: "m".into() }), ..Default::default() };
        assert!(c.picked().is_none());
        c.endpoints.push(Endpoint { id: "a".into(), models: vec![Model { id: "m".into(), ..Default::default() }], ..Default::default() });
        assert!(c.picked().is_some());
    }
}
