//! The whole engine on the real desktop, against a small test window of its
//! own and a scripted endpoint on this PC. Run by hand:
//!
//!     cargo run -p breeze-core --example drive -- path\to\freefall-fixture.exe
//!
//! It types a name and presses a button in the test window, checks that the
//! password field is refused, that Stop works, and that typing goes nowhere
//! else. Keep your hands off the mouse for about ten seconds.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use breeze_core::body::{self, Body};
use breeze_core::config::{Config, Endpoint, Model, Pick};
use breeze_core::event::{Emit, Event, Phase};
use breeze_core::session::{Said, Session};
use breeze_core::store::Store;

#[path = "../tests/common/mod.rs"]
mod common;
use common::{Seen, Speaks, serve};

/// `#4 field "Name" @12,34` -> 4.
fn number(s: &str, role: &str, name: &str) -> Option<String> {
    let l = s.lines().find(|l| l.starts_with('#') && l.contains(&format!(" {role} \"{name}")))?;
    Some(l[1..].split(' ').next()?.to_string())
}

fn script(n: usize, seen: &Seen) -> String {
    let t = seen.text();
    let find = |role: &str, name: &str| number(&t, role, name).unwrap_or_else(|| panic!("no {role} \"{name}\" in:\n{t}"));
    match n {
        0 => format!("title \"Fill the form\"\nbox #{} \"Name\"\ntype #{} \"Breeze Ünï\"\n", find("field", "Name"), find("field", "Name")),
        1 => {
            assert!(t.contains("Breeze Ünï"), "the typed name is not on screen:\n{t}");
            format!("press #{}\n", find("button", "Press me"))
        }
        // Its name is held back on purpose, so it is found by its role.
        2 => format!("type #{} \"nope\"\n", find("password", "")),
        3 => {
            assert!(t.contains("password field"), "typing a password was not refused:\n{t}");
            assert!(!t.contains("fixture-secret"), "the password was sent");
            "say \"The form is filled in.\"\ndone \"\"".into()
        }
        // Never a click or a key here: this must be harmless anywhere.
        _ => "wait 5000\n".into(),
    }
}

#[tokio::main]
async fn main() {
    let dir = std::env::temp_dir().join(format!("breeze-drive-{}", std::process::id()));
    // SAFETY: nothing else runs yet.
    unsafe {
        std::env::set_var("BREEZE_DATA_DIR", &dir);
        std::env::set_var("BREEZE_KEY_SPACE", "BreezeTest");
    }
    let exe = std::env::args().nth(1).expect("the path of freefall-fixture.exe");
    let mut child = Command::new(exe).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().expect("the test window starts");
    let pid = child.id();
    // The first failure ends the run and the test window, so a script that
    // went wrong can't go on acting on the desktop.
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        usual(info);
        let _ = Command::new("taskkill").args(["/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).status();
        std::process::exit(1);
    }));
    let (tx, lines) = mpsc::channel();
    let out = BufReader::new(child.stdout.take().unwrap());
    std::thread::spawn(move || out.lines().map_while(Result::ok).for_each(|l| drop(tx.send(l))));
    let ready = lines.recv_timeout(Duration::from_secs(10)).expect("the test window is ready");
    println!("{ready}");
    std::thread::sleep(Duration::from_millis(400));
    // Give it the focus, and go no further if it did not get it.
    let hwnd = freefall_windows::win::probe::windows().into_iter().find(|(_, w)| w.owner.pid == pid).expect("its window").0;
    breeze_core::opener::focus(hwnd);
    let f = body::front(std::process::id());
    assert_eq!(f.hwnd, hwnd, "another window is in front ({}): nothing was typed", f.app);

    let mock = serve(Speaks::Anthropic, &[], script).await;
    let store = Arc::new(Store::with(Config {
        endpoints: vec![Endpoint { id: "drive".into(), name: "Script".into(), base_url: mock.url.clone(), models: vec![Model { id: "claude-fable-5-2".into(), ..Default::default() }], ..Default::default() }],
        pick: Some(Pick { endpoint: "drive".into(), model: "claude-fable-5-2".into() }),
        ..Default::default()
    }));
    let events: Arc<Mutex<Vec<(Instant, Event)>>> = Arc::default();
    let sink = events.clone();
    let emit: Emit = Arc::new(move |e| sink.lock().unwrap().push((Instant::now(), e)));
    let body = Body::start(emit.clone()).unwrap();
    let session = Session::start(store, body, emit);
    let hands = session.clone();
    breeze_core::watch::start(session.busy(), move |s| hands.sign(s)).unwrap();
    let start = Instant::now();
    let idle = async |after: usize| {
        let end = Instant::now() + Duration::from_secs(25);
        loop {
            {
                let e = events.lock().unwrap();
                if e.len() > after && e[after..].iter().any(|(_, e)| matches!(e, Event::Phase { phase: Phase::Idle, .. })) {
                    return true;
                }
            }
            if Instant::now() > end {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    session.say(Said { text: "fill in the form for me please".into(), spoken: false, phrase: None });
    let finished = idle(0).await;
    for (t, e) in events.lock().unwrap().iter() {
        println!("{:>6} ms  {}", t.duration_since(start).as_millis(), serde_json::to_string(e).unwrap());
    }
    assert!(finished, "the task did not finish");
    let pressed = lines.recv_timeout(Duration::from_secs(2)).expect("the button was pressed");
    assert_eq!(pressed, "pressed name=Breeze Ünï");
    let n = events.lock().unwrap().len();
    session.say(Said { text: "now wait a while please".into(), spoken: false, phrase: None });
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let t = Instant::now();
    session.stop();
    assert!(idle(n).await && t.elapsed() < Duration::from_millis(300), "Stop took {:?}", t.elapsed());
    println!("stopped in {} ms", t.elapsed().as_millis());
    let _ = child.kill();
    println!("PROVED");
}
