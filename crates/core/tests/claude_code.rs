//! Breeze and a stand-in for the Claude Code program: what it is started with,
//! what comes back, and that the next one is ready before it is needed.

use std::path::Path;

use breeze_core::config::{Api, Config, Endpoint, Thinking};
use breeze_core::llm::claude_code::{self, Found, Login};
use breeze_core::llm::{Ask, Learned, Line};
use breeze_core::meter;

const STAND_IN: &str = r#"@echo off
if "%1"=="auth" goto auth
echo %* key=[%ANTHROPIC_API_KEY%] at=[%ANTHROPIC_BASE_URL%]>> "%~dp0started.txt"
echo %* | findstr /c:"--model" >nul || goto list
findstr "^" >> "%~dp0asked.txt"
echo {"type":"system","subtype":"init"}
echo {"type":"stream_event","event":{"delta":{"type":"text_delta","text":"click 1 2\n"}}}
echo {"type":"stream_event","event":{"delta":{"type":"text_delta","text":"done"}}}
echo {"type":"result","subtype":"success","is_error":false,"result":"x","usage":{"input_tokens":5,"cache_read_input_tokens":7,"output_tokens":3}}
exit /b
:list
echo {"type":"system","subtype":"hello"}
echo {"type":"control_response","response":{"subtype":"success","response":{"models":[{"value":"default","resolvedModel":"claude-opus-5-5"},{"value":"opus","resolvedModel":"claude-opus-5-5"},{"value":"claude-opus-4-8","resolvedModel":"claude-opus-4-8"},{"value":"haiku","resolvedModel":"claude-haiku-5-5"}]}}}
exit /b
:auth
if not "%ANTHROPIC_API_KEY%"=="" echo {"loggedIn":true,"authMethod":"api_key","apiKeySource":"ANTHROPIC_API_KEY"}
if "%ANTHROPIC_API_KEY%"=="" echo {"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"pro"}
"#;

fn lines(p: &Path) -> Vec<String> {
    std::fs::read_to_string(p).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn it_asks_through_the_program() {
    let dir = std::env::temp_dir().join(format!("breeze claude {}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("claude.cmd"), STAND_IN.replace('\n', "\r\n")).unwrap();
    // SAFETY: the only test in this program, before anything else runs.
    unsafe {
        std::env::set_var("BREEZE_CLAUDE_CODE", dir.join("claude.cmd"));
        std::env::set_var("BREEZE_DATA_DIR", dir.join("data"));
        std::env::set_var("ANTHROPIC_API_KEY", "made-up");
        std::env::set_var("ANTHROPIC_BASE_URL", "https://gate.example/v1");
    }
    // A plan and a key: the plan, unless the user wants the key.
    let plan = Found { login: Login::Plan { name: "pro".into() }, address: None, both: true };
    assert_eq!(claude_code::check(false).await.unwrap(), plan);
    assert_eq!(claude_code::check(true).await.unwrap(), Found { login: Login::Key, address: Some("gate.example".into()), both: true });

    let endpoint = Endpoint { id: "c".into(), name: "Claude subscription".into(), api: Api::ClaudeCode, ..Default::default() };
    let line = Line { client: Default::default(), endpoint, key: None };
    let ids = |l: Vec<breeze_core::config::Model>| l.into_iter().map(|m| m.id).collect::<Vec<_>>();
    assert_eq!(ids(line.models().await.unwrap()), ["claude-opus-5-6", "claude-opus-5-5", "claude-opus-5", "claude-opus-4-8", "claude-opus-4-7", "claude-opus-4-6", "claude-haiku-5-5", "claude-haiku-4-5-20251001"]);
    let keyed = Line { endpoint: Endpoint { use_key: true, ..line.endpoint.clone() }, client: Default::default(), key: None };
    assert_eq!(ids(keyed.models().await.unwrap()), ["claude-opus-5-5", "claude-opus-4-8", "claude-haiku-5-5"]);
    let listed = lines(&dir.join("started.txt"));
    assert!(listed[0].contains("key=[] at=[]") && listed[1].contains("key=[made-up] at=[https://gate.example/v1]"), "{listed:?}");
    std::fs::remove_file(dir.join("started.txt")).unwrap();
    let ask = Ask { system: "RULES \"quoted\"\nsecond line".into(), text: "hello".into(), images: vec![vec![1, 2, 3]], thinking: Thinking::Quick, max_tokens: 100, aside: false };
    for _ in 0..2 {
        let mut text = String::new();
        let used = line.stream("claude-opus-5-6", &ask, &mut Learned::default(), &mut |t| text.push_str(t)).await.unwrap();
        assert_eq!(text, "click 1 2\ndone");
        assert_eq!((used.input, used.cached, used.output), (12, 7, 3));
        // The next one is started while this answer is worked on.
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    }

    let started = lines(&dir.join("started.txt"));
    assert_eq!(started.len(), 3, "{started:?}");
    assert!(started[0].contains("--model claude-opus-5-6 --effort low") && started[0].contains("--safe-mode") && started[0].contains("--no-session-persistence"));
    // With the plan, neither the key nor its address is used.
    assert!(started.iter().all(|l| l.contains("key=[] at=[]")), "{started:?}");
    let asked = lines(&dir.join("asked.txt"));
    assert_eq!(asked.len(), 2);
    assert!(asked[0].contains("AQID") && asked[0].contains("hello") && !asked[0].contains("RULES"));
    let rules = std::fs::read_dir(dir.join("data").join("claude")).unwrap().flatten().next().unwrap().path();
    assert_eq!(std::fs::read_to_string(rules).unwrap(), ask.system);

    // A plan costs nothing extra; a key is billed by the token.
    let c = Config { endpoints: vec![line.endpoint.clone()], ..Default::default() };
    assert_eq!(meter::price(&c, "c", "claude-opus-5-6").unwrap().input, 0.0);
    let c = Config { endpoints: vec![keyed.endpoint.clone()], ..Default::default() };
    assert_eq!(meter::price(&c, "c", "claude-opus-5-6"), meter::list_price("claude-opus-5-6"));
    // The one started ahead is for the plan, so it does not get this question.
    keyed.stream("claude-opus-5-6", &ask, &mut Learned::default(), &mut |_| {}).await.unwrap();
    assert!(lines(&dir.join("started.txt")).iter().any(|l| l.contains("--model") && l.contains("key=[made-up] at=[https://gate.example/v1]")));
    // The plan is gone: it says so and does not go to the key's address.
    let gone = STAND_IN.replace(r#"echo {"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"pro"}"#, r#"echo {"loggedIn":false,"authMethod":"none"}"#);
    assert_ne!(gone, STAND_IN);
    std::fs::write(dir.join("claude.cmd"), gone.replace('\n', "\r\n")).unwrap();
    // Let the one that is started ahead for the last question come first.
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    assert_eq!(claude_code::check(false).await.unwrap().login, Login::Key);
    let before = lines(&dir.join("started.txt")).len();
    let e = line.stream("claude-opus-5-6", &ask, &mut Learned::default(), &mut |_| {}).await.unwrap_err();
    assert!(e.message.contains("not signed in with a Claude plan"), "{}", e.message);
    assert!(line.models().await.is_err());
    tokio::time::sleep(std::time::Duration::from_millis(900)).await;
    assert_eq!(lines(&dir.join("started.txt")).len(), before);
    let _ = std::fs::remove_dir_all(&dir);
}
