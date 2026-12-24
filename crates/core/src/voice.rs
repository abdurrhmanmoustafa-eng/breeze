//! Listening. Two ways to turn speech into text: Windows' own dictation, or
//! an endpoint's `/audio/transcriptions`. The third way is a live voice model
//! that talks back; `live` runs it. Sound is only read while the
//! microphone is on in the bar, and is never written to disk.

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
use crate::event::{Emit, Event};
use crate::instant;
use crate::live::Live;
use crate::session::{Said, Session};
use crate::store::Store;

/// Speech that has not changed for this long is acted on before Windows says
/// the sentence is over.
const EARLY: Duration = Duration::from_millis(550);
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
}

#[derive(Clone)]
pub struct Voice {
    tx: Sender<Msg>,
    on: Arc<AtomicBool>,
    /// Breeze is reading a reply aloud: don't listen to itself.
    deaf: Arc<AtomicBool>,
    pub live: Live,
}

impl Voice {
    pub fn start(store: Arc<Store>, session: Session, emit: Emit, rt: tokio::runtime::Handle) -> Voice {
        let (tx, rx) = channel();
        let over = tx.clone();
        let ended = Arc::new(move |why: String, fix| drop(over.send(Msg::Ended(Some((why, fix))))));
        let live = Live::start(store.clone(), session.clone(), emit.clone(), ended, &rt);
        let v = Voice { tx: tx.clone(), on: Arc::default(), deaf: Arc::default(), live };
        let me = v.clone();
        let _ = std::thread::Builder::new().name("breeze-voice".into()).spawn(move || {
            let _ = freefall_windows::win::init();
            Ear { store, session, emit, rt, me, phrase: 0, sent: String::new(), partial: None, engine: Engine::Off }.run(rx)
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
}

enum Engine {
    Off,
    Windows { rec: SpeechRecognizer, session: SpeechContinuousRecognitionSession, _mic: Option<cpal::Stream>, started: Instant },
    Endpoint { _mic: cpal::Stream },
    /// The bar has the microphone.
    Live,
}

struct Ear {
    store: Arc<Store>,
    session: Session,
    emit: Emit,
    rt: tokio::runtime::Handle,
    me: Voice,
    phrase: u64,
    /// What was already passed on of the current phrase.
    sent: String,
    partial: Option<(String, Instant)>,
    engine: Engine,
}

impl Ear {
    fn run(&mut self, rx: Receiver<Msg>) {
        loop {
            let msg = match &self.partial {
                None => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
                Some((_, at)) => rx.recv_timeout(EARLY.saturating_sub(at.elapsed())),
            };
            match msg {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    if let Some((text, _)) = self.partial.take() {
                        // Two words may be the start of anything.
                        if text.split_whitespace().count() >= 3 {
                            self.pass(&text);
                        }
                    }
                }
                Ok(Msg::On) => {
                    if !self.me.is_on() {
                        match self.open() {
                            Ok(e) => {
                                self.engine = e;
                                self.me.on.store(true, Ordering::SeqCst);
                                (self.emit)(Event::Mic { on: true });
                            }
                            Err((message, fix)) => self.fail(message, fix),
                        }
                    }
                }
                Ok(Msg::Off) => self.close(),
                Ok(Msg::Heard { text, done }) => self.heard(text.trim(), done),
                Ok(Msg::Clip(pcm)) => self.clip(pcm),
                Ok(Msg::Ended(why)) => self.ended(why),
            }
        }
    }

    fn fail(&mut self, message: String, fix: &'static str) {
        self.close();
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
        if self.me.on.swap(false, Ordering::SeqCst) {
            (self.emit)(Event::Mic { on: false });
        }
    }

    /// Windows ends a dictation after a long silence: start the next one.
    fn ended(&mut self, why: Option<(String, &'static str)>) {
        if let (Engine::Live, Some((message, fix))) = (&self.engine, &why) {
            let message = if message.is_empty() { "The live voice connection broke." } else { message };
            return self.fail(message.to_string(), fix);
        }
        let Engine::Windows { started, .. } = &self.engine else { return };
        if let Some((message, fix)) = why {
            return self.fail(message, fix);
        }
        if started.elapsed() < Duration::from_secs(1) {
            return self.fail("Windows speech recognition keeps stopping. Check the microphone in Windows' sound settings.".into(), "mic");
        }
        self.engine = Engine::Off;
        match self.open() {
            Ok(e) => self.engine = e,
            Err((message, fix)) => self.fail(message, fix),
        }
    }

    fn heard(&mut self, text: &str, done: bool) {
        if !self.me.is_on() || text.is_empty() || self.me.deaf.load(Ordering::SeqCst) {
            return;
        }
        (self.emit)(Event::Heard { text: text.into(), done });
        // Stop must not wait for the end of the sentence.
        if instant::is_stop(text) && self.session.busy().load(Ordering::SeqCst) {
            self.session.stop();
            self.partial = None;
            self.phrase += 1;
            self.sent.clear();
            return;
        }
        if done {
            self.partial = None;
            self.pass(text);
            self.phrase += 1;
            self.sent.clear();
        } else if self.partial.as_ref().is_none_or(|(t, _)| t != text) {
            self.partial = Some((text.into(), Instant::now()));
        }
    }

    fn pass(&mut self, text: &str) {
        let same = instant::squash(text);
        if same.is_empty() || same == self.sent {
            return;
        }
        self.sent = same;
        self.session.say(Said { text: text.into(), spoken: true, phrase: Some(self.phrase) });
    }

    fn clip(&mut self, pcm: Vec<i16>) {
        let v = self.store.get().voice;
        let Some(line) = v.endpoint.as_deref().and_then(|id| self.store.line(id)) else {
            return self.fail("Pick the endpoint that turns speech into text in Settings, Voice.".into(), "settings");
        };
        let (tx, emit) = (self.me.tx.clone(), self.emit.clone());
        self.rt.spawn(async move {
            match line.transcribe(&v.model, wav(&pcm), &v.language).await {
                Ok(text) if !is_noise(&text) => drop(tx.send(Msg::Heard { text, done: true })),
                Ok(_) => {}
                Err(e) => {
                    let _ = tx.send(Msg::Off);
                    emit(Event::Error { message: format!("Speech to text did not work. {}", e.message), fix: "settings" });
                }
            }
        });
    }

    fn open(&self) -> Result<Engine, (String, &'static str)> {
        let v = self.store.get().voice;
        if v.ears == Ears::Live {
            let known = v.live_endpoint.as_deref().is_some_and(|id| self.store.line(id).is_some());
            if !known || v.live_model.trim().is_empty() {
                return Err(("Pick a live voice model in Settings, Voice.".into(), "voice"));
            }
            self.me.live.set(true);
            return Ok(Engine::Live);
        }
        if v.ears == Ears::Endpoint {
            let (tx, mut cut) = (self.me.tx.clone(), Cutter::default());
            let deaf = self.me.deaf.clone();
            let mic = mic(self.emit.clone(), move |pcm| {
                if deaf.load(Ordering::Relaxed) {
                    cut = Cutter::default();
                } else if let Some(clip) = cut.feed(pcm) {
                    let _ = tx.send(Msg::Clip(clip));
                }
            })?;
            return Ok(Engine::Endpoint { _mic: mic });
        }
        let (rec, session) = dictation(&v.language, self.me.tx.clone()).map_err(explain)?;
        // The level meter is a second listener; speech works without it.
        let meter = mic(self.emit.clone(), |_| {}).ok();
        Ok(Engine::Windows { rec, session, _mic: meter, started: Instant::now() })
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

/// The default microphone as 16 kHz mono. Reports the level about 15 times a
/// second.
fn mic(emit: Emit, mut sink: impl FnMut(&[i16]) + Send + 'static) -> Result<cpal::Stream, (String, &'static str)> {
    let fail = |e: cpal::Error| (format!("Breeze could not open the microphone: {e}"), "mic");
    let dev = cpal::default_host().default_input_device().ok_or(("Breeze found no microphone.".to_string(), "mic"))?;
    let conf = dev.default_input_config().map_err(fail)?;
    let (rate, ch) = (conf.sample_rate(), conf.channels() as usize);
    let format = conf.sample_format();
    let told = Arc::new(Mutex::new((Instant::now(), 0f32)));
    let mut down = Down::new(rate);
    let mut take = move |mono: &mut dyn Iterator<Item = f32>| {
        let pcm = down.feed(mono);
        let loud = (pcm.iter().map(|s| (*s as f32 / 32768.0).powi(2)).sum::<f32>() / pcm.len().max(1) as f32).sqrt();
        if let Ok(mut t) = told.try_lock() {
            t.1 = t.1.max(loud);
            if t.0.elapsed() > Duration::from_millis(66) {
                emit(Event::Level { level: (t.1 * 7.0).min(1.0).sqrt() });
                *t = (Instant::now(), 0.0);
            }
        }
        sink(&pcm);
    };
    let bad = |_: cpal::Error| {};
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
    Ok(stream)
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
}

impl Default for Cutter {
    fn default() -> Cutter {
        Cutter { buf: vec![], floor: 0.006, speech_ms: 0, quiet_ms: 0, frame: vec![] }
    }
}

impl Cutter {
    const FRAME_MS: u32 = 30;
    const END_MS: u32 = 720;

    fn feed(&mut self, pcm: &[i16]) -> Option<Vec<i16>> {
        let len = (RATE * Self::FRAME_MS / 1000) as usize;
        let mut done = None;
        for s in pcm {
            self.frame.push(*s);
            if self.frame.len() == len {
                let f = std::mem::take(&mut self.frame);
                done = self.one(f).or(done);
            }
        }
        done
    }

    fn one(&mut self, f: Vec<i16>) -> Option<Vec<i16>> {
        let loud = (f.iter().map(|s| (*s as f32 / 32768.0).powi(2)).sum::<f32>() / f.len() as f32).sqrt();
        let voice = loud > (self.floor * 3.0).max(0.012);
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
            let keep = RATE as usize * 3 / 10;
            let extra = self.buf.len().saturating_sub(keep);
            self.buf.drain(..extra);
            return None;
        }
        let long = self.buf.len() > RATE as usize * 45;
        if self.quiet_ms < Self::END_MS && !long {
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
            clips += c.feed(&tone(16_000, 0.03)).is_some() as u32;
        }
        assert!(clips <= 1, "the hum was sent {clips} times");
        let mut heard = c.feed(&tone(16_000, 0.35));
        for _ in 0..2 {
            heard = heard.or(c.feed(&tone(16_000, 0.03)));
        }
        let n = heard.expect("the talking was cut out").len();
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
        assert!(c.feed(&tone(2000, 0.002)).is_none());
        assert!(c.feed(&tone(900, 0.2)).is_none());
        // A short breath is not the end.
        assert!(c.feed(&tone(400, 0.002)).is_none());
        assert!(c.feed(&tone(600, 0.2)).is_none());
        let clip = c.feed(&tone(800, 0.002)).expect("a phrase");
        let ms = clip.len() as u32 * 1000 / RATE;
        assert!((2500..=3100).contains(&ms), "{ms}");
        // A click of the desk is not a phrase.
        assert!(c.feed(&tone(60, 0.5)).is_none());
        assert!(c.feed(&tone(1500, 0.002)).is_none());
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
