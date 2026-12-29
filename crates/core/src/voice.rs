//! Listening. Speech becomes text on this PC (`ears`), by Windows' own
//! dictation or at an endpoint's `/audio/transcriptions`; `whom` then tells
//! whether it was meant for Breeze. The fourth way is a live voice model that
//! talks back; `live` runs it. Sound is never written to disk.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use windows::Foundation::TypedEventHandler;
use windows::Globalization::Language;
use windows::Media::SpeechRecognition::{
    SpeechContinuousRecognitionCompletedEventArgs, SpeechContinuousRecognitionResultGeneratedEventArgs,
    SpeechContinuousRecognitionSession, SpeechRecognitionHypothesisGeneratedEventArgs,
    SpeechRecognitionResultStatus, SpeechRecognitionScenario, SpeechRecognitionTopicConstraint, SpeechRecognizer,
};
use windows::core::HSTRING;

use crate::config::Ears;
use crate::event::{Emit, Event, Hearing};
use crate::live::Live;
use crate::session::{Said, Session};
use crate::store::Store;
use crate::whom::{Before, Call, Judge, Scene};
use crate::{ears, instant, opener, whom};

/// Speech that has not changed for this long is acted on before Windows says
/// the sentence is over.
const EARLY: Duration = Duration::from_millis(550);
/// How often it looks after its microphone.
const TICK: Duration = Duration::from_secs(3);
/// After its name alone, the next words are for Breeze for this long.
const AWAKE: Duration = Duration::from_secs(10);
/// How often the model may be asked whether something was meant for Breeze.
const PER_MINUTE: usize = 8;
const PER_HOUR: usize = 80;
const RATE: u32 = 16_000;

enum Msg {
    On,
    Off,
    /// Recognizer output: a guess so far, or a finished phrase.
    Heard { text: String, done: bool },
    /// The recognizer stopped by itself; the reason when it matters.
    Ended(Option<(String, &'static str)>),
    /// One finished recording for the endpoint, 16 kHz mono.
    Clip(Vec<i16>),
    /// The speech model on this PC: part of the download, and its end.
    Part(f64),
    Fetched(Result<(), String>),
    /// It is loaded and hears.
    Ready,
    /// The microphone gives nothing but zeros, or no longer.
    Silent(bool),
    /// The model's answer: was it meant for Breeze?
    Judged { text: String, mine: bool },
}

#[derive(Clone)]
pub struct Voice {
    tx: Sender<Msg>,
    on: Arc<AtomicBool>,
    /// Breeze is reading a reply aloud: don't listen to itself.
    deaf: Arc<AtomicBool>,
    /// The sentence that is being said is for somebody else. Its end is still
    /// read, but no more guesses are made: talk and videos would keep the
    /// processor busy for nothing.
    bored: Arc<AtomicBool>,
    hearing: Arc<Mutex<Hearing>>,
    /// When something was last said to it.
    spoken: Arc<Mutex<Option<Instant>>>,
    pub live: Live,
}

impl Voice {
    pub fn start(store: Arc<Store>, session: Session, emit: Emit, rt: tokio::runtime::Handle) -> Voice {
        let (tx, rx) = channel();
        let over = tx.clone();
        let ended = Arc::new(move |why: String, fix| drop(over.send(Msg::Ended(Some((why, fix))))));
        let live = Live::start(store.clone(), session.clone(), emit.clone(), ended, &rt);
        let v = Voice { tx: tx.clone(), on: Arc::default(), deaf: Arc::default(), bored: Arc::default(), hearing: Arc::default(), spoken: Arc::default(), live };
        let me = v.clone();
        let _ = std::thread::Builder::new().name("breeze-voice".into()).spawn(move || {
            let _ = freefall_windows::win::init();
            let judge = Arc::new(Judge::new(store.clone(), emit.clone()));
            Ear {
                store,
                session,
                emit,
                rt,
                me,
                judge,
                phrase: 0,
                sent: String::new(),
                partial: None,
                engine: Engine::Off,
                awake: None,
                last: None,
                others: None,
                asked: VecDeque::new(),
                apps: vec![],
                apps_at: None,
                fetching: false,
                failed: 0,
                again: None,
            }
            .run(rx)
        });
        v
    }

    pub fn set(&self, on: bool) {
        let _ = self.tx.send(if on { Msg::On } else { Msg::Off });
    }
    pub fn is_on(&self) -> bool {
        self.on.load(Ordering::SeqCst)
    }
    pub fn set_deaf(&self, deaf: bool) {
        self.deaf.store(deaf, Ordering::SeqCst);
    }
    pub fn hearing(&self) -> Hearing {
        self.hearing.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }
    /// Did somebody talk to it within this time?
    pub fn spoken_to_within(&self, t: Duration) -> bool {
        self.spoken.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|s| s.elapsed() < t)
    }
}

enum Engine {
    Off,
    /// On, but it can't hear yet: the speech model or a microphone is missing.
    Waiting,
    Local { mic: Mic },
    Windows { rec: SpeechRecognizer, session: SpeechContinuousRecognitionSession, _mic: Option<Mic>, started: Instant },
    Endpoint { mic: Mic },
    /// The bar has the microphone.
    Live,
}

struct Ear {
    store: Arc<Store>,
    session: Session,
    emit: Emit,
    rt: tokio::runtime::Handle,
    me: Voice,
    judge: Arc<Judge>,
    phrase: u64,
    /// What was already passed on of the current phrase.
    sent: String,
    partial: Option<(String, Instant)>,
    engine: Engine,
    /// Its name was called, and nothing followed yet.
    awake: Option<Instant>,
    /// The last words that were for it.
    last: Option<(String, Instant)>,
    /// When somebody last talked who did not mean it.
    others: Option<Instant>,
    /// When the model was asked, within the last hour.
    asked: VecDeque<Instant>,
    apps: Vec<opener::App>,
    apps_at: Option<Instant>,
    fetching: bool,
    /// Downloads that failed in a row, and when to try again.
    failed: u32,
    again: Option<Instant>,
}

impl Ear {
    fn run(&mut self, rx: Receiver<Msg>) {
        loop {
            let wait = match &self.partial {
                None => TICK,
                Some((_, at)) => EARLY.saturating_sub(at.elapsed()),
            };
            match rx.recv_timeout(wait) {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some((text, _)) = self.partial.take() {
                        // Two words may be the start of anything.
                        if text.split_whitespace().count() >= 3 {
                            self.pass(&text);
                        }
                    } else {
                        self.tick();
                    }
                }
                Ok(Msg::On) => {
                    if !self.me.on.swap(true, Ordering::SeqCst) {
                        self.wake();
                    }
                }
                Ok(Msg::Off) => self.close(),
                Ok(Msg::Heard { text, done }) => self.heard(text.trim(), done),
                Ok(Msg::Clip(pcm)) => self.clip(pcm),
                Ok(Msg::Ended(why)) => self.ended(why),
                Ok(Msg::Part(part)) => {
                    if self.fetching && self.me.is_on() {
                        self.tell("fetching", part, "");
                    }
                }
                Ok(Msg::Fetched(end)) => self.fetched(end),
                Ok(Msg::Ready) => {
                    if matches!(self.engine, Engine::Local { .. }) {
                        self.tell("ready", 0.0, "");
                    }
                }
                Ok(Msg::Silent(on)) => {
                    if matches!(self.engine, Engine::Local { .. }) {
                        self.tell(if on { "silent" } else { "ready" }, 0.0, if on { "The microphone gives no sound at all. It may be muted, or Windows may not let Breeze use it." } else { "" });
                    }
                }
                Ok(Msg::Judged { text, mine }) => self.judged(text, mine),
            }
        }
    }

    /// Say how the hearing is, when that has changed.
    fn tell(&self, state: &'static str, part: f64, note: &str) {
        let new = Hearing { state, part, note: note.into() };
        let mut h = self.me.hearing.lock().unwrap_or_else(|e| e.into_inner());
        if *h != new {
            *h = new.clone();
            drop(h);
            (self.emit)(Event::Ears(new));
        }
    }

    fn wake(&mut self) {
        match self.open() {
            Ok(e) => {
                match e {
                    Engine::Waiting => {}
                    Engine::Local { .. } => self.tell("loading", 0.0, ""),
                    _ => self.tell("ready", 0.0, ""),
                }
                self.engine = e;
            }
            // It keeps trying: a headset may still be plugged in.
            Err((message, "mic")) if self.store.get().voice.ears != Ears::Windows => {
                self.engine = Engine::Waiting;
                self.tell("nomic", 0.0, &message);
            }
            Err((message, fix)) => self.fail(message, fix),
        }
    }

    /// Every few seconds: is there something to wait for, or another
    /// microphone than before?
    fn tick(&mut self) {
        match &self.engine {
            Engine::Waiting if !self.fetching && self.again.is_none_or(|t| t <= Instant::now()) => self.wake(),
            Engine::Local { mic } | Engine::Endpoint { mic } if mic.gone() => {
                self.engine = Engine::Off;
                self.wake();
            }
            _ => {}
        }
    }

    fn fail(&mut self, message: String, fix: &'static str) {
        self.close();
        self.tell("problem", 0.0, &message);
        (self.emit)(Event::Error { message, fix });
    }

    fn close(&mut self) {
        match std::mem::replace(&mut self.engine, Engine::Off) {
            Engine::Windows { rec, session, .. } => {
                if let Ok(a) = session.CancelAsync() {
                    let _ = a.join();
                }
                let _ = rec.Close();
            }
            Engine::Live => self.me.live.set(false),
            _ => {}
        }
        self.partial = None;
        self.sent.clear();
        self.awake = None;
        self.again = None;
        self.me.on.store(false, Ordering::SeqCst);
        self.tell("off", 0.0, "");
    }

    /// Windows ends a dictation after a long silence: start the next one.
    fn ended(&mut self, why: Option<(String, &'static str)>) {
        match (&self.engine, why) {
            (Engine::Live, Some((message, fix))) => {
                let message = if message.is_empty() { "The live voice connection broke.".into() } else { message };
                self.fail(message, fix);
            }
            (Engine::Local { .. } | Engine::Windows { .. }, Some((message, fix))) => self.fail(message, fix),
            (Engine::Windows { started, .. }, None) => {
                if started.elapsed() < Duration::from_secs(1) {
                    return self.fail("Windows speech recognition keeps stopping. Check the microphone in Windows' sound settings.".into(), "mic");
                }
                self.engine = Engine::Off;
                self.wake();
            }
            _ => {}
        }
    }

    fn fetched(&mut self, end: Result<(), String>) {
        self.fetching = false;
        match end {
            Ok(()) => (self.failed, self.again) = (0, None),
            Err(why) => {
                self.failed += 1;
                self.again = Some(Instant::now() + Duration::from_secs(60 << self.failed.min(5)));
                if self.me.is_on() && matches!(self.engine, Engine::Waiting) {
                    self.tell("problem", 0.0, &why);
                }
                return;
            }
        }
        if self.me.is_on() && matches!(self.engine, Engine::Waiting) {
            self.wake();
        }
    }

    // ------------------------------------------------------------ whose words

    fn scene(&self) -> Scene {
        let s = self.session.scene();
        let last = self.last.as_ref().map(|(_, t)| t.elapsed());
        Scene {
            since: s.since.filter(|_| last.is_some()).into_iter().chain(last).min(),
            others: self.others.map(|t| t.elapsed()),
            awake: self.awake.is_some_and(|t| t.elapsed() < AWAKE),
            name_only: self.store.get().voice.name_only,
            ..s
        }
    }

    /// Is there a program of this name? The list is read when it is first
    /// needed, and again when it may be old.
    fn read(&mut self, text: &str) -> Call {
        let s = self.scene();
        let old = self.apps_at.is_none_or(|t| t.elapsed() > Duration::from_secs(600));
        if old && instant::squash(text).split(' ').any(|w| w == "open" || w == "launch" || w == "start") {
            self.apps = opener::installed();
            self.apps_at = Some(Instant::now());
        }
        whom::read(text, &s, &|name| opener::best(&self.apps, name).is_some())
    }

    fn say(&self, text: &str, done: bool, whose: &'static str) {
        (self.emit)(Event::Heard { text: text.into(), done, whose });
    }

    fn heard(&mut self, text: &str, done: bool) {
        if !self.me.is_on() || self.me.deaf.load(Ordering::SeqCst) {
            return;
        }
        if text.is_empty() {
            if done {
                self.say("", true, "other");
            }
            return;
        }
        // Stop must not wait for the end of the sentence.
        if instant::is_stop(text) && self.session.busy().load(Ordering::SeqCst) {
            self.say(text, true, "mine");
            self.session.stop();
            return self.next();
        }
        match self.read(text) {
            Call::Mine(words) => {
                self.say(&words, done, "mine");
                if done {
                    self.mine(&words);
                } else {
                    if self.awake.is_some() {
                        self.awake = Some(Instant::now());
                    }
                    self.ready();
                    if matches!(self.engine, Engine::Windows { .. }) && self.partial.as_ref().is_none_or(|(t, _)| *t != words) {
                        self.partial = Some((words, Instant::now()));
                    }
                }
            }
            Call::Name => {
                self.say("", done, "name");
                self.ready();
                if done {
                    self.awake = Some(Instant::now());
                    self.next();
                }
            }
            Call::Maybe => {
                self.say(text, done, "maybe");
                if done {
                    self.ask(text);
                    self.next();
                } else {
                    let judge = self.judge.clone();
                    self.rt.spawn(async move { judge.get_ready() });
                }
            }
            Call::No => {
                self.say(text, done, "other");
                if done {
                    self.others = Some(Instant::now());
                    self.next();
                } else if text.split_whitespace().count() >= 4 && !self.session.busy().load(Ordering::SeqCst) {
                    self.me.bored.store(true, Ordering::SeqCst);
                }
            }
        }
    }

    fn next(&mut self) {
        self.partial = None;
        self.phrase += 1;
        self.sent.clear();
    }

    /// Work is coming: have the model ready.
    fn ready(&self) {
        let session = self.session.clone();
        self.rt.spawn(async move { session.get_ready() });
    }

    fn mine(&mut self, words: &str) {
        self.partial = None;
        self.awake = None;
        self.last = Some((words.into(), Instant::now()));
        *self.me.spoken.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.pass(words);
        self.next();
    }

    fn pass(&mut self, text: &str) {
        let same = instant::squash(text);
        if same.is_empty() || same == self.sent {
            return;
        }
        self.sent = same;
        self.session.say(Said { text: text.into(), spoken: true, phrase: Some(self.phrase) });
    }

    /// It could be for Breeze: ask the model, unless it was asked a lot.
    fn ask(&mut self, text: &str) {
        let now = Instant::now();
        while self.asked.front().is_some_and(|t| t.elapsed() > Duration::from_secs(3600)) {
            self.asked.pop_front();
        }
        let minute = self.asked.iter().filter(|t| t.elapsed() < Duration::from_secs(60)).count();
        if minute >= PER_MINUTE || self.asked.len() >= PER_HOUR {
            return self.judged(text.into(), false);
        }
        self.asked.push_back(now);
        let b = Before {
            doing: if self.session.busy().load(Ordering::SeqCst) { self.session.doing() } else { String::new() },
            last: self.last.as_ref().map(|(t, at)| (t.clone(), at.elapsed())).filter(|(_, ago)| *ago < Duration::from_secs(300)),
            others: self.others.is_some_and(|t| t.elapsed() < Duration::from_secs(30)),
        };
        let (judge, tx, text) = (self.judge.clone(), self.me.tx.clone(), text.to_string());
        self.rt.spawn(async move {
            let mine = tokio::time::timeout(Duration::from_secs(15), judge.ask(&text, &b)).await.unwrap_or(false);
            let _ = tx.send(Msg::Judged { text, mine });
        });
    }

    fn judged(&mut self, text: String, mine: bool) {
        if !self.me.is_on() {
            return;
        }
        self.say(&text, true, if mine { "mine" } else { "other" });
        if mine {
            // Another phrase may be on its way already.
            let keep = (self.phrase, std::mem::take(&mut self.sent), self.partial.take());
            self.phrase = next_id();
            self.mine(&text);
            (self.phrase, self.sent, self.partial) = keep;
        } else {
            self.others = Some(Instant::now());
        }
    }

    // --------------------------------------------------------------- the ways

    fn clip(&mut self, pcm: Vec<i16>) {
        let v = self.store.get().voice;
        let Some(line) = v.endpoint.as_deref().and_then(|id| self.store.line(id)) else {
            return self.fail("Pick the endpoint that turns speech into text in Settings, Voice.".into(), "voice");
        };
        let (tx, emit) = (self.me.tx.clone(), self.emit.clone());
        self.rt.spawn(async move {
            match line.transcribe(&v.model, wav(&pcm), &v.language).await {
                Ok(text) if !is_noise(&text) => drop(tx.send(Msg::Heard { text, done: true })),
                Ok(_) => {}
                Err(e) => {
                    let _ = tx.send(Msg::Off);
                    emit(Event::Error { message: format!("Speech to text did not work. {}", e.message), fix: "voice" });
                }
            }
        });
    }

    fn open(&mut self) -> Result<Engine, (String, &'static str)> {
        let v = self.store.get().voice;
        match v.ears {
            Ears::Live => {
                let known = v.live_endpoint.as_deref().is_some_and(|id| self.store.line(id).is_some());
                if !known || v.live_model.trim().is_empty() {
                    return Err(("Pick a live voice model in Settings, Voice.".into(), "voice"));
                }
                self.me.live.set(true);
                Ok(Engine::Live)
            }
            Ears::Endpoint => {
                let (tx, mut cut) = (self.me.tx.clone(), Cutter::default());
                let deaf = self.me.deaf.clone();
                let mic = Mic::open(self.emit.clone(), move |pcm| {
                    if deaf.load(Ordering::Relaxed) {
                        cut = Cutter::default();
                        return;
                    }
                    for clip in cut.feed(&pcm) {
                        let _ = tx.send(Msg::Clip(clip));
                    }
                })?;
                Ok(Engine::Endpoint { mic })
            }
            Ears::Windows => {
                let (rec, session) = dictation(&v.language, self.me.tx.clone()).map_err(explain)?;
                // The level meter is a second listener; speech works without it.
                let meter = Mic::open(self.emit.clone(), |_| {}).ok();
                Ok(Engine::Windows { rec, session, _mic: meter, started: Instant::now() })
            }
            Ears::Local => {
                if !ears::here() {
                    self.fetch();
                    return Ok(Engine::Waiting);
                }
                let (sound, from) = channel();
                let mic = Mic::open(self.emit.clone(), move |pcm| drop(sound.send(pcm)))?;
                let (tx, deaf, bored) = (self.me.tx.clone(), self.me.deaf.clone(), self.me.bored.clone());
                std::thread::Builder::new()
                    .name("breeze-ears".into())
                    .spawn(move || listen(from, tx, deaf, bored))
                    .map_err(|e| (e.to_string(), ""))?;
                Ok(Engine::Local { mic })
            }
        }
    }

    fn fetch(&mut self) {
        if std::mem::replace(&mut self.fetching, true) {
            return;
        }
        self.tell("fetching", 0.0, "");
        let tx = self.me.tx.clone();
        self.rt.spawn(async move {
            let (to, mut told) = (tx.clone(), 0.0);
            let end = ears::fetch(move |part| {
                if part - told >= 0.01 {
                    told = part;
                    let _ = to.send(Msg::Part(part));
                }
            })
            .await;
            let _ = tx.send(Msg::Fetched(end));
        });
    }
}

/// The ears on this PC, on their own thread: sound in, words out. Ends when
/// the microphone is closed.
fn listen(sound: Receiver<Vec<i16>>, tx: Sender<Msg>, deaf: Arc<AtomicBool>, bored: Arc<AtomicBool>) {
    let ears = match ears::Ears::load() {
        Ok(e) => e,
        Err(why) => return drop(tx.send(Msg::Ended(Some((why, "voice"))))),
    };
    let _ = tx.send(Msg::Ready);
    let heard = |text: String, done| drop(tx.send(Msg::Heard { text, done }));
    let mut cut = Cutter::close_by();
    // How much sound the last guess was made from, and how long that took.
    let (mut at, mut took) = (0, Duration::ZERO);
    let (mut zeros, mut alive) = (0, false);
    while let Ok(mut pcm) = sound.recv() {
        while let Ok(more) = sound.try_recv() {
            pcm.extend(more);
        }
        if !alive {
            // A real microphone always has some noise of its own.
            let was = zeros;
            alive = pcm.iter().any(|s| *s != 0);
            zeros += pcm.len();
            let long = RATE as usize * 8;
            if alive && was >= long || !alive && was < long && zeros >= long {
                let _ = tx.send(Msg::Silent(!alive));
            }
        }
        if deaf.load(Ordering::Relaxed) {
            cut = Cutter { floor: cut.floor, ..Cutter::close_by() };
            at = 0;
            continue;
        }
        for clip in cut.feed(&pcm) {
            // Of a long speech to somebody else only the end matters: "…, Breeze".
            let skip = if bored.swap(false, Ordering::SeqCst) { clip.len().saturating_sub(RATE as usize * 10) } else { 0 };
            heard(ears.text(&clip[skip..]), true);
            at = 0;
        }
        // A guess now and then while somebody speaks. It must not take more
        // than a quarter of the time, and a long speech is not for Breeze.
        let new = Duration::from_millis((cut.buf.len().saturating_sub(at)) as u64 * 1000 / RATE as u64);
        if !bored.load(Ordering::SeqCst) && cut.speech_ms >= 300 && cut.quiet_ms < 200 && cut.buf.len() < RATE as usize * 12 && new >= Duration::from_millis(500).max(took * 3) {
            let began = Instant::now();
            let text = ears.text(&cut.buf);
            took = began.elapsed();
            at = cut.buf.len();
            if !text.is_empty() {
                heard(text, false);
            }
        }
    }
}

/// Windows' reasons, in words that say what to do.
fn explain(e: windows::core::Error) -> (String, &'static str) {
    match e.code().0 as u32 {
        0x8004_5509 => ("Turn on “Online speech recognition” in Windows' settings to talk to Breeze, or use an endpoint for speech.".into(), "speech"),
        0x8007_0005 => ("Windows does not let Breeze use the microphone. Allow it for desktop apps.".into(), "mic"),
        0x8004_503A | 0x8004_5077 => ("Breeze found no working microphone.".into(), "mic"),
        0x8004_5077.. if e.message().contains("language") => ("Windows can't recognise speech in this language. Pick another in Settings, Voice.".into(), "settings"),
        c => (format!("Windows speech recognition did not start: {} (0x{c:08X})", e.message()), "speech"),
    }
}

/// A recognizer that is ready to start. This does not open the microphone.
fn prepare(language: &str) -> windows::core::Result<SpeechRecognizer> {
    let rec = if language.is_empty() {
        SpeechRecognizer::new()?
    } else {
        SpeechRecognizer::Create(&Language::CreateLanguage(&HSTRING::from(language))?)?
    };
    let topic = SpeechRecognitionTopicConstraint::Create(SpeechRecognitionScenario::Dictation, &HSTRING::from("dictation"))?;
    rec.Constraints()?.Append(&topic)?;
    let compiled = rec.CompileConstraintsAsync()?.join()?;
    if compiled.Status()? != SpeechRecognitionResultStatus::Success {
        return Err(windows::core::Error::new(windows::core::HRESULT(0x8004_5509u32 as i32), "dictation is not available"));
    }
    Ok(rec)
}

fn dictation(language: &str, tx: Sender<Msg>) -> windows::core::Result<(SpeechRecognizer, SpeechContinuousRecognitionSession)> {
    let rec = prepare(language)?;
    let t = tx.clone();
    rec.HypothesisGenerated(&TypedEventHandler::<SpeechRecognizer, SpeechRecognitionHypothesisGeneratedEventArgs>::new(move |_, a| {
        if let Some(a) = a.as_ref() {
            let _ = t.send(Msg::Heard { text: a.Hypothesis()?.Text()?.to_string(), done: false });
        }
        Ok(())
    }))?;
    let session = rec.ContinuousRecognitionSession()?;
    // Ten minutes of silence; the session is then started again.
    session.SetAutoStopSilenceTimeout(windows::Foundation::TimeSpan { Duration: 6_000_000_000 })?;
    let t = tx.clone();
    session.ResultGenerated(&TypedEventHandler::<SpeechContinuousRecognitionSession, SpeechContinuousRecognitionResultGeneratedEventArgs>::new(move |_, a| {
        if let Some(a) = a.as_ref() {
            let _ = t.send(Msg::Heard { text: a.Result()?.Text()?.to_string(), done: true });
        }
        Ok(())
    }))?;
    session.Completed(&TypedEventHandler::<SpeechContinuousRecognitionSession, SpeechContinuousRecognitionCompletedEventArgs>::new(move |_, a| {
        let status = a.as_ref().and_then(|a| a.Status().ok()).unwrap_or_default();
        let why = match status {
            SpeechRecognitionResultStatus::MicrophoneUnavailable => Some(("Windows can't open the microphone. Another app may be using it.".to_string(), "mic")),
            SpeechRecognitionResultStatus::NetworkFailure => Some(("Windows speech recognition needs the internet, and there is no connection.".to_string(), "")),
            SpeechRecognitionResultStatus::TopicLanguageNotSupported => Some(("Windows can't take dictation in this language. Pick another in Settings, Voice.".to_string(), "settings")),
            _ => None,
        };
        // Cancelled by `close`: nobody is waiting for this.
        if status != SpeechRecognitionResultStatus::UserCanceled {
            let _ = tx.send(Msg::Ended(why));
        }
        Ok(())
    }))?;
    session.StartAsync()?.join()?;
    Ok((rec, session))
}

/// The default microphone as 16 kHz mono.
struct Mic {
    from: Source,
    /// Windows closed it, or it was unplugged.
    lost: Arc<AtomicBool>,
}

enum Source {
    Device { _stream: cpal::Stream, id: String },
    /// For tests: a file of 16 kHz sound that grows.
    File,
}

impl Drop for Mic {
    fn drop(&mut self) {
        self.lost.store(true, Ordering::SeqCst);
    }
}

impl Mic {
    /// Reports the level about 15 times a second while there is something to
    /// hear.
    fn open(emit: Emit, mut sink: impl FnMut(Vec<i16>) + Send + 'static) -> Result<Mic, (String, &'static str)> {
        let lost = Arc::new(AtomicBool::new(false));
        let mut told = (Instant::now(), 0f32, false);
        let mut take = move |pcm: Vec<i16>| {
            let loud = (pcm.iter().map(|s| (*s as f32 / 32768.0).powi(2)).sum::<f32>() / pcm.len().max(1) as f32).sqrt();
            told.1 = told.1.max(loud);
            if told.0.elapsed() > Duration::from_millis(66) {
                let level = (told.1 * 7.0).min(1.0).sqrt();
                let some = level > 0.12;
                if some || told.2 {
                    emit(Event::Level { level: if some { level } else { 0.0 } });
                }
                told = (Instant::now(), 0.0, some);
            }
            sink(pcm);
        };
        if let Some(path) = std::env::var_os("BREEZE_SOUND_FILE") {
            let gone = lost.clone();
            std::thread::spawn(move || play(path.into(), gone, take));
            return Ok(Mic { from: Source::File, lost });
        }
        let fail = |e: cpal::Error| (format!("Breeze could not open the microphone: {e}"), "mic");
        let dev = cpal::default_host().default_input_device().ok_or(("Breeze found no microphone.".to_string(), "mic"))?;
        let conf = dev.default_input_config().map_err(fail)?;
        let (rate, ch) = (conf.sample_rate(), conf.channels() as usize);
        let format = conf.sample_format();
        let mut down = Down::new(rate);
        let mut take = move |mono: &mut dyn Iterator<Item = f32>| take(down.feed(mono));
        let gone = lost.clone();
        let bad = move |e: cpal::Error| {
            // Some sound missing is no reason to open it anew.
            if !matches!(e.kind(), cpal::ErrorKind::Xrun) {
                gone.store(true, Ordering::SeqCst);
            }
        };
        let stream = match format {
            cpal::SampleFormat::F32 => dev.build_input_stream(
                conf.into(),
                move |d: &[f32], _: &_| take(&mut d.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32)),
                bad,
                None,
            ),
            cpal::SampleFormat::I16 => dev.build_input_stream(
                conf.into(),
                move |d: &[i16], _: &_| take(&mut d.chunks(ch).map(|f| f.iter().map(|s| *s as f32 / 32768.0).sum::<f32>() / ch as f32)),
                bad,
                None,
            ),
            cpal::SampleFormat::I32 => dev.build_input_stream(
                conf.into(),
                move |d: &[i32], _: &_| take(&mut d.chunks(ch).map(|f| f.iter().map(|s| *s as f32 / 2147483648.0).sum::<f32>() / ch as f32)),
                bad,
                None,
            ),
            f => return Err((format!("This microphone's sound format ({f}) is not supported."), "mic")),
        }
        .map_err(fail)?;
        stream.play().map_err(fail)?;
        Ok(Mic { from: Source::Device { _stream: stream, id: id(&dev) }, lost })
    }

    /// It stopped, or Windows now uses another one.
    fn gone(&self) -> bool {
        let other = match &self.from {
            Source::File => false,
            Source::Device { id: mine, .. } => cpal::default_host().default_input_device().is_some_and(|d| id(&d) != *mine),
        };
        other || self.lost.load(Ordering::SeqCst)
    }
}

fn id(d: &cpal::Device) -> String {
    d.id().map(|i| i.to_string()).unwrap_or_default()
}

/// What is added to the file, at the speed of speech; silence in between.
fn play(path: PathBuf, over: Arc<AtomicBool>, mut take: impl FnMut(Vec<i16>)) {
    // What was said before is over; a third of a second keeps it from running dry.
    let len = path.metadata().map_or(0, |m| m.len() as usize) / 2 * 2;
    let (mut read, began, mut n) = (len.saturating_sub(RATE as usize * 2 / 3 / 2 * 2), Instant::now(), 0u32);
    while !over.load(Ordering::SeqCst) {
        let all = std::fs::read(&path).unwrap_or_default();
        let mut some: Vec<i16> = all[read.min(all.len())..].as_chunks::<2>().0.iter().take(RATE as usize / 10).map(|b| i16::from_le_bytes(*b)).collect();
        read += some.len() * 2;
        some.resize(RATE as usize / 10, 0);
        // The room is never quite silent.
        some.iter_mut().enumerate().for_each(|(i, s)| *s = s.saturating_add((i as i16 * 37) % 23 - 11));
        take(some);
        n += 1;
        std::thread::sleep((Duration::from_millis(100) * n).saturating_sub(began.elapsed()));
    }
}

/// Averages input samples down to 16 kHz: plenty for speech.
struct Down {
    step: f64,
    left: f64,
    sum: f32,
    n: u32,
}

impl Down {
    fn new(rate: u32) -> Down {
        let step = rate as f64 / RATE as f64;
        Down { step, left: step, sum: 0.0, n: 0 }
    }
    fn feed(&mut self, mono: &mut dyn Iterator<Item = f32>) -> Vec<i16> {
        let mut out = vec![];
        for s in mono {
            self.sum += s;
            self.n += 1;
            self.left -= 1.0;
            while self.left <= 0.0 {
                out.push(((self.sum / self.n.max(1) as f32).clamp(-1.0, 1.0) * 32767.0) as i16);
                self.left += self.step;
                if self.left > 0.0 {
                    (self.sum, self.n) = (0.0, 0);
                }
            }
        }
        out
    }
}

/// Cuts the microphone's sound into phrases at the silences.
struct Cutter {
    buf: Vec<i16>,
    /// The room's own noise, followed slowly.
    floor: f32,
    speech_ms: u32,
    quiet_ms: u32,
    frame: Vec<i16>,
    /// Anything softer is silence, whatever the room is like.
    least: f32,
    /// Silence that ends a phrase, and what is kept from before it.
    end_ms: u32,
    lead_ms: u32,
}

impl Default for Cutter {
    fn default() -> Cutter {
        Cutter { buf: vec![], floor: 0.006, speech_ms: 0, quiet_ms: 0, frame: vec![], least: 0.012, end_ms: 720, lead_ms: 300 }
    }
}

impl Cutter {
    const FRAME_MS: u32 = 30;

    /// For the ears on this PC. Noise costs nothing there, so soft voices and
    /// quiet microphones count too.
    fn close_by() -> Cutter {
        Cutter { floor: 0.002, least: 0.003, end_ms: 630, lead_ms: 500, ..Cutter::default() }
    }

    fn feed(&mut self, pcm: &[i16]) -> Vec<Vec<i16>> {
        let len = (RATE * Self::FRAME_MS / 1000) as usize;
        let mut done = vec![];
        for s in pcm {
            self.frame.push(*s);
            if self.frame.len() == len {
                let f = std::mem::take(&mut self.frame);
                done.extend(self.one(f));
            }
        }
        done
    }

    fn one(&mut self, f: Vec<i16>) -> Option<Vec<i16>> {
        let loud = (f.iter().map(|s| (*s as f32 / 32768.0).powi(2)).sum::<f32>() / f.len() as f32).sqrt();
        let voice = loud > (self.floor * 3.0).max(self.least);
        // Falls to every quiet moment and creeps up in between, so a steady
        // fan soon counts as silence and a pause between words keeps it low.
        self.floor = if loud < self.floor { self.floor * 0.7 + loud * 0.3 } else { (self.floor * 1.006).max(0.0005) };
        self.buf.extend(f);
        if voice {
            self.speech_ms += Self::FRAME_MS;
            self.quiet_ms = 0;
        } else {
            self.quiet_ms += Self::FRAME_MS;
        }
        if self.speech_ms == 0 {
            // Keep a little from before the first word.
            let keep = (RATE * self.lead_ms / 1000) as usize;
            let extra = self.buf.len().saturating_sub(keep);
            self.buf.drain(..extra);
            return None;
        }
        let long = self.buf.len() > RATE as usize * 45;
        if self.quiet_ms < self.end_ms && !long {
            return None;
        }
        let clip = std::mem::take(&mut self.buf);
        let real = self.speech_ms >= 210;
        (self.speech_ms, self.quiet_ms) = (0, 0);
        real.then_some(clip)
    }
}

/// What speech models write when there was no speech.
fn is_noise(text: &str) -> bool {
    let t = instant::squash(text);
    t.is_empty() || ["you", "thank you", "thanks for watching", "bye", "music", "silence", "blank audio"].contains(&t.as_str())
}

fn wav(pcm: &[i16]) -> Vec<u8> {
    let n = pcm.len() as u32 * 2;
    let mut w = Vec::with_capacity(44 + n as usize);
    w.extend(b"RIFF");
    w.extend((36 + n).to_le_bytes());
    w.extend(b"WAVEfmt ");
    w.extend(16u32.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(1u16.to_le_bytes());
    w.extend(RATE.to_le_bytes());
    w.extend((RATE * 2).to_le_bytes());
    w.extend(2u16.to_le_bytes());
    w.extend(16u16.to_le_bytes());
    w.extend(b"data");
    w.extend(n.to_le_bytes());
    w.extend(pcm.iter().flat_map(|s| s.to_le_bytes()));
    w
}

/// Languages Windows can take dictation in on this PC.
pub fn languages() -> Vec<(String, String)> {
    let Ok(list) = SpeechRecognizer::SupportedTopicLanguages() else { return vec![] };
    let mut out: Vec<(String, String)> = (&list)
        .into_iter()
        .filter_map(|l| Some((l.LanguageTag().ok()?.to_string(), l.DisplayName().ok()?.to_string())))
        .collect();
    out.sort_by(|a, b| a.1.cmp(&b.1));
    out
}

/// One number per process, for phrases that do not come from the microphone.
pub fn next_id() -> u64 {
    static N: AtomicU64 = AtomicU64::new(1 << 40);
    N.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(ms: u32, loud: f32) -> Vec<i16> {
        (0..RATE * ms / 1000).map(|i| ((i as f32 * 0.2).sin() * loud * 32767.0) as i16).collect()
    }

    #[test]
    fn a_steady_fan_is_not_speech() {
        let mut c = Cutter::default();
        let tone = |n: usize, a: f32| -> Vec<i16> { (0..n).map(|i| ((i as f32 * 0.3).sin() * a * 32767.0) as i16).collect() };
        // Half a minute of hum, a second of talking over it, hum again.
        let mut clips = 0;
        for _ in 0..30 {
            clips += c.feed(&tone(16_000, 0.03)).len();
        }
        assert!(clips <= 1, "the hum was sent {clips} times");
        let mut heard = c.feed(&tone(16_000, 0.35));
        for _ in 0..2 {
            heard.extend(c.feed(&tone(16_000, 0.03)));
        }
        let n = heard.first().expect("the talking was cut out").len();
        assert!(n > 16_000 && n < 48_000, "{n} samples");
    }

    /// Needs this PC's Windows settings, so it is run by hand. It does not
    /// open the microphone.
    #[test]
    #[ignore]
    fn windows_dictation_can_be_prepared() {
        let _ = freefall_windows::win::init();
        println!("languages: {:?}", languages());
        match prepare("") {
            Ok(_) => println!("dictation is ready"),
            Err(e) => println!("not ready: {:?}", explain(e)),
        }
    }

    #[test]
    fn a_phrase_ends_at_the_silence() {
        let mut c = Cutter::default();
        assert!(c.feed(&tone(2000, 0.002)).is_empty());
        assert!(c.feed(&tone(900, 0.2)).is_empty());
        // A short breath is not the end.
        assert!(c.feed(&tone(400, 0.002)).is_empty());
        assert!(c.feed(&tone(600, 0.2)).is_empty());
        let clip = c.feed(&tone(800, 0.002)).pop().expect("a phrase");
        let ms = clip.len() as u32 * 1000 / RATE;
        assert!((2500..=3100).contains(&ms), "{ms}");
        // A click of the desk is not a phrase.
        assert!(c.feed(&tone(60, 0.5)).is_empty());
        assert!(c.feed(&tone(1500, 0.002)).is_empty());
    }

    #[test]
    fn sound_is_brought_to_16_khz() {
        for rate in [8_000, 16_000, 44_100, 48_000, 96_000] {
            let mut d = Down::new(rate);
            let n = d.feed(&mut (0..rate).map(|_| 0.5)).len() as i64;
            assert!((n - RATE as i64).abs() <= 2, "{rate}: {n}");
        }
        let w = wav(&[1, 2, 3]);
        assert_eq!((w.len(), &w[..4], &w[8..12]), (50, &b"RIFF"[..], &b"WAVE"[..]));
    }
}
