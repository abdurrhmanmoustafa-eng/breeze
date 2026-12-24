//! The whole loop against a scripted endpoint and a pretend screen: nothing
//! on the real desktop is looked at or touched.

mod common;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use breeze_core::body::{Act, Body, Controls, Front, Job, Look};
use breeze_core::config::{Api, Config, Endpoint, Model, Pick};
use breeze_core::event::{Emit, Event, Phase};
use breeze_core::eyes::Shot;
use breeze_core::session::{Said, Session};
use breeze_core::store::Store;
use breeze_core::watch::Sign;
use common::{Mock, Seen, Speaks, serve};
use freefall_client_core::protocol::AxElement;

type Log<T> = Arc<Mutex<Vec<T>>>;

struct Rig {
    session: Session,
    store: Arc<Store>,
    acts: Log<String>,
    events: Log<Event>,
    mock: Mock,
}

fn control(role: &str, name: &str, y: i64) -> AxElement {
    AxElement { role: role.into(), title: Some(name.into()), x: 100, y, w: 80, h: 20, ..Default::default() }
}

fn look() -> Look {
    Look {
        shot: Shot { jpeg: vec![0xff, 0xd8, 0xff, 0xe0], width: 1000, height: 500, region: [0.0, 0.0, 2000.0, 1000.0] },
        display: 1,
        displays: 1,
        front: Front { app: "chrome".into(), title: "Inbox - Mail".into(), ..Default::default() },
        pointer: None,
        controls: Some(Controls {
            items: vec![control("button", "Send", 100), control("field", "Message", 200), control("password", "Password", 300), control("button", "Reply", 400)],
            password_focused: false,
        }),
    }
}

fn describe(a: &Act) -> String {
    match a {
        Act::Click { x, y, count, .. } => format!("click {x} {y} x{count}"),
        Act::Type { text } => format!("type {text}"),
        Act::Press { keys } => format!("press {}", keys.join("+")),
        Act::Control { el, focus, .. } => format!("control {} {focus}", el.title.clone().unwrap_or_default()),
        Act::Open { name } => format!("open {name}"),
        other => format!("{other:?}"),
    }
}

/// `slow`: how long each action takes; it ends early when halted.
async fn rig(speaks: Speaks, slow: u64, answer: impl Fn(usize, &Seen) -> String + Send + Sync + 'static) -> Rig {
    static DIR: OnceLock<()> = OnceLock::new();
    DIR.get_or_init(|| {
        let d = std::env::temp_dir().join(format!("breeze-test-{}", std::process::id()));
        // SAFETY: set once, before any other thread of this test reads it.
        unsafe {
            std::env::set_var("BREEZE_DATA_DIR", d);
            std::env::set_var("BREEZE_KEY_SPACE", "BreezeTest");
        }
    });
    let mock = serve(speaks, &["reasoning_effort"], answer).await;
    let model = if speaks == Speaks::Anthropic { "claude-fable-5-2" } else { "gpt-6.3-astra" };
    let store = Arc::new(Store::with(Config {
        endpoints: vec![Endpoint {
            id: "none".into(),
            name: "Mock".into(),
            base_url: mock.url.clone(),
            models: vec![Model { id: model.into(), ..Default::default() }],
            ..Default::default()
        }],
        pick: Some(Pick { endpoint: "none".into(), model: model.into() }),
        ..Default::default()
    }));
    let (acts, events): (Log<String>, Log<Event>) = Default::default();
    let log = acts.clone();
    let halt: Arc<OnceLock<Arc<std::sync::atomic::AtomicBool>>> = Arc::default();
    let stop = halt.clone();
    let body = Body::fake(move |job| match job {
        Job::Look { reply, .. } => drop(reply.send(Ok(look()))),
        Job::Zoom { reply, .. } => drop(reply.send(Ok(look().shot))),
        Job::NameAt { at, reply } => {
            let name = match at {
                Some((_, y)) if (200.0..240.0).contains(&y) => Some(("button".to_string(), "Send".to_string())),
                _ => None,
            };
            drop(reply.send(name));
        }
        Job::Act { act, reply, .. } => {
            let end = Instant::now() + Duration::from_millis(slow);
            while Instant::now() < end {
                if stop.get().unwrap().load(std::sync::atomic::Ordering::SeqCst) {
                    log.lock().unwrap().push(format!("cut {}", describe(&act)));
                    drop(reply.send(Err("interrupted".into())));
                    return;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
            log.lock().unwrap().push(describe(&act));
            drop(reply.send(Ok("ok".into())));
        }
        Job::Rest => {}
    });
    let _ = halt.set(body.halt.clone());
    let sink = events.clone();
    let emit: Emit = Arc::new(move |e| sink.lock().unwrap().push(e));
    let session = Session::start(store.clone(), body, emit);
    Rig { session, store, acts, events, mock }
}

impl Rig {
    fn say(&self, text: &str) {
        self.session.say(Said { text: text.into(), spoken: false, phrase: None });
    }
    async fn until(&self, what: &str, mut f: impl FnMut(&[Event]) -> bool) {
        let end = Instant::now() + Duration::from_secs(8);
        while !f(&self.events.lock().unwrap()) {
            assert!(Instant::now() < end, "never saw {what}; events: {:?}; acts: {:?}", self.events.lock().unwrap(), self.acts());
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
    async fn idle(&self) {
        self.until("idle", |e| matches!(e.iter().rfind(|e| !matches!(e, Event::Cost { .. })), Some(Event::Phase { phase: Phase::Idle, .. }))).await;
    }
    fn acts(&self) -> Vec<String> {
        self.acts.lock().unwrap().clone()
    }
    fn said(&self) -> Vec<String> {
        self.events.lock().unwrap().iter().filter_map(|e| if let Event::Say { text } = e { Some(text.clone()) } else { None }).collect()
    }
    fn asked(&self, n: usize) -> String {
        self.mock.seen.lock().unwrap()[n].text()
    }
    fn calls(&self) -> usize {
        self.mock.seen.lock().unwrap().len()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_task_runs_in_every_api_format() {
    for speaks in [Speaks::Chat, Speaks::Responses, Speaks::Anthropic] {
        let r = rig(speaks, 0, |n, _| match n {
            0 => "title \"Write a note\"\nclick 10 20\ntype #2 \"hello\"\n".into(),
            _ => "done \"All set.\"".into(),
        })
        .await;
        r.say("write hello in the message box");
        r.idle().await;
        assert_eq!(r.acts(), ["click 21 41 x1", "control Message true", "type hello"], "{speaks:?}");
        assert_eq!(r.said(), ["All set."]);
        assert_eq!(r.mock.seen.lock().unwrap()[0].pictures(), 1);
        // The format and the refused setting are remembered for next time.
        let m = r.store.get().endpoints[0].models[0].clone();
        let want = match speaks {
            Speaks::Chat => Api::Chat,
            Speaks::Responses => Api::Responses,
            Speaks::Anthropic => Api::Anthropic,
        };
        assert_eq!((m.api, m.no_effort), (Some(want), speaks == Speaks::Chat));
        let second = r.asked(1);
        assert!(second.contains("Request: write hello") && second.contains("click 10 20"), "{second}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn lines_run_while_the_answer_is_still_coming() {
    let r = rig(Speaks::Chat, 0, |n, _| if n == 0 { "click 1 1\n||||||click 2 2\n".into() } else { "done \"\"".into() }).await;
    r.say("do the two clicks now");
    let start = Instant::now();
    while r.acts().is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
        assert!(start.elapsed() < Duration::from_millis(850), "the first click waited for the whole answer");
    }
    r.idle().await;
    assert_eq!(r.acts().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_waits_for_a_yes_and_a_no_is_final() {
    let script = |n: usize, _: &Seen| match n {
        0 => "press #1\n".to_string(),
        _ => "done \"ok\"".into(),
    };
    for (yes, want) in [(true, vec!["control Send false"]), (false, vec![])] {
        let r = rig(Speaks::Chat, 0, script).await;
        r.say("send the mail");
        r.until("the question", |e| e.iter().any(|e| matches!(e, Event::Confirm { .. }))).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(r.acts().is_empty(), "it acted before the answer");
        r.session.answer(1, yes);
        r.idle().await;
        assert_eq!(r.acts(), want);
        if !yes {
            assert!(r.asked(1).contains("the user said NO"));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_click_by_position_on_send_asks_too_and_other_words_are_no_yes() {
    let r = rig(Speaks::Chat, 0, |n, _| if n == 0 { "click 110 110\n".into() } else { "done \"ok\"".into() }).await;
    r.say("answer the mail");
    r.until("the question", |e| e.iter().any(|e| matches!(e, Event::Confirm { .. }))).await;
    r.say("wait, make it shorter");
    r.idle().await;
    assert!(r.acts().is_empty());
    assert!(r.asked(1).contains("Then the user said: wait, make it shorter"));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_models_own_question_covers_the_same_step_once() {
    let r = rig(Speaks::Chat, 0, |n, _| match n {
        0 => "confirm \"Send this mail to Sam?\"\npress #1\n".into(),
        1 => "press #1\npress #1\n".into(),
        _ => "done \"ok\"".into(),
    })
    .await;
    r.say("send the mail");
    r.until("the question", |e| e.iter().any(|e| matches!(e, Event::Confirm { .. }))).await;
    r.say("yes");
    // The second Send is a new one and asks again.
    r.until("the second question", |e| e.iter().filter(|e| matches!(e, Event::Confirm { .. })).count() == 2).await;
    assert_eq!(r.acts(), ["control Send false"]);
    r.session.stop();
    r.idle().await;
    assert_eq!(r.acts().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_password_field_is_never_typed_into() {
    let r = rig(Speaks::Chat, 0, |n, _| if n == 0 { "type #3 \"hunter2\"\nclick 5 5\n".into() } else { "ask \"Please type your password.\"".into() }).await;
    r.say("log me in");
    r.until("the request", |e| e.iter().any(|e| matches!(e, Event::Question { .. }))).await;
    assert!(r.acts().is_empty());
    assert!(r.asked(1).contains("password field"));
    r.session.stop();
    r.idle().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_cuts_an_action_short_and_nothing_follows() {
    let r = rig(Speaks::Chat, 600, |_, _| "click 1 1\nclick 2 2\nclick 3 3\n".into()).await;
    r.say("click around please now");
    r.until("work", |e| e.iter().any(|e| matches!(e, Event::Phase { phase: Phase::Working, .. }))).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    let t = Instant::now();
    r.session.sign(Sign::Stop);
    r.idle().await;
    assert!(t.elapsed() < Duration::from_millis(120), "{:?}", t.elapsed());
    assert_eq!(r.acts(), ["cut click 3 3 x1"]);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!((r.acts().len(), r.calls()), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn every_step_is_counted_also_the_last_and_a_stopped_one() {
    // The count comes 300 ms after the word that ends the task.
    let r = rig(Speaks::Responses, 0, |_, _| "done \"ok\"\n||".into()).await;
    r.say("do a small thing please");
    r.idle().await;
    let used = || r.store.meter().month().pop().map(|(_, u)| (u.requests, u.input, u.output)).unwrap_or_default();
    r.until("the count", |_| used().0 == 1).await;
    assert_eq!(used(), (1, 3, 4));
    assert!(r.events.lock().unwrap().iter().any(|e| matches!(e, Event::Cost { cost } if cost.today > 0.0)));
    // Cut off, there is no count: an estimate is better than nothing.
    let r = rig(Speaks::Responses, 0, |_, _| format!("say \"On it, one moment\"\n{}done \"ok\"", "|".repeat(20))).await;
    r.say("do a small thing please");
    r.until("the start", |e| e.iter().any(|e| matches!(e, Event::Say { .. }))).await;
    r.session.sign(Sign::Stop);
    r.idle().await;
    let used = || r.store.meter().month().pop().map(|(_, u)| (u.requests, u.input, u.output)).unwrap_or_default();
    r.until("the estimate", |_| used().0 == 1).await;
    assert!(used().1 > 1600 && used().2 > 2, "{:?}", used());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_users_hands_come_first() {
    let r = rig(Speaks::Chat, 300, |n, _| if n == 0 { "click 1 1\nclick 2 2\n".into() } else { "click 7 7\ndone \"ok\"".into() }).await;
    r.say("click around please now");
    r.until("work", |e| e.iter().any(|e| matches!(e, Event::Phase { phase: Phase::Working, .. }))).await;
    r.session.sign(Sign::Touched);
    r.until("the pause", |e| e.iter().any(|e| matches!(e, Event::Phase { phase: Phase::Paused, .. }))).await;
    let t = Instant::now();
    r.idle().await;
    assert!(t.elapsed() > Duration::from_millis(1000), "it did not wait for quiet");
    assert_eq!(r.acts(), ["cut click 3 3 x1", "click 15 15 x1"]);
    assert!(r.asked(1).contains("the user just used the mouse"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_wish_steers_the_running_task() {
    let r = rig(Speaks::Chat, 0, |n, _| if n == 0 { "say \"On it\"\n||||||||||||click 9 9\n".into() } else { "done \"Blue it is\"".into() }).await;
    r.say("paint it red now please");
    r.until("the start", |e| e.iter().any(|e| matches!(e, Event::Say { .. }))).await;
    r.say("no, blue");
    r.idle().await;
    assert!(r.acts().is_empty(), "the old plan went on");
    assert!(r.asked(1).contains("Then the user said: no, blue"));
    // A follow-up knows what came before.
    r.say("and make it bigger");
    r.until("the third call", |_| r.calls() == 3).await;
    r.idle().await;
    let t = r.asked(2);
    assert!(t.contains("User: paint it red") && t.contains("Breeze (done): Blue it is"), "{t}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_sentence_replaces_its_half() {
    let r = rig(Speaks::Chat, 0, |n, _| if n == 0 { "||||||click 1 1\n".into() } else { "done \"ok\"".into() }).await;
    let part = |t: &str| Said { text: t.into(), spoken: true, phrase: Some(4) };
    r.session.say(part("find a hotel in"));
    r.until("the call", |_| r.calls() == 1).await;
    r.session.say(part("find a hotel in Lisbon for May"));
    r.idle().await;
    let t = r.asked(1);
    assert!(t.contains("Request (spoken): find a hotel in Lisbon for May") && !t.contains("Then the user"), "{t}");
    assert!(r.acts().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn drawings_stay_until_breeze_acts_unless_kept() {
    let r = rig(Speaks::Chat, 0, |n, _| match n {
        0 => "say \"Here\"\nbox #1 \"Send\" @a\nstroke 1 1 5 5 9 1 @b keep\nfollow\n".into(),
        1 => "click 5 5\n".into(),
        _ => "done \"\"".into(),
    })
    .await;
    r.say("show me how to send this");
    r.until("both drawings", |e| e.iter().filter(|e| matches!(e, Event::Draw { .. })).count() == 2).await;
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(r.calls(), 1, "it did not wait for the user");
    r.session.sign(Sign::Touched);
    r.idle().await;
    let e = r.events.lock().unwrap();
    let erased: Vec<_> = e.iter().filter_map(|e| if let Event::Erase { id } = e { Some(id.as_str()) } else { None }).collect();
    assert_eq!(erased, ["a"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn speech_for_someone_else_is_left_alone() {
    let r = rig(Speaks::Chat, 0, |_, _| "ignore".into()).await;
    r.session.say(Said { text: "did you feed the cat".into(), spoken: true, phrase: None });
    r.until("the call", |_| r.calls() == 1).await;
    r.idle().await;
    assert!(r.acts().is_empty() && r.said().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn trouble_is_retried_and_then_explained() {
    let r = rig(Speaks::Chat, 0, |n, _| if n == 0 { "HTTP 529 Overloaded".into() } else { "done \"Back\"".into() }).await;
    r.say("say something to me now");
    r.idle().await;
    assert_eq!(r.said(), ["Back"]);
    let r = rig(Speaks::Chat, 0, |_, _| "HTTP 401 Unauthorized".into()).await;
    r.say("say something to me now");
    r.idle().await;
    assert_eq!(r.calls(), 1);
    let e = r.events.lock().unwrap();
    assert!(e.iter().any(|e| matches!(e, Event::Error { message, fix: "settings" } if message.contains("refused the key"))));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plain_open_needs_no_model() {
    let r = rig(Speaks::Chat, 0, |_, _| "done \"\"".into()).await;
    r.say("open Paint");
    r.idle().await;
    assert_eq!((r.acts(), r.calls()), (vec!["open Paint".to_string()], 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_test_button_and_model_list_work() {
    let r = rig(Speaks::Chat, 0, |_, _| "click 1088 141\nclick 203 566\nclick 742 402".into()).await;
    let line = r.store.line("none").unwrap();
    let ids: Vec<String> = line.models().await.unwrap().into_iter().map(|m| m.id).collect();
    assert_eq!(ids, ["claude-fable-5-2", "gpt-6.3-astra", "text-embedding-9"]);
    let mut learned = Default::default();
    let m = Model { id: "gpt-6.3-astra".into(), ..Default::default() };
    let rep = breeze_core::llm::probe::run(&line, &m, vec![0xff, 0xd8, 0xff, 0xe0], &mut learned).await;
    assert!(rep.ok && rep.vision == Some(true), "{rep:?}");
}

#[tokio::test]
async fn speech_goes_to_the_endpoint_as_a_sound_file() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let e = Endpoint { id: "ears".into(), name: "Ears".into(), base_url: format!("http://{}", l.local_addr().unwrap()), ..Default::default() };
    let server = tokio::spawn(async move {
        let (mut s, _) = l.accept().await.unwrap();
        let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
        // The multipart body ends with its boundary and two dashes.
        while !got.ends_with(b"--\r\n") {
            let n = s.read(&mut buf).await.unwrap();
            assert!(n > 0, "the request ended early");
            got.extend(&buf[..n]);
        }
        let body = r#"{"text":" Open the calendar. "}"#;
        s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        String::from_utf8_lossy(&got).to_string()
    });
    let line = breeze_core::llm::Line { client: breeze_core::llm::client(), endpoint: e, key: Some("test-key".into()) };
    let text = line.transcribe("whisper-1", b"RIFF-the-sound".to_vec(), "en-US").await.unwrap();
    assert_eq!(text, "Open the calendar.");
    let sent = server.await.unwrap();
    assert!(sent.starts_with("POST /v1/audio/transcriptions "), "{sent}");
    for part in ["Bearer test-key", "RIFF-the-sound", "filename=\"speech.wav\"", "whisper-1", "name=\"language\"\r\n\r\nen\r\n"] {
        assert!(sent.contains(part), "no {part:?} in {sent}");
    }
}
