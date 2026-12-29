//! Live voice: a model that listens and talks by itself (GPT-Live or Gemini
//! Live) and hands every job on the computer to Breeze's own engine and the
//! model picked there. The voice model never touches the PC: it only passes
//! the wish on, and a yes to a question is read from the user's own words.
//!
//! Sound goes through the bar's web view, which removes the echo of the
//! voice itself. GPT-Live is connected from there by WebRTC; for Gemini the
//! bar sends plain sound and the socket is held here. The key stays here in
//! both cases.

use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use crate::config::Config;
use crate::event::{Emit, Event, Phase};
use crate::instant;
use crate::llm::Usage;
use crate::prompt::one_line;
use crate::session::{Said, Session};
use crate::store::Store;

/// The user's sentence is over after this much silence.
const SETTLE: Duration = Duration::from_millis(700);
/// The written words arrive a little later than the hand-over itself.
const TRAIL: Duration = Duration::from_millis(260);
/// Words that still belong to a job that was just handed over.
const LATE: Duration = Duration::from_millis(1500);
const PROGRESS: Duration = Duration::from_secs(6);
/// GPT-Live rests, at a lower price, after this many quiet seconds.
const REST_S: u32 = 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Gpt,
    Gemini,
}

pub fn kind(model: &str) -> Kind {
    if model.to_ascii_lowercase().contains("gemini") { Kind::Gemini } else { Kind::Gpt }
}

const VOICE: &str = r#"You are the voice of Breeze, an assistant that works on the user's Windows PC. You do the talking. Breeze, your backend, sees the screen and does the work: it opens apps, clicks, types, reads what is on screen, and draws over it to explain things.
Speak warmly and briefly: one or two short sentences. Use the user's language.

Backchannel policy: Use few backchannels.

Interruption policy: Stop speaking when the user interrupts. Listen to what they say.

Delegation policy:
Backend tools:
- Computer: see the screen, answer questions about it, open apps and pages, click, type, scroll, draw and point on the screen, remember facts.

Delegate to the backend when:
- The user asks for anything on the computer, or anything about what is on the screen.
- The user corrects, adds to or cancels work already in progress.
- The user answers a question that the backend asked.

Do not delegate when:
- The user only greets you or chats, or asks you to repeat something.
- The speech is clearly meant for someone else in the room, or comes from a video. Then stay silent.

Delegate to the backend before giving an answer that depends on backend work. Do not guess the result while waiting, and never say that something is done before the backend says so.
When the backend needs a yes or an answer, ask the user exactly that, then listen. You can't say yes for them.
You cannot see the screen yourself. Longer answers are shown on screen as text, so say only the main point."#;

/// What the voice model is told. `earlier`: what was said before a reconnect.
fn instructions(k: Kind, model: &str, c: &Config, earlier: &str) -> String {
    let mut s = VOICE.to_string();
    match k {
        Kind::Gemini => {
            s = s.replace("Delegate to the backend when", "Call use_computer when").replace("Delegate to the backend before", "Call use_computer before").replace("Do not delegate when", "Do not call use_computer when");
            s += "\nMessages that start with [Breeze] come from the backend, not from the user. Tell the user what they say in your own words.";
        }
        // The first GPT-Live hands work over with a marker of its own.
        Kind::Gpt if model.ends_with("gpt-live-1") => {
            s = s.replace("Delegate to the backend", "Generate <|SpawnThinking|>").replace("Do not delegate", "Do not generate <|SpawnThinking|>");
        }
        Kind::Gpt => {}
    }
    let own = c.instructions.trim();
    if !own.is_empty() {
        s += &format!("\n\nThe user's standing wishes:\n{}", own.chars().take(1500).collect::<String>());
    }
    if !earlier.is_empty() {
        s += &format!("\n\nEarlier in this conversation (do not greet again):\n{earlier}");
    }
    s
}

/// The session as GPT-Live wants it. `rest`: let it sleep while it is quiet.
fn gpt_session(model: &str, voice: &str, c: &Config, earlier: &str, rest: bool) -> Value {
    let mut s = json!({
        "model": model,
        "instructions": instructions(Kind::Gpt, model, c, earlier),
        "delegation": { "type": "client" },
    });
    if !voice.is_empty() {
        s["audio"] = json!({ "output": { "voice": voice } });
    }
    if rest {
        s["wake_policy"] = json!({ "type": "speech" });
        s["idle_timeout_s"] = json!(REST_S);
    }
    s
}

fn gemini_setup(model: &str, voice: &str, c: &Config, earlier: &str) -> Value {
    let mut gen_ = json!({ "responseModalities": ["AUDIO"] });
    if !voice.is_empty() {
        gen_["speechConfig"] = json!({ "voiceConfig": { "prebuiltVoiceConfig": { "voiceName": voice } } });
    }
    json!({ "setup": {
        "model": format!("models/{}", model.trim_start_matches("models/")),
        "generationConfig": gen_,
        "systemInstruction": { "parts": [{ "text": instructions(Kind::Gemini, model, c, earlier) }] },
        "tools": [{ "functionDeclarations": [{
            "name": "use_computer",
            "description": "Hand a job to Breeze, which sees the user's screen and can use the computer. Also for corrections, and for answers to a question Breeze asked.",
            "parameters": { "type": "OBJECT", "properties": {
                "request": { "type": "STRING", "description": "What the user wants, complete and in their own words and language." }
            }, "required": ["request"] }
        }] }],
        "inputAudioTranscription": {},
        "outputAudioTranscription": {},
        "contextWindowCompression": { "slidingWindow": {} }
    }})
}

// ------------------------------------------------------------------ the brain

/// What should happen next.
#[derive(Clone, Debug, PartialEq)]
pub enum Out {
    /// To the voice model.
    Send(Value),
    /// To Breeze's engine.
    Say { text: String, phrase: u64 },
    Answer(u64, bool),
    Stop,
    Heard { text: String, done: bool },
    /// Sound to play, base64, 24 kHz.
    Sound(String),
    /// The user talks over it: drop what is still queued.
    Hush,
    Ready,
    Resting(bool),
    /// The voice model rests: let Windows' voice say it.
    Aloud(String),
    /// Seconds talked and rested so far.
    Clock { active: u64, paused: u64 },
    Tokens { input: u64, output: u64 },
    Failed(String),
    Closed,
}

struct Bit {
    user: bool,
    text: String,
    /// Bytes of `text` the engine already has.
    handed: usize,
    began: Instant,
}

struct Job {
    /// The hand-over, or the tool calls, that wait for the result.
    ids: Vec<String>,
    phrase: u64,
    text: String,
    at: Instant,
    results: Vec<String>,
}

/// Follows the conversation. No sound, no network: it can be tested alone.
pub struct Brain {
    kind: Kind,
    n: u64,
    talk: Vec<Bit>,
    /// The user's sentence is not finished yet; when its last word came.
    open: Option<Instant>,
    /// Hand over what was said at this moment.
    due: Option<Instant>,
    job: Option<Job>,
    confirming: Option<(u64, Instant)>,
    /// Since when the engine waits for an answer in words.
    asking: Option<Instant>,
    /// The user's answer went straight to the engine.
    answered: Option<Instant>,
    resting: bool,
    /// Facts to pass on silently when it wakes up.
    later: Vec<String>,
    said: bool,
    ending: String,
    title: String,
    progress: Option<Instant>,
    active: bool,
}

impl Brain {
    pub fn new(kind: Kind) -> Brain {
        Brain {
            kind,
            n: 0,
            talk: vec![],
            open: None,
            due: None,
            job: None,
            confirming: None,
            asking: None,
            answered: None,
            resting: false,
            later: vec![],
            said: false,
            ending: String::new(),
            title: String::new(),
            progress: None,
            active: false,
        }
    }

    /// The last things said, for a new connection.
    pub fn earlier(&self) -> String {
        let l: Vec<String> = self.talk.iter().rev().take(8).map(|b| format!("{}: {}", who(b.user), one_line(&b.text, 200))).collect();
        l.into_iter().rev().collect::<Vec<_>>().join("\n")
    }

    /// The connection is new: ids of the old one mean nothing any more.
    pub fn fresh_link(&mut self) {
        self.resting = false;
        if let Some(j) = &mut self.job {
            j.ids.clear();
        }
    }

    /// When `tick` wants to be called next.
    pub fn next(&self) -> Option<Instant> {
        [self.due, self.open.map(|t| t + SETTLE)].into_iter().flatten().min()
    }

    fn append(&mut self, what: &str, content: &str) -> Out {
        self.n += 1;
        let id = self.job.as_ref().and_then(|j| j.ids.last()).cloned();
        Out::Send(json!({
            "type": format!("session.{what}.append"),
            "event_id": format!("breeze_{}", self.n),
            "delegation_id": id,
            // The limit is 500 tokens.
            "content": one_line(content, 1200),
        }))
    }

    /// Something the user should hear.
    fn speak(&mut self, text: &str) -> Vec<Out> {
        match self.kind {
            Kind::Gpt if self.resting => {
                self.later.push(format!("The user was already told: {}", one_line(text, 300)));
                vec![Out::Aloud(text.to_string())]
            }
            Kind::Gpt => vec![self.append("commentary", text)],
            Kind::Gemini => vec![note(text)],
        }
    }

    /// Something it should know, without saying it.
    fn whisper(&mut self, text: &str) -> Vec<Out> {
        match self.kind {
            Kind::Gpt if self.resting => {
                self.later.push(text.to_string());
                vec![]
            }
            Kind::Gpt => vec![self.append("thinking", text)],
            // Every text to Gemini may be answered aloud, so it hears less.
            Kind::Gemini => vec![],
        }
    }

    // ---- from the voice model

    pub fn take(&mut self, v: &Value, now: Instant) -> Vec<Out> {
        match self.kind {
            Kind::Gpt => self.gpt(v, now),
            Kind::Gemini => self.gemini(v, now),
        }
    }

    fn gpt(&mut self, v: &Value, now: Instant) -> Vec<Out> {
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
        match text("type") {
            "session.started" => vec![Out::Ready],
            "session.input_transcript.delta" => self.user(text("delta"), now),
            "session.output_transcript.delta" => {
                self.voice(text("delta"), now);
                vec![]
            }
            "session.delegation.created" => {
                let id = v["delegation"]["id"].as_str().unwrap_or("").to_string();
                self.hand_over(id, now);
                // Work starts at once, so no "let me check that" is needed.
                vec![self.append("thinking", "")]
            }
            "session.paused" => {
                self.resting = true;
                vec![Out::Resting(true)]
            }
            "session.resumed" => {
                self.resting = false;
                let mut out = vec![Out::Resting(false)];
                for t in std::mem::take(&mut self.later) {
                    out.push(self.append("thinking", &t));
                }
                out
            }
            "session.usage.updated" | "session.closed" => {
                let u = &v["usage"];
                let all = u["seconds"].as_u64().unwrap_or(0);
                let paused = u["paused_seconds"].as_u64().unwrap_or(0).min(all);
                let mut out = vec![];
                if all > 0 {
                    out.push(Out::Clock { active: all - paused, paused });
                }
                if text("type") == "session.closed" {
                    out.push(Out::Closed);
                }
                out
            }
            // A refused note does not matter; a session-wide problem does.
            "error" if v["error"]["client_event_id"].is_string() => vec![],
            "error" => vec![Out::Failed(v["error"]["message"].as_str().unwrap_or("The voice service reported a problem.").to_string())],
            _ => vec![],
        }
    }

    fn gemini(&mut self, v: &Value, now: Instant) -> Vec<Out> {
        let mut out = vec![];
        if v.get("setupComplete").is_some() {
            out.push(Out::Ready);
        }
        if let Some(c) = v.get("serverContent") {
            if c["interrupted"].as_bool() == Some(true) {
                out.push(Out::Hush);
            }
            for p in c["modelTurn"]["parts"].as_array().into_iter().flatten() {
                if let Some(d) = p["inlineData"]["data"].as_str() {
                    out.push(Out::Sound(d.to_string()));
                }
            }
            if let Some(t) = c["inputTranscription"]["text"].as_str() {
                out.extend(self.user(t, now));
            }
            if let Some(t) = c["outputTranscription"]["text"].as_str() {
                self.voice(t, now);
            }
        }
        if let Some(calls) = v["toolCall"]["functionCalls"].as_array() {
            let mut wishes = vec![];
            let mut ids = vec![];
            for f in calls {
                let id = f["id"].as_str().unwrap_or("").to_string();
                match f["args"]["request"].as_str().map(str::trim).filter(|t| !t.is_empty()) {
                    Some(t) if f["name"] == "use_computer" => {
                        wishes.push(t.to_string());
                        ids.push(id);
                    }
                    _ => out.push(reply(&id, "There is no such tool, or the request was empty.", "SILENT")),
                }
            }
            if !ids.is_empty() {
                out.extend(self.called(ids, wishes.join(" Then: "), now));
            }
        }
        if let Some(u) = v.get("usageMetadata") {
            let n = |k: &str| u[k].as_u64().unwrap_or(0);
            out.push(Out::Tokens { input: n("promptTokenCount"), output: n("responseTokenCount") + n("thoughtsTokenCount") });
        }
        out
    }

    /// Gemini asks for work, in its own summary of the user's words.
    fn called(&mut self, ids: Vec<String>, wish: String, now: Instant) -> Vec<Out> {
        if self.confirming.is_some() && instant::yes_no(&wish).is_some() {
            // Only the user's own words count as an answer, never the word
            // of the voice model. They are here already or on their way.
            match &mut self.job {
                Some(j) => j.ids.extend(ids),
                None => return ids.iter().map(|id| reply(id, "Only the user can answer this. Ask again and listen.", "SILENT")).collect(),
            }
            return vec![];
        }
        let waiting = self.waiting_words();
        self.all_handed();
        self.due = None;
        // The answer it reports has already been passed on word for word.
        let known = waiting.is_empty() && self.answered.is_some_and(|t| now - t < Duration::from_secs(6));
        if known && let Some(j) = &mut self.job {
            j.ids.extend(ids);
            return vec![];
        }
        let mut out: Vec<Out> = vec![];
        for id in self.job.take().into_iter().flat_map(|j| j.ids) {
            out.push(reply(&id, "The user changed this request. The newer one is being worked on.", "SILENT"));
        }
        let phrase = crate::voice::next_id();
        self.begin(Job { ids, phrase, text: wish.clone(), at: now, results: vec![] });
        out.push(Out::Say { text: wish, phrase });
        out
    }

    fn begin(&mut self, j: Job) {
        self.job = Some(j);
        self.said = false;
        self.ending.clear();
        self.asking = None;
        self.progress = None;
    }

    /// GPT-Live says that work is wanted, but not which: that is in what the
    /// user just said.
    fn hand_over(&mut self, id: String, now: Instant) {
        self.due = Some(now + TRAIL);
        match &mut self.job {
            // Its words may be on the way still; `tick` decides.
            Some(j) => j.ids.push(id),
            None => {
                let phrase = 0;
                self.begin(Job { ids: vec![id], phrase, text: String::new(), at: now, results: vec![] });
            }
        }
    }

    fn user(&mut self, delta: &str, now: Instant) -> Vec<Out> {
        if delta.is_empty() {
            return vec![];
        }
        let same = self.open.is_some() && self.talk.last().is_some_and(|b| b.user);
        // The voice may say "mm-hmm" in between; that does not end a sentence.
        let at = if same {
            self.talk.len() - 1
        } else if let Some(i) = self.talk.iter().rposition(|b| b.user).filter(|i| self.open.is_some() && self.talk.len() - i == 2) {
            i
        } else {
            self.talk.push(Bit { user: true, text: String::new(), handed: 0, began: now });
            self.talk.len() - 1
        };
        self.talk[at].text += delta;
        self.open = Some(now);
        let line = self.talk[at].text.trim().to_string();
        let mut out = vec![Out::Heard { text: line.clone(), done: false }];
        // Stop must not wait for anyone's opinion.
        if instant::is_stop(&line) {
            self.all_handed();
            self.open = None;
            self.due = None;
            out.push(Out::Stop);
            return out;
        }
        // The end of a sentence whose start is already being worked on.
        if self.due.is_none() && !self.answering() && self.job.as_ref().is_some_and(|j| j.phrase != 0 && now - j.at < LATE) {
            self.due = Some(now + TRAIL);
        }
        self.trim();
        out
    }

    /// What the user is saying now comes after a question, so it answers it.
    fn answering(&self) -> bool {
        let asked = self.confirming.map(|c| c.1).or(self.asking);
        let last = self.talk.iter().rev().find(|b| b.user && b.handed < b.text.len());
        asked.is_some_and(|t| last.is_some_and(|b| b.began >= t))
    }

    fn voice(&mut self, delta: &str, now: Instant) {
        match self.talk.last_mut() {
            Some(b) if !b.user => b.text += delta,
            _ => self.talk.push(Bit { user: false, text: delta.into(), handed: 0, began: now }),
        }
        self.trim();
    }

    fn trim(&mut self) {
        let extra = self.talk.len().saturating_sub(40);
        self.talk.drain(..extra);
    }

    fn all_handed(&mut self) {
        for b in &mut self.talk {
            b.handed = b.text.len();
        }
    }

    /// What the user said that the engine has not got yet.
    fn waiting_words(&self) -> String {
        let l: Vec<&str> = self.talk.iter().filter(|b| b.user).map(|b| b.text[b.handed..].trim()).filter(|t| !t.is_empty()).collect();
        l.join(" ")
    }

    /// The wish in the user's words, with the voice's questions in between
    /// when it makes no sense without them.
    fn wish(&self) -> String {
        let new: Vec<(bool, &str)> = self.talk.iter().map(|b| (b.user, b.text[b.handed..].trim())).filter(|(_, t)| !t.is_empty()).collect();
        let Some(first) = new.iter().position(|(u, _)| *u) else { return String::new() };
        let last = new.iter().rposition(|(u, _)| *u).unwrap_or(first);
        let words = new[first..=last].iter().filter(|(u, _)| *u).map(|(_, t)| *t).collect::<Vec<_>>().join(" ");
        let short = words.split_whitespace().count() <= 3 && instant::read(&words, true, (1920, 1080)).is_none();
        let asked = first > 0 && new[first - 1].1.ends_with('?') && (short || instant::yes_no(&words).is_some());
        let from = if asked { first - 1 } else { first };
        let part = &new[from..=last];
        if part.iter().all(|(u, _)| *u) {
            return words;
        }
        let l: Vec<String> = part.iter().map(|(u, t)| format!("{}: “{}”", who(*u), one_line(t, 400))).collect();
        format!("(from a voice chat) {}", l.join(" "))
    }

    pub fn tick(&mut self, now: Instant) -> Vec<Out> {
        let mut out = vec![];
        if self.open.is_some_and(|t| t + SETTLE <= now) {
            self.open = None;
            if let Some(b) = self.talk.iter_mut().rev().find(|b| b.user) {
                let (line, began) = (b.text.trim().to_string(), b.began);
                let yes = instant::yes_no(&line);
                if let (Some((id, asked)), Some(yes)) = (self.confirming, yes) {
                    // Only words spoken after the question answer it.
                    if began >= asked {
                        b.handed = b.text.len();
                        self.confirming = None;
                        self.answered = Some(now);
                        out.push(Out::Answer(id, yes));
                    }
                } else if self.asking.is_some() && b.handed == 0 && self.confirming.is_none() {
                    b.handed = b.text.len();
                    self.asking = None;
                    self.answered = Some(now);
                    out.push(Out::Say { text: line.clone(), phrase: crate::voice::next_id() });
                }
                out.push(Out::Heard { text: line, done: true });
            }
        }
        if self.due.is_some_and(|t| t <= now) {
            self.due = None;
            if let Some(last) = self.open.filter(|_| self.answering()) {
                // An answer is read when it is complete.
                self.due = Some(last + SETTLE);
                return out;
            }
            let new = self.wish();
            self.all_handed();
            if self.confirming.is_some() && instant::yes_no(&new).is_some() {
                // Said before the question was asked: it does not answer it.
                return out;
            }
            if let Some(j) = self.job.as_mut().filter(|_| !new.is_empty()) {
                let more = j.phrase != 0 && now - j.at < LATE + TRAIL;
                if more {
                    j.text = format!("{} {new}", j.text);
                } else {
                    j.phrase = crate::voice::next_id();
                    j.text = new;
                    j.at = now;
                    j.results.clear();
                    self.said = false;
                    self.asking = None;
                }
                let j = self.job.as_ref().expect("just used");
                out.push(Out::Say { text: j.text.clone(), phrase: j.phrase });
            } else if self.job.as_ref().is_some_and(|j| j.phrase == 0) && !self.active {
                // Nothing new was said and nothing is running.
                self.job = None;
            }
        }
        out
    }

    // ---- from the engine

    pub fn engine(&mut self, e: &Event, now: Instant) -> Vec<Out> {
        match e {
            Event::Phase { phase: Phase::Idle, .. } => {
                self.active = false;
                self.finish()
            }
            Event::Phase { label, .. } => {
                self.active = true;
                self.title = label.clone();
                vec![]
            }
            Event::Say { text } => {
                self.said = true;
                match (&mut self.job, self.kind) {
                    (Some(j), Kind::Gemini) if !j.ids.is_empty() => {
                        j.results.push(text.clone());
                        vec![]
                    }
                    _ => self.speak(text),
                }
            }
            Event::Question { text } => {
                self.asking = Some(now);
                self.said = true;
                self.speak(&format!("Ask the user: {text}"))
            }
            Event::Confirm { id, text, .. } => {
                self.confirming = Some((*id, now));
                self.speak(&format!("Breeze needs a yes before it goes on. Ask the user: {text}"))
            }
            Event::ConfirmEnd { .. } => {
                self.confirming = None;
                vec![]
            }
            Event::Error { message, .. } => {
                if self.job.is_none() {
                    return vec![];
                }
                self.said = true;
                match self.kind {
                    Kind::Gpt => self.speak(&format!("It did not work: {message}")),
                    Kind::Gemini => {
                        if let Some(j) = &mut self.job {
                            j.results.push(format!("It did not work: {message}"));
                        }
                        vec![]
                    }
                }
            }
            Event::Ended { how } => {
                self.ending = how.to_string();
                vec![]
            }
            Event::Activity { line, ok, .. } if self.job.is_some() => {
                if self.progress.is_some_and(|t| now - t < PROGRESS) {
                    return vec![];
                }
                self.progress = Some(now);
                let title = if self.title.is_empty() { "the request" } else { &self.title };
                let t = format!("Still working on {title}. Last step: {}{}", one_line(line, 80), if *ok { "" } else { " (did not work)" });
                self.whisper(&t)
            }
            _ => vec![],
        }
    }

    fn finish(&mut self) -> Vec<Out> {
        (self.confirming, self.asking) = (None, None);
        let stopped = self.ending.starts_with("stopped");
        let Some(job) = &self.job else { return vec![] };
        if job.phrase == 0 {
            // Handed over, but its words have not come yet: not this one.
            return vec![];
        }
        let out = match self.kind {
            Kind::Gpt => {
                if stopped {
                    self.whisper("The user stopped this. Do not go on with it.")
                } else if self.said {
                    self.whisper("This request is finished.")
                } else if self.ending == "done" {
                    self.speak("Done.")
                } else {
                    self.whisper("Nothing was done: it did not seem to be meant for Breeze.")
                }
            }
            Kind::Gemini => {
                let text = if stopped {
                    "The user stopped this.".to_string()
                } else if job.results.is_empty() {
                    if self.ending == "done" { "Done.".into() } else { "Nothing was done: it did not seem to be meant for Breeze.".into() }
                } else {
                    one_line(&job.results.join(" "), 1600)
                };
                let how = if stopped || self.ending.is_empty() { "SILENT" } else { "WHEN_IDLE" };
                // A new connection doesn't know the calls of the old one.
                if job.ids.is_empty() && !job.results.is_empty() {
                    vec![note(&text)]
                } else {
                    job.ids.iter().map(|id| reply(id, &text, how)).collect()
                }
            }
        };
        self.job = None;
        self.ending.clear();
        self.title.clear();
        out
    }
}

fn who(user: bool) -> &'static str {
    if user { "User" } else { "Breeze" }
}

fn reply(id: &str, result: &str, scheduling: &str) -> Out {
    Out::Send(json!({ "toolResponse": { "functionResponses": [
        { "id": id, "name": "use_computer", "response": { "result": result }, "scheduling": scheduling }
    ] } }))
}

fn note(text: &str) -> Out {
    Out::Send(json!({ "realtimeInput": { "text": format!("[Breeze] {}", one_line(text, 1600)) } }))
}

// ------------------------------------------------------------------ the gate

/// Lets sound through while someone speaks. Quiet minutes are not sent, so
/// they cost nothing and reach nobody.
pub struct Gate {
    floor: f32,
    before: Vec<u8>,
    open: bool,
    quiet_ms: u32,
}

#[derive(Debug, PartialEq)]
pub enum Pass {
    Nothing,
    Sound(Vec<u8>),
    /// The last piece, then the end of the stream.
    Last(Vec<u8>),
}

impl Default for Gate {
    fn default() -> Gate {
        Gate { floor: 0.006, before: vec![], open: false, quiet_ms: 0 }
    }
}

impl Gate {
    const RATE: usize = 16_000;
    /// Kept from before the first loud moment, so no word is clipped.
    const LEAD: usize = Self::RATE * 2 * 4 / 10;
    const HOLD_MS: u32 = 1400;

    pub fn feed(&mut self, pcm: Vec<u8>) -> Pass {
        let n = pcm.len() / 2;
        if n == 0 {
            return Pass::Nothing;
        }
        let sum: f32 = pcm.chunks_exact(2).map(|b| (i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0).powi(2)).sum();
        let loud = (sum / n as f32).sqrt();
        let voice = loud > (self.floor * 3.0).max(0.01);
        self.floor = if loud < self.floor { self.floor * 0.7 + loud * 0.3 } else { (self.floor * 1.006).max(0.0005) };
        self.quiet_ms = if voice { 0 } else { self.quiet_ms + (n * 1000 / Self::RATE) as u32 };
        if !self.open {
            self.before.extend(pcm);
            if !voice {
                let extra = self.before.len().saturating_sub(Self::LEAD) & !1;
                self.before.drain(..extra);
                return Pass::Nothing;
            }
            self.open = true;
            return Pass::Sound(std::mem::take(&mut self.before));
        }
        if self.quiet_ms >= Self::HOLD_MS {
            self.open = false;
            return Pass::Last(pcm);
        }
        Pass::Sound(pcm)
    }
}

// ----------------------------------------------------------------- the actor

enum Msg {
    On,
    Off,
    Offer(String, oneshot::Sender<Result<String, String>>),
    /// From the model, over connection number N.
    In(u64, String),
    Pcm(Vec<u8>),
    /// The connection is gone: why, and which settings page helps.
    Lost(u64, String, &'static str),
    Engine(Event),
}

/// Told when live voice can't go on: the reason and where to fix it.
pub type Ended = Arc<dyn Fn(String, &'static str) + Send + Sync>;

#[derive(Clone)]
pub struct Live {
    tx: mpsc::UnboundedSender<Msg>,
}

impl Live {
    pub fn start(store: Arc<Store>, session: Session, emit: Emit, ended: Ended, rt: &tokio::runtime::Handle) -> Live {
        let (tx, rx) = mpsc::unbounded_channel();
        let a = Actor {
            store,
            session,
            emit,
            ended,
            tx: tx.clone(),
            on: false,
            link: 0,
            wire: None,
            ready: false,
            brain: Brain::new(Kind::Gpt),
            gate: Gate::default(),
            held: vec![],
            tries: vec![],
            clock: (0, 0),
        };
        rt.spawn(a.run(rx));
        Live { tx }
    }

    pub fn set(&self, on: bool) {
        let _ = self.tx.send(if on { Msg::On } else { Msg::Off });
    }
    /// The bar's WebRTC offer; the answer comes back.
    pub async fn offer(&self, sdp: String) -> Result<String, String> {
        let (tx, rx) = oneshot::channel();
        let _ = self.tx.send(Msg::Offer(sdp, tx));
        rx.await.unwrap_or_else(|_| Err("Live voice is off.".into()))
    }
    /// A message from the WebRTC data channel.
    pub fn message(&self, text: String) {
        let _ = self.tx.send(Msg::In(0, text));
    }
    /// Microphone sound: 16 kHz, mono, 16 bit.
    pub fn pcm(&self, pcm: Vec<u8>) {
        let _ = self.tx.send(Msg::Pcm(pcm));
    }
    pub fn lost(&self, why: String, fix: &'static str) {
        let _ = self.tx.send(Msg::Lost(0, why, fix));
    }
    /// What the engine tells the windows, so the voice can tell the user.
    pub fn engine(&self, e: &Event) {
        if matches!(
            e,
            Event::Phase { .. }
                | Event::Say { .. }
                | Event::Question { .. }
                | Event::Confirm { .. }
                | Event::ConfirmEnd { .. }
                | Event::Error { .. }
                | Event::Ended { .. }
                | Event::Activity { .. }
        ) {
            let _ = self.tx.send(Msg::Engine(e.clone()));
        }
    }
}

struct Actor {
    store: Arc<Store>,
    session: Session,
    emit: Emit,
    ended: Ended,
    tx: mpsc::UnboundedSender<Msg>,
    on: bool,
    /// Number of the current connection; older ones are ignored.
    link: u64,
    wire: Option<mpsc::UnboundedSender<Value>>,
    ready: bool,
    brain: Brain,
    gate: Gate,
    /// Sound from before the connection was ready.
    held: Vec<Value>,
    tries: Vec<Instant>,
    /// Voice seconds of this session that were already counted.
    clock: (u64, u64),
}

impl Actor {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Msg>) {
        loop {
            let wake = self.brain.next().unwrap_or_else(|| Instant::now() + Duration::from_secs(3600));
            tokio::select! {
                m = rx.recv() => match m {
                    Some(m) => self.message(m).await,
                    None => return,
                },
                _ = tokio::time::sleep_until(wake.into()) => {
                    let out = self.brain.tick(Instant::now());
                    self.carry_out(out);
                }
            }
        }
    }

    fn tell(&self, e: Event) {
        (self.emit)(e);
    }

    async fn message(&mut self, m: Msg) {
        match m {
            Msg::On if !self.on => {
                if let Some(why) = self.store.meter().over(&self.store.get()) {
                    return (self.ended)(why, "costs");
                }
                self.on = true;
                self.tries.clear();
                self.brain = Brain::new(kind(&self.store.get().voice.live_model));
                self.connect();
            }
            Msg::Off if self.on => {
                self.on = false;
                self.hang_up();
                self.tell(Event::LiveLink { how: "off" });
            }
            Msg::Offer(sdp, back) => {
                let r = if self.on { self.offer(&sdp).await } else { Err("Live voice is off.".into()) };
                let _ = back.send(r);
            }
            Msg::In(link, text) if self.on && (link == 0 || link == self.link) => {
                if let Ok(v) = serde_json::from_str::<Value>(&text) {
                    let out = self.brain.take(&v, Instant::now());
                    self.carry_out(out);
                }
            }
            // The last word on what a finished session took.
            Msg::In(0, text) if self.brain.kind == Kind::Gpt => {
                if let Ok(v) = serde_json::from_str::<Value>(&text)
                    && v["usage"].is_object()
                {
                    let out = self.brain.take(&v, Instant::now());
                    self.carry_out(out.into_iter().filter(|o| matches!(o, Out::Clock { .. })).collect());
                }
            }
            Msg::Pcm(pcm) if self.on && self.brain.kind == Kind::Gemini => self.sound(pcm),
            Msg::Lost(link, why, fix) if self.on && (link == 0 || link == self.link) => self.lost(why, fix),
            Msg::Engine(e) if self.on => {
                let out = self.brain.engine(&e, Instant::now());
                self.carry_out(out);
            }
            _ => {}
        }
    }

    fn connect(&mut self) {
        self.link += 1;
        self.ready = false;
        self.clock = (0, 0);
        self.gate = Gate::default();
        self.brain.fresh_link();
        self.tell(Event::LiveState { state: "connecting" });
        match self.brain.kind {
            // The bar makes the offer; the rest follows from it.
            Kind::Gpt => self.tell(Event::LiveLink { how: "webrtc" }),
            Kind::Gemini => {
                self.tell(Event::LiveLink { how: "pcm" });
                self.dial();
            }
        }
    }

    fn hang_up(&mut self) {
        if self.brain.kind == Kind::Gpt && self.ready {
            self.tell(Event::LiveSend { text: json!({ "type": "session.close" }).to_string() });
        }
        self.link += 1;
        self.wire = None;
        self.ready = false;
        self.held.clear();
    }

    /// Reconnect when a line drops, but not forever.
    fn lost(&mut self, why: String, fix: &'static str) {
        let now = Instant::now();
        // Google hangs up after two quiet minutes. No need to call back until
        // someone says something.
        if self.ready && fix.is_empty() && self.brain.kind == Kind::Gemini && !self.gate.open {
            self.wire = None;
            self.ready = false;
            return self.tell(Event::LiveState { state: "resting" });
        }
        self.tries.retain(|t| now - *t < Duration::from_secs(90));
        self.tries.push(now);
        let hopeless = !fix.is_empty() || self.tries.len() > 3;
        self.wire = None;
        self.ready = false;
        self.tell(Event::LiveLink { how: "off" });
        if hopeless {
            self.on = false;
            self.link += 1;
            return (self.ended)(why, fix);
        }
        self.connect();
    }

    async fn offer(&mut self, sdp: &str) -> Result<String, String> {
        let c = self.store.get();
        let line = c.voice.live_endpoint.as_deref().and_then(|id| self.store.line(id)).ok_or("Pick a live voice model in Settings, Voice.")?;
        let earlier = self.brain.earlier();
        let mut rest = true;
        let mut voice = c.voice.live_voice.trim().to_string();
        loop {
            let body = json!({
                "session": gpt_session(&c.voice.live_model, &voice, &c, &earlier, rest),
                "transport": { "type": "webrtc", "sdp": sdp },
            });
            match line.live(&body).await {
                Ok(answer) => return Ok(answer),
                // An older model may not know how to rest, or that voice.
                Err(e) if rest && (e.message.contains("wake_policy") || e.message.contains("idle_timeout")) => rest = false,
                Err(e) if !voice.is_empty() && e.message.to_lowercase().contains("voice") => voice.clear(),
                Err(e) => {
                    self.on = false;
                    self.link += 1;
                    self.tell(Event::LiveLink { how: "off" });
                    (self.ended)(e.message.clone(), "voice");
                    return Err(e.message);
                }
            }
        }
    }

    /// Open the socket to Gemini.
    fn dial(&mut self) {
        let c = self.store.get();
        let Some(line) = c.voice.live_endpoint.as_deref().and_then(|id| self.store.line(id)) else {
            return self.lost("Pick a live voice model in Settings, Voice.".into(), "voice");
        };
        let setup = gemini_setup(&c.voice.live_model, c.voice.live_voice.trim(), &c, &self.brain.earlier());
        let (tx, mut out) = mpsc::unbounded_channel::<Value>();
        let _ = tx.send(setup);
        self.wire = Some(tx);
        let (back, link) = (self.tx.clone(), self.link);
        tokio::spawn(async move {
            let lost = |why: String, fix| drop(back.send(Msg::Lost(link, why, fix)));
            let (name, url) = (line.endpoint.name.clone(), match line.gemini_socket() {
                Ok(u) => u,
                Err(e) => return lost(e.message, "voice"),
            });
            let dial = tokio_tungstenite::connect_async(url);
            let ws = match tokio::time::timeout(Duration::from_secs(12), dial).await {
                Ok(Ok((ws, _))) => ws,
                Ok(Err(tokio_tungstenite::tungstenite::Error::Http(r))) => {
                    let fix = if matches!(r.status().as_u16(), 400 | 401 | 403 | 404) { "voice" } else { "" };
                    return lost(format!("{name} did not open a live voice connection ({}).", r.status()), fix);
                }
                // Never show the address: the key is in it.
                Ok(Err(_)) => return lost(format!("Breeze could not reach {name} for live voice."), ""),
                Err(_) => return lost(format!("{name} took too long to open live voice."), ""),
            };
            let (mut to, mut from) = ws.split();
            loop {
                tokio::select! {
                    v = out.recv() => match v {
                        Some(v) => if to.send(Message::text(v.to_string())).await.is_err() {
                            return lost(format!("The connection to {name} broke."), "");
                        },
                        // Hung up on purpose.
                        None => {
                            let _ = to.close().await;
                            return;
                        }
                    },
                    m = from.next() => match m {
                        Some(Ok(Message::Text(t))) => drop(back.send(Msg::In(link, t.to_string()))),
                        Some(Ok(Message::Binary(b))) => drop(back.send(Msg::In(link, String::from_utf8_lossy(&b).into_owned()))),
                        Some(Ok(Message::Close(f))) => {
                            let (code, why) = f.map(|f| (u16::from(f.code), line.scrub(&f.reason))).unwrap_or_default();
                            // 1008 is also how it says "nobody spoke for two minutes".
                            let refused = code == 1007 || code == 1003 || (code == 1008 && !why.contains("ABORTED") && !why.to_lowercase().contains("inactiv"));
                            return lost(if why.is_empty() { format!("{name} ended the voice connection.") } else { format!("{name}: {}", one_line(&why, 200)) }, if refused { "voice" } else { "" });
                        }
                        Some(Ok(_)) => {}
                        Some(Err(_)) | None => return lost(String::new(), ""),
                    }
                }
            }
        });
    }

    fn sound(&mut self, pcm: Vec<u8>) {
        let audio = |b: &[u8]| json!({ "realtimeInput": { "audio": { "data": B64.encode(b), "mimeType": "audio/pcm;rate=16000" } } });
        let mut out = vec![];
        match self.gate.feed(pcm) {
            Pass::Nothing => return,
            Pass::Sound(b) => out.push(audio(&b)),
            Pass::Last(b) => out.extend([audio(&b), json!({ "realtimeInput": { "audioStreamEnd": true } })]),
        }
        for v in out {
            self.send(v);
        }
    }

    fn send(&mut self, v: Value) {
        if self.brain.kind == Kind::Gemini && self.wire.is_none() && self.on {
            // It went to sleep after two quiet minutes: this wakes it.
            self.link += 1;
            self.brain.fresh_link();
            self.dial();
        }
        match self.brain.kind {
            Kind::Gpt if self.ready => self.tell(Event::LiveSend { text: v.to_string() }),
            Kind::Gemini if self.ready => {
                if let Some(w) = &self.wire {
                    let _ = w.send(v);
                }
            }
            // At most half a minute of opening words.
            _ if self.held.len() < 750 => self.held.push(v),
            _ => {}
        }
    }

    /// Show what it costs, and hang up at the user's limit.
    fn spent(&mut self) {
        let c = self.store.get();
        self.tell(Event::Cost { cost: self.store.meter().cost(&c) });
        if self.on
            && let Some(why) = self.store.meter().over(&c)
        {
            self.hang_up();
            self.on = false;
            self.tell(Event::LiveLink { how: "off" });
            (self.ended)(why, "costs");
        }
    }

    fn carry_out(&mut self, out: Vec<Out>) {
        for o in out {
            match o {
                Out::Send(v) => self.send(v),
                Out::Say { text, phrase } => self.session.say(Said { text, spoken: true, phrase: Some(phrase) }),
                Out::Answer(id, yes) => self.session.answer(id, yes),
                Out::Stop => self.session.stop(),
                Out::Heard { text, done } => self.tell(Event::Heard { text, done, whose: "mine" }),
                Out::Sound(pcm) => self.tell(Event::LiveSound { pcm }),
                Out::Hush => self.tell(Event::LiveHush),
                Out::Ready => {
                    self.ready = true;
                    self.tell(Event::LiveState { state: "ready" });
                    for v in std::mem::take(&mut self.held) {
                        self.send(v);
                    }
                }
                Out::Resting(on) => self.tell(Event::LiveState { state: if on { "resting" } else { "ready" } }),
                Out::Aloud(text) => self.tell(Event::Aloud { text }),
                Out::Clock { active, paused } => {
                    // The service counts up; only what is new is added.
                    let new = (active.saturating_sub(self.clock.0), paused.saturating_sub(self.clock.1));
                    self.clock = (active.max(self.clock.0), paused.max(self.clock.1));
                    self.store.meter().voice(&self.store.get(), new.0, new.1);
                    self.spent();
                }
                Out::Tokens { input, output } => {
                    let c = self.store.get();
                    if let Some(e) = c.voice.live_endpoint.clone() {
                        self.store.meter().tokens(&c, &e, &c.voice.live_model, &Usage { input, output, cached: 0 });
                        self.spent();
                    }
                }
                Out::Failed(why) => self.tell(Event::Error { message: format!("Live voice: {}", one_line(&why, 240)), fix: "" }),
                Out::Closed => self.lost("The voice service ended the session.".into(), ""),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A conversation with a clock of its own.
    struct Talk {
        b: Brain,
        t: Instant,
    }

    impl Talk {
        fn new(kind: Kind) -> Talk {
            Talk { b: Brain::new(kind), t: Instant::now() }
        }
        /// Let time pass; what falls due on the way comes back.
        fn wait(&mut self, ms: u64) -> Vec<Out> {
            let end = self.t + Duration::from_millis(ms);
            let mut out = vec![];
            while let Some(at) = self.b.next().filter(|n| *n <= end) {
                self.t = at.max(self.t);
                out.extend(self.b.tick(self.t));
            }
            self.t = end;
            out
        }
        fn take(&mut self, v: Value) -> Vec<Out> {
            self.b.take(&v, self.t)
        }
        fn user(&mut self, words: &str) -> Vec<Out> {
            let mut out = vec![];
            for (i, w) in words.split(' ').enumerate() {
                let d = if i == 0 { w.to_string() } else { format!(" {w}") };
                out.extend(match self.b.kind {
                    Kind::Gpt => self.take(json!({ "type": "session.input_transcript.delta", "delta": d })),
                    Kind::Gemini => self.take(json!({ "serverContent": { "inputTranscription": { "text": d } } })),
                });
                out.extend(self.wait(90));
            }
            out
        }
        fn breeze(&mut self, words: &str) {
            self.take(json!({ "type": "session.output_transcript.delta", "delta": words }));
        }
        fn hand_over(&mut self, id: &str) -> Vec<Out> {
            self.take(json!({ "type": "session.delegation.created", "delegation": { "id": id } }))
        }
        fn engine(&mut self, e: Event) -> Vec<Out> {
            self.b.engine(&e, self.t)
        }
        fn end(&mut self, how: &'static str) -> Vec<Out> {
            let mut out = self.engine(Event::Ended { how });
            out.extend(self.engine(Event::Phase { phase: Phase::Idle, label: String::new() }));
            out
        }
    }

    fn says(out: &[Out]) -> Vec<(String, u64)> {
        out.iter().filter_map(|o| if let Out::Say { text, phrase } = o { Some((text.clone(), *phrase)) } else { None }).collect()
    }

    fn sent(out: &[Out]) -> Vec<Value> {
        out.iter().filter_map(|o| if let Out::Send(v) = o { Some(v.clone()) } else { None }).collect()
    }

    fn say(t: &str) -> Event {
        Event::Say { text: t.into() }
    }

    #[test]
    fn a_wish_goes_to_the_engine_and_its_answer_back() {
        let mut t = Talk::new(Kind::Gpt);
        assert_eq!(t.take(json!({ "type": "session.started" })), [Out::Ready]);
        let mut out = t.user("open the calculator please");
        assert!(says(&out).is_empty(), "nothing before the hand-over");
        out = t.hand_over("d1");
        // An empty note keeps it from saying "let me check that".
        assert_eq!((&sent(&out)[0]["type"], &sent(&out)[0]["content"]), (&json!("session.thinking.append"), &json!("")));
        let s = says(&t.wait(400));
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].0, "open the calculator please");
        let out = t.engine(say("The calculator is open."));
        let v = &sent(&out)[0];
        assert_eq!((&v["type"], &v["delegation_id"], &v["content"]), (&json!("session.commentary.append"), &json!("d1"), &json!("The calculator is open.")));
        let end = sent(&t.end("done"));
        assert_eq!(end[0]["type"], "session.thinking.append");
        // Finished: later news has no job to belong to.
        assert!(t.end("done").is_empty());
    }

    #[test]
    fn words_that_come_after_the_hand_over_are_not_lost() {
        let mut t = Talk::new(Kind::Gpt);
        t.user("open the");
        t.hand_over("d1");
        let mut out = t.user(" calculator app");
        out.extend(t.wait(1200));
        let s = says(&out);
        assert_eq!(s.last().unwrap().0, "open the calculator app");
        // Every version has the same number, so the engine replaces the first.
        assert!(s.iter().all(|x| x.1 == s[0].1), "{s:?}");
    }

    #[test]
    fn a_second_wish_is_a_new_one() {
        let mut t = Talk::new(Kind::Gpt);
        t.user("open paint");
        t.hand_over("d1");
        let a = says(&t.wait(400));
        t.wait(6000);
        t.user("and make the circle red");
        t.hand_over("d2");
        let b = says(&t.wait(400));
        assert_eq!(b[0].0, "and make the circle red");
        assert_ne!(a[0].1, b[0].1);
    }

    #[test]
    fn a_short_answer_brings_its_question_along() {
        let mut t = Talk::new(Kind::Gpt);
        t.breeze("Which browser do you mean?");
        t.wait(500);
        t.user("the blue one");
        t.hand_over("d1");
        let s = says(&t.wait(400));
        assert!(s[0].0.contains("Which browser") && s[0].0.contains("the blue one"), "{s:?}");
    }

    #[test]
    fn stop_does_not_wait_for_the_voice_model() {
        for kind in [Kind::Gpt, Kind::Gemini] {
            let mut t = Talk::new(kind);
            assert!(t.user("stop").contains(&Out::Stop));
        }
    }

    #[test]
    fn only_a_yes_spoken_after_the_question_counts() {
        let ask = || Event::Confirm { id: 7, text: "Send the message?".into(), why: String::new() };
        let mut t = Talk::new(Kind::Gpt);
        t.user("yes");
        t.engine(ask());
        assert!(!t.wait(900).iter().any(|o| matches!(o, Out::Answer(..))), "said before it was asked");
        let out = t.user("yes please");
        assert!(!out.iter().any(|o| matches!(o, Out::Answer(..))), "not before the sentence is over");
        assert!(t.wait(900).contains(&Out::Answer(7, true)));

        let mut t = Talk::new(Kind::Gemini);
        t.engine(ask());
        t.wait(300);
        t.user("no don't");
        assert!(t.wait(900).contains(&Out::Answer(7, false)));
        // Anything else is no answer at all.
        let mut t = Talk::new(Kind::Gpt);
        t.engine(ask());
        t.wait(300);
        t.user("what does it say in there");
        assert!(!t.wait(900).iter().any(|o| matches!(o, Out::Answer(..))));
    }

    #[test]
    fn the_voice_model_itself_can_not_say_yes() {
        let mut t = Talk::new(Kind::Gemini);
        t.engine(Event::Confirm { id: 7, text: "Pay now?".into(), why: String::new() });
        t.wait(300);
        let out = t.take(json!({ "toolCall": { "functionCalls": [{ "id": "c1", "name": "use_computer", "args": { "request": "yes" } }] } }));
        assert!(!out.iter().any(|o| matches!(o, Out::Answer(..) | Out::Say { .. })), "{out:?}");
        // Also not in the middle of a job; and the user's own yes still works.
        let mut t = Talk::new(Kind::Gemini);
        t.take(json!({ "toolCall": { "functionCalls": [{ "id": "c1", "name": "use_computer", "args": { "request": "pay the bill" } }] } }));
        t.engine(Event::Confirm { id: 8, text: "Pay now?".into(), why: String::new() });
        let mut out = t.take(json!({ "toolCall": { "functionCalls": [{ "id": "c2", "name": "use_computer", "args": { "request": "Yes." } }] } }));
        out.extend(t.wait(2000));
        assert!(out.is_empty(), "{out:?}");
        t.user("yes");
        assert!(t.wait(900).contains(&Out::Answer(8, true)));
    }

    #[test]
    fn a_quick_yes_answers_and_does_not_start_over() {
        // Within a second and a half of the wish.
        let mut t = Talk::new(Kind::Gemini);
        t.user("write to Sam");
        t.take(json!({ "toolCall": { "functionCalls": [{ "id": "c1", "name": "use_computer", "args": { "request": "write to Sam" } }] } }));
        t.wait(500);
        t.engine(Event::Confirm { id: 7, text: "Send it?".into(), why: String::new() });
        t.wait(300);
        let mut out = t.user("yes please");
        out.extend(t.wait(2000));
        assert!(says(&out).is_empty() && out.contains(&Out::Answer(7, true)), "{out:?}");

        // GPT-Live hands the yes over before the user's sentence is settled.
        let mut t = Talk::new(Kind::Gpt);
        t.user("write to Sam");
        t.hand_over("d1");
        t.wait(2500);
        t.engine(Event::Confirm { id: 7, text: "Send it?".into(), why: String::new() });
        t.breeze("Shall I send it?");
        t.wait(300);
        let mut out = t.user("yes please");
        out.extend(t.hand_over("d2"));
        out.extend(t.wait(2000));
        assert!(says(&out).is_empty() && out.contains(&Out::Answer(7, true)), "{out:?}");

        // More than a yes is a new wish, in full.
        let mut t = Talk::new(Kind::Gpt);
        t.user("write to Sam");
        t.hand_over("d1");
        t.wait(2500);
        t.engine(Event::Confirm { id: 7, text: "Send it?".into(), why: String::new() });
        t.wait(300);
        t.user("yes");
        t.hand_over("d2");
        let mut out = t.user(" but change the name first");
        out.extend(t.wait(2000));
        assert_eq!(says(&out).into_iter().map(|s| s.0).collect::<Vec<_>>(), ["yes but change the name first"]);
        assert!(!out.iter().any(|o| matches!(o, Out::Answer(..))), "{out:?}");
    }

    #[test]
    fn gemini_calls_a_tool_and_gets_the_result() {
        let mut t = Talk::new(Kind::Gemini);
        t.user("what is on my screen");
        let out = t.take(json!({ "toolCall": { "functionCalls": [{ "id": "c1", "name": "use_computer", "args": { "request": "what is on my screen" } }] } }));
        assert_eq!(says(&out)[0].0, "what is on my screen");
        assert!(says(&t.wait(2000)).is_empty(), "not a second time");
        assert!(t.engine(say("A photo of a lighthouse.")).is_empty());
        let v = &sent(&t.end("done"))[0]["toolResponse"]["functionResponses"][0];
        assert_eq!((&v["id"], &v["response"]["result"], &v["scheduling"]), (&json!("c1"), &json!("A photo of a lighthouse."), &json!("WHEN_IDLE")));
    }

    #[test]
    fn an_answer_is_not_passed_on_twice() {
        let mut t = Talk::new(Kind::Gemini);
        t.user("write to Sam");
        t.take(json!({ "toolCall": { "functionCalls": [{ "id": "c1", "name": "use_computer", "args": { "request": "write to Sam" } }] } }));
        t.engine(Event::Question { text: "What should it say?".into() });
        t.wait(2000);
        t.user("that I am late");
        let s = says(&t.wait(900));
        assert_eq!(s[0].0, "that I am late");
        let out = t.take(json!({ "toolCall": { "functionCalls": [{ "id": "c2", "name": "use_computer", "args": { "request": "that I am late" } }] } }));
        assert!(says(&out).is_empty(), "{out:?}");
        t.engine(say("Sent."));
        let ids: Vec<Value> = sent(&t.end("done")).iter().map(|v| v["toolResponse"]["functionResponses"][0]["id"].clone()).collect();
        assert_eq!(ids, ["c1", "c2"]);
    }

    #[test]
    fn a_result_survives_a_new_connection() {
        let mut t = Talk::new(Kind::Gemini);
        t.user("find the cheapest one");
        t.take(json!({ "toolCall": { "functionCalls": [{ "id": "c1", "name": "use_computer", "args": { "request": "find the cheapest one" } }] } }));
        t.engine(say("It is the second one."));
        t.b.fresh_link();
        let v = sent(&t.end("done"));
        assert!(v[0]["realtimeInput"]["text"].as_str().unwrap().contains("It is the second one."), "{v:?}");
        assert!(t.b.earlier().contains("User: find the cheapest one"));
    }

    #[test]
    fn a_resting_voice_is_not_woken_for_a_message() {
        let mut t = Talk::new(Kind::Gpt);
        t.user("tell me when it is done");
        t.hand_over("d1");
        t.wait(400);
        assert_eq!(t.take(json!({ "type": "session.paused" })), [Out::Resting(true)]);
        assert_eq!(t.engine(say("The download is finished.")), [Out::Aloud("The download is finished.".into())]);
        let out = t.take(json!({ "type": "session.resumed" }));
        assert_eq!(out[0], Out::Resting(false));
        assert!(sent(&out)[0]["content"].as_str().unwrap().contains("The download is finished."));
    }

    #[test]
    fn seconds_are_split_into_talking_and_resting() {
        let mut t = Talk::new(Kind::Gpt);
        let out = t.take(json!({ "type": "session.usage.updated", "usage": { "seconds": 90, "paused_seconds": 30 } }));
        assert_eq!(out, [Out::Clock { active: 60, paused: 30 }]);
    }

    #[test]
    fn a_refused_note_is_not_shown_to_the_user() {
        let mut t = Talk::new(Kind::Gpt);
        assert!(t.take(json!({ "type": "error", "error": { "message": "x", "client_event_id": "breeze_1" } })).is_empty());
        assert_eq!(t.take(json!({ "type": "error", "error": { "message": "No credit" } })), [Out::Failed("No credit".into())]);
    }

    #[test]
    fn silence_is_not_sent() {
        let tone = |ms: usize, loud: f32| -> Vec<u8> {
            (0..Gate::RATE * ms / 1000).flat_map(|i| (((i as f32 * 0.2).sin() * loud * 32767.0) as i16).to_le_bytes()).collect()
        };
        let mut g = Gate::default();
        for _ in 0..200 {
            assert_eq!(g.feed(tone(40, 0.002)), Pass::Nothing);
        }
        // The first word comes with a little of what was before it.
        let Pass::Sound(b) = g.feed(tone(40, 0.2)) else { panic!("speech was held back") };
        assert!((300..=480).contains(&(b.len() / 32)), "{} ms", b.len() / 32);
        // A pause inside a sentence stays open, a long one closes.
        for _ in 0..30 {
            assert!(matches!(g.feed(tone(40, 0.002)), Pass::Sound(_)));
        }
        let mut end = None;
        for i in 0..10 {
            if let Pass::Last(_) = g.feed(tone(40, 0.002)) {
                end = Some(i);
                break;
            }
        }
        assert!(end.is_some());
        assert_eq!(g.feed(tone(40, 0.002)), Pass::Nothing);
    }

    #[test]
    fn the_first_gpt_live_uses_its_own_marker() {
        let c = Config::default();
        assert!(instructions(Kind::Gpt, "gpt-live-1", &c, "").contains("Generate <|SpawnThinking|> when"));
        assert!(!instructions(Kind::Gpt, "gpt-live-1.2", &c, "").contains("SpawnThinking"));
        assert!(instructions(Kind::Gemini, "gemini-live-1", &c, "").contains("Call use_computer when"));
        let s = gpt_session("gpt-live-1.2", "", &c, "", true);
        assert_eq!((&s["delegation"]["type"], s.get("audio")), (&json!("client"), None));
    }
}
