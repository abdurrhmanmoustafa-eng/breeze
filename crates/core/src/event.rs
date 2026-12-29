//! What the engine tells the windows. Screen positions are physical pixels
//! of the whole desktop; each overlay window draws the part on its monitor.

use serde::Serialize;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Idle,
    /// Reading the screen or waiting for the model.
    Thinking,
    /// Using the mouse or keyboard.
    Working,
    /// The user is using the computer: hands off.
    Paused,
    /// Waiting for Allow or Don't.
    Confirming,
    /// Waiting for an answer.
    Asking,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct TaskItem {
    pub id: u32,
    pub text: String,
    /// `todo`, `now` or `done`.
    pub state: &'static str,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    Phase { phase: Phase, label: String },
    /// A reply, shown as a caption.
    Say { text: String },
    /// Breeze's own cursor glides to a point over `ms`, then does `act`.
    /// `look`: a task began and it only comes out. `label`: words for what
    /// can't be pointed at, such as `Ctrl + L`.
    Cursor { x: f64, y: f64, act: &'static str, ms: u64, label: String },
    CursorHide,
    Draw { id: String, shape: Value, keep: bool },
    Erase { id: String },
    Clear,
    /// Caption look: size as a factor, colour as a name or #RRGGBB.
    Style { size: Option<f64>, color: Option<String> },
    Tasks { items: Vec<TaskItem> },
    Confirm { id: u64, text: String, why: String },
    ConfirmEnd { id: u64 },
    Question { text: String },
    /// One command line and how it went, for the activity list.
    Activity { line: String, ok: bool, note: String },
    /// `fix`: `settings`, `mic`, `speech` or empty: which help button to show.
    Error { message: String, fix: &'static str },
    /// Speech so far; `done` when the phrase is finished. `whose`: `mine`,
    /// `name` when only its name was said, `maybe` while the model is asked,
    /// or `other`: not for Breeze.
    Heard { text: String, done: bool, whose: &'static str },
    /// How its hearing is.
    Ears(Hearing),
    Level { level: f32 },
    /// How a request ended: `done`, `stopped by the user`, `failed`, ...
    Ended { how: &'static str },
    /// What was spent so far.
    Cost { cost: crate::meter::Cost },
    /// For the bar only. Live voice: open the sound (`webrtc` or `pcm`) or
    /// close it (`off`).
    LiveLink { how: &'static str },
    /// A message for the WebRTC data channel.
    LiveSend { text: String },
    /// Sound to play: base64, 24 kHz, mono, 16 bit.
    LiveSound { pcm: String },
    /// The user talks over it: stop playing.
    LiveHush,
    /// `connecting`, `ready` or `resting`.
    LiveState { state: &'static str },
    /// To be read by Windows' voice.
    Aloud { text: String },
    /// Settings changed: windows re-read them.
    Settings,
}

/// `off`, `fetching` (the speech model, `part` of 1), `loading`, `ready`,
/// `silent` (the microphone gives nothing at all), `nomic` or `problem`.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Hearing {
    pub state: &'static str,
    pub part: f64,
    pub note: String,
}

impl Default for Hearing {
    fn default() -> Hearing {
        Hearing { state: "off", part: 0.0, note: String::new() }
    }
}

impl Event {
    /// Only the bar needs it; the other windows are spared.
    pub fn only_bar(&self) -> bool {
        matches!(
            self,
            Event::LiveLink { .. } | Event::LiveSend { .. } | Event::LiveSound { .. } | Event::LiveHush | Event::LiveState { .. } | Event::Aloud { .. } | Event::Level { .. }
        )
    }
}

pub type Emit = std::sync::Arc<dyn Fn(Event) + Send + Sync>;
