//! Breeze and a stand-in for the Claude Code program: what it is started with,
//! what comes back, and that the next one is ready before it is needed.

use std::path::Path;

use breeze_core::config::{Api, Config, Endpoint, Thinking};
use breeze_core::llm::claude_code::{self, Login};
use breeze_core::llm::{Ask, Learned, Line};
use breeze_core::meter;

const STAND_IN: &str = r#"@echo off
if "%1"=="auth" (
  echo {"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"pro"}
  exit /b
)
echo %* key=[%ANTHROPIC_API_KEY%]>> "%~dp0started.txt"
findstr "^" >> "%~dp0asked.txt"
echo {"type":"system","subtype":"init"}
echo {"type":"stream_event","event":{"delta":{"type":"text_delta","text":"click 1 2\n"}}}
echo {"type":"stream_event","event":{"delta":{"type":"text_delta","text":"done"}}}
echo {"type":"result","subtype":"success","is_error":false,"result":"x","usage":{"input_tokens":5,"cache_read_input_tokens":7,"output_tokens":3}}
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
    }
    assert_eq!(claude_code::check().await.unwrap(), Login::Plan { name: "pro".into() });

    let endpoint = Endpoint { id: "c".into(), name: "Claude subscription".into(), api: Api::ClaudeCode, ..Default::default() };
    let line = Line { client: Default::default(), endpoint, key: None };
    assert_eq!(line.models().await.unwrap()[0].id, "opus");
    let ask = Ask { system: "RULES \"quoted\"\nsecond line".into(), text: "hello".into(), images: vec![vec![1, 2, 3]], thinking: Thinking::Quick, max_tokens: 100 };
    for _ in 0..2 {
        let mut text = String::new();
        let used = line.stream("opus", &ask, &mut Learned::default(), &mut |t| text.push_str(t)).await.unwrap();
        assert_eq!(text, "click 1 2\ndone");
        assert_eq!((used.input, used.cached, used.output), (12, 7, 3));
        // The next one is started while this answer is worked on.
        tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    }

    let started = lines(&dir.join("started.txt"));
    assert_eq!(started.len(), 3, "{started:?}");
    assert!(started[0].contains("--model opus --effort low") && started[0].contains("--safe-mode") && started[0].contains("--no-session-persistence"));
    // The user's own sign-in reaches it untouched, a key as well.
    assert!(started.iter().all(|l| l.contains("key=[made-up]")), "{started:?}");
    let asked = lines(&dir.join("asked.txt"));
    assert_eq!(asked.len(), 2);
    assert!(asked[0].contains("AQID") && asked[0].contains("hello") && !asked[0].contains("RULES"));
    let rules = std::fs::read_dir(dir.join("data").join("claude")).unwrap().flatten().next().unwrap().path();
    assert_eq!(std::fs::read_to_string(rules).unwrap(), ask.system);

    // A plan costs nothing extra; a key is billed by the token.
    let c = Config { endpoints: vec![line.endpoint.clone()], ..Default::default() };
    assert_eq!(meter::price(&c, "c", "opus").unwrap().input, 0.0);
    let with_key = STAND_IN.replace(r#""subscriptionType""#, r#""apiKeySource":"ANTHROPIC_API_KEY","subscriptionType""#);
    std::fs::write(dir.join("claude.cmd"), with_key.replace('\n', "\r\n")).unwrap();
    assert_eq!(claude_code::check().await.unwrap(), Login::Key);
    assert_eq!(meter::price(&c, "c", "opus"), meter::list_price("claude-opus-5-6"));
    let _ = std::fs::remove_dir_all(&dir);
}
