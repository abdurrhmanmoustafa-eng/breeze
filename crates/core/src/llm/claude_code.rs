//! Asking Claude through the user's own Claude Code, the program that is
//! installed on this PC and signed in as they like: with a Claude plan, an API
//! key or a cloud provider. Breeze starts it unchanged, hands it one question
//! and reads the answer. It never sees, asks for or stores the login, and it
//! gets in the way of none of these sign-ins.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde::Serialize;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};

use super::{Ask, Error, Kind, Usage, wire};
use crate::config::{Model, Thinking, data_dir};

/// A console program would open a black window.
const NO_WINDOW: u32 = 0x0800_0000;
/// Silence for this long means it hangs.
const SILENT: Duration = Duration::from_secs(120);
/// One that was started ahead waits this long for its question.
const KEEP: Duration = Duration::from_secs(60);

const MISSING: &str = "Claude Code is not on this PC. Install it from claude.com/claude-code, start it once with the command claude and sign in.";
const SIGN_IN: &str = "Claude Code is not signed in. Start it with the command claude, sign in, then try again.";

/// Where the program is. The desktop app has the same name and can't do this.
fn program() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("BREEZE_CLAUDE_CODE") {
        return Some(p.into());
    }
    let dir = |var: &str, rest: &str| std::env::var_os(var).map(|h| PathBuf::from(h).join(rest));
    let first = [dir("USERPROFILE", r".local\bin"), dir("APPDATA", r"npm\node_modules\@anthropic-ai\claude-code\bin")];
    let path = std::env::var_os("PATH").unwrap_or_default();
    let others: Vec<PathBuf> = std::env::split_paths(&path).chain(dir("APPDATA", "npm")).collect();
    let app = |p: &Path| {
        let p = p.to_string_lossy().to_ascii_lowercase();
        p.contains("windowsapps") || p.contains("anthropicclaude")
    };
    let all: Vec<PathBuf> = first.into_iter().flatten().chain(others).filter(|p| !app(p)).collect();
    ["claude.exe", "claude.cmd"].iter().find_map(|n| all.iter().map(|d| d.join(n)).find(|p| p.is_file()))
}

/// How long a sign-in that was looked up still counts.
const KNOWN: Duration = Duration::from_secs(600);

/// How the user signed in to it, which says who is billed.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "how", rename_all = "snake_case")]
pub enum Login {
    /// A Claude plan, such as `pro`.
    Plan { name: String },
    /// An API key, or a plan with a key beside it that may be used instead.
    Key,
    /// A cloud provider.
    Cloud { name: String },
}
static LOGIN: Mutex<Option<(Login, Instant)>> = Mutex::new(None);

fn known() -> Option<(Login, Instant)> {
    LOGIN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Are its answers paid with a plan, and not by the token?
pub fn by_plan() -> bool {
    !matches!(known(), Some((Login::Key | Login::Cloud { .. }, _)))
}

/// The full name behind one of its short ones, for the price list.
pub fn full_name(model: &str) -> &str {
    match model {
        "opus" => "claude-opus-5-6",
        "sonnet" => "claude-sonnet-5-6",
        "haiku" => "claude-haiku-5-5",
        "fable" => "claude-fable-5-2",
        m => m,
    }
}

/// The program as the user has it, with their sign-in. Only the marks of
/// another Claude Code that Breeze may have been started from are taken off.
fn command(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(NO_WINDOW).kill_on_drop(true);
    for name in ["CLAUDECODE", "CLAUDE_CODE_SIMPLE", "CLAUDE_CODE_ENTRYPOINT"] {
        c.env_remove(name);
    }
    c
}

/// Is it there and signed in, and how?
pub async fn check() -> Result<Login, Error> {
    let program = program().ok_or_else(|| Error::new(Kind::Key, MISSING))?;
    let run = command(&program).args(["auth", "status"]).stdin(Stdio::null()).output();
    let out = match tokio::time::timeout(Duration::from_secs(25), run).await {
        Ok(Ok(o)) => String::from_utf8_lossy(&o.stdout).into_owned(),
        Ok(Err(e)) => return Err(Error::new(Kind::Other, format!("Claude Code did not start: {e}"))),
        Err(_) => return Err(Error::new(Kind::Other, "Claude Code did not answer. Start it once yourself with the command claude, then try again.")),
    };
    let login = status(&out)?;
    *LOGIN.lock().unwrap_or_else(|e| e.into_inner()) = Some((login.clone(), Instant::now()));
    Ok(login)
}

/// Look the sign-in up again when that was long ago.
async fn refresh() {
    if known().is_none_or(|(_, at)| at.elapsed() > KNOWN) {
        let _ = check().await;
    }
}

fn status(out: &str) -> Result<Login, Error> {
    let Ok(v) = serde_json::from_str::<Value>(out) else { return Err(Error::new(Kind::Other, OLD)) };
    if v["loggedIn"] != true {
        return Err(Error::new(Kind::Key, SIGN_IN));
    }
    let word = |k: &str| v[k].as_str().unwrap_or("").to_string();
    if word("authMethod") == "third_party" {
        let name = match word("apiProvider").as_str() {
            "bedrock" => "Amazon Bedrock".into(),
            "vertex" => "Google Cloud".into(),
            "foundry" => "Microsoft Foundry".into(),
            "" => "a cloud provider".into(),
            other => other.to_string(),
        };
        return Ok(Login::Cloud { name });
    }
    let key = !matches!(word("apiKeySource").as_str(), "" | "none") || !matches!(word("authMethod").as_str(), "" | "claude.ai" | "oauth_token");
    Ok(if key { Login::Key } else { Login::Plan { name: word("subscriptionType") } })
}

const OLD: &str = "This Claude Code is too old for Breeze. Bring it up to date with the command claude update, then try again.";

/// Its names for the newest model of each family. What the sign-in does not
/// include, it says itself.
pub fn models() -> Vec<Model> {
    [("opus", "Claude Opus"), ("sonnet", "Claude Sonnet"), ("haiku", "Claude Haiku"), ("fable", "Claude Fable")]
        .map(|(id, name)| Model { id: id.into(), name: Some(name.into()), vision: Some(true), ..Default::default() })
        .into()
}

// ---------------------------------------------------------------- one question

/// It takes a second or two to start, so the next one is started ahead.
struct Ready {
    key: u64,
    child: Child,
    since: Instant,
}
static READY: Mutex<Option<Ready>> = Mutex::new(None);

fn key(model: &str, thinking: Thinking, system: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (model, wire::effort(thinking), system).hash(&mut h);
    h.finish()
}

/// Start it, up to the point where it waits for the question.
fn start(model: &str, thinking: Thinking, system: &str) -> Result<Child, Error> {
    let program = program().ok_or_else(|| Error::new(Kind::Key, MISSING))?;
    let fail = |e: std::io::Error| Error::new(Kind::Other, format!("Claude Code did not start: {e}"));
    // An empty folder: nothing of the user's is around for it to pick up.
    let dir = data_dir().join("claude");
    std::fs::create_dir_all(&dir).map_err(fail)?;
    let rules = dir.join(format!("rules-{:016x}.txt", key("", Thinking::Quick, system)));
    if !rules.exists() {
        for old in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            // Another one may be starting with it right now.
            let aged = old.metadata().and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|a| a > Duration::from_secs(600)));
            if aged && old.file_name().to_string_lossy().starts_with("rules-") {
                let _ = std::fs::remove_file(old.path());
            }
        }
        std::fs::write(&rules, system).map_err(fail)?;
    }
    command(&program)
        // One answer in plain words: no tools, none of the user's own
        // additions, nothing kept.
        .args(["-p", "--safe-mode", "--tools", "", "--strict-mcp-config", "--no-session-persistence"])
        .args(["--input-format", "stream-json", "--output-format", "stream-json", "--verbose", "--include-partial-messages"])
        .args(["--model", model, "--effort", wire::effort(thinking), "--system-prompt-file"])
        .arg(&rules)
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(fail)
}

/// Have one waiting for the next question.
pub fn warm(model: &str, thinking: Thinking, system: &str) {
    let key = key(model, thinking, system);
    let mut slot = READY.lock().unwrap_or_else(|e| e.into_inner());
    if slot.as_mut().is_some_and(|r| r.key == key && r.since.elapsed() < KEEP / 2 && r.child.try_wait().is_ok_and(|s| s.is_none())) {
        return;
    }
    let Ok(child) = start(model, thinking, system) else { return };
    let since = Instant::now();
    *slot = Some(Ready { key, child, since });
    drop(slot);
    // Not wanted after all: it should not sit in memory.
    tokio::spawn(async move {
        refresh().await;
        tokio::time::sleep(KEEP).await;
        let mut slot = READY.lock().unwrap_or_else(|e| e.into_inner());
        if slot.as_ref().is_some_and(|r| r.since == since) {
            *slot = None;
        }
    });
}

fn take(model: &str, thinking: Thinking, system: &str) -> Option<Child> {
    let mut r = READY.lock().unwrap_or_else(|e| e.into_inner()).take()?;
    let alive = r.child.try_wait().is_ok_and(|s| s.is_none());
    (alive && r.key == key(model, thinking, system)).then_some(r.child)
}

pub async fn stream(model: &str, ask: &Ask, on_text: &mut (dyn FnMut(&str) + Send)) -> Result<Usage, Error> {
    let mut child = match take(model, ask.thinking, &ask.system) {
        Some(c) => c,
        None => start(model, ask.thinking, &ask.system)?,
    };
    let mut parts: Vec<Value> = ask
        .images
        .iter()
        .map(|i| json!({"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": STANDARD.encode(i)}}))
        .collect();
    parts.push(json!({"type": "text", "text": ask.text}));
    let question = json!({"type": "user", "message": {"role": "user", "content": parts}}).to_string() + "\n";
    let (mut to, from, mut err) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    // Its complaints are read beside the answer, or it could get stuck on them.
    let complaints = tokio::spawn(async move {
        let mut s = vec![];
        let _ = err.read_to_end(&mut s).await;
        String::from_utf8_lossy(&s).into_owned()
    });
    let sent = async {
        to.write_all(question.as_bytes()).await?;
        to.shutdown().await
    };
    // It may have quit already; then it says why.
    let _ = sent.await;
    drop(to);
    let (next, thinking, system) = (model.to_string(), ask.thinking, ask.system.clone());
    let ahead = tokio::spawn(async move {
        // Not in the way of the answer that is wanted now.
        tokio::time::sleep(Duration::from_millis(700)).await;
        warm(&next, thinking, &system);
    });

    // Who pays has to be known by the time the answer is counted.
    let login = tokio::spawn(refresh());

    let mut lines = BufReader::new(from).lines();
    let mut answer = Answer::default();
    loop {
        match tokio::time::timeout(SILENT, lines.next_line()).await {
            Err(_) => return Err(Error::new(Kind::Temporary, "Claude Code took too long to answer.")),
            Ok(Ok(Some(line))) => {
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                if let Some(t) = answer.take(&v) {
                    on_text(&t);
                }
                if let Some(end) = answer.end.take() {
                    if end.is_err() {
                        ahead.abort();
                    } else {
                        let _ = login.await;
                    }
                    return end;
                }
            }
            Ok(_) => break,
        }
    }
    ahead.abort();
    let _ = child.kill().await;
    let why = complaints.await.unwrap_or_default();
    Err(if why.contains("unknown option") {
        Error::new(Kind::Other, OLD)
    } else {
        trouble(why.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("it ended without an answer"), None)
    })
}

/// What it writes: one JSON object per line.
#[derive(Default)]
struct Answer {
    any: bool,
    refused: bool,
    end: Option<Result<Usage, Error>>,
}

impl Answer {
    /// New words, if this line brings any.
    fn take(&mut self, v: &Value) -> Option<String> {
        let text = |v: &Value| v.as_str().filter(|t| !t.is_empty()).map(str::to_string);
        match v["type"].as_str()? {
            "stream_event" => {
                let e = &v["event"];
                self.refused |= e["delta"]["stop_reason"] == "refusal";
                let t = text(&e["delta"]["text"]).filter(|_| e["delta"]["type"] == "text_delta")?;
                self.any = true;
                Some(t)
            }
            "result" => {
                let said = v["result"].as_str().unwrap_or("");
                if v["is_error"] == true || v["subtype"].as_str().is_some_and(|s| s.starts_with("error")) {
                    self.end = Some(Err(trouble(said, v["api_error_status"].as_u64())));
                    return None;
                }
                if self.refused {
                    self.end = Some(Err(Error::new(Kind::Refused, "The model declined this request.")));
                    return None;
                }
                let u = |k: &str| v["usage"][k].as_u64().unwrap_or(0);
                let cached = u("cache_read_input_tokens");
                let input = u("input_tokens") + u("cache_creation_input_tokens") + cached;
                self.end = Some(Ok(Usage { input, cached, output: u("output_tokens") }));
                // Everything at once, when it did not come in pieces.
                text(&v["result"]).filter(|_| !self.any)
            }
            _ => None,
        }
    }
}

/// Its own words, and what the user can do about it.
fn trouble(said: &str, status: Option<u64>) -> Error {
    let said: String = said.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
    let low = said.to_lowercase();
    let has = |all: &[&str]| all.iter().any(|w| low.contains(w));
    if has(&["/login", "not logged in"]) {
        return Error::new(Kind::Key, SIGN_IN);
    }
    if matches!(status, Some(401 | 403)) || has(&["invalid api key", "authentication", "oauth"]) {
        return Error::new(Kind::Key, format!("Claude Code could not sign in. It says: {said}"));
    }
    if low.contains("limit") && has(&["reset", "reached", "hit your", "usage limit"]) {
        return Error::new(Kind::Other, format!("Claude Code has reached its usage limit. It says: {said}"));
    }
    if matches!(status, Some(404)) || low.contains("model") && has(&["not exist", "not found", "not available", "have access", "selected model"]) {
        return Error::new(Kind::NotFound, format!("Your Claude Code can't use this model. Pick another one. It says: {said}"));
    }
    if matches!(status, Some(408 | 429 | 500..=599)) || has(&["overloaded", "connection", "timed out"]) {
        return Error::new(Kind::Temporary, format!("Claude had a problem. Claude Code says: {said}"));
    }
    Error::new(Kind::Other, format!("Claude Code says: {said}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(lines: &[Value]) -> (String, Option<Result<Usage, Error>>) {
        let (mut a, mut text) = (Answer::default(), String::new());
        for l in lines {
            text.extend(a.take(l));
        }
        (text, a.end)
    }

    #[test]
    fn it_reads_the_words_and_what_they_used() {
        let piece = |d: Value| json!({"type": "stream_event", "event": {"type": "content_block_delta", "index": 0, "delta": d}});
        let (text, end) = read(&[
            json!({"type": "system", "subtype": "init", "model": "claude-opus-5-6"}),
            piece(json!({"type": "thinking_delta", "thinking": "hm"})),
            piece(json!({"type": "text_delta", "text": "click 88"})),
            piece(json!({"type": "text_delta", "text": "0 325\n"})),
            json!({"type": "assistant", "message": {"content": [{"type": "text", "text": "click 880 325\n"}]}}),
            json!({"type": "result", "subtype": "success", "is_error": false, "result": "click 880 325",
                "usage": {"input_tokens": 2, "cache_creation_input_tokens": 1866, "cache_read_input_tokens": 100, "output_tokens": 9}}),
        ]);
        assert_eq!(text, "click 880 325\n");
        assert_eq!(end.unwrap().unwrap(), Usage { input: 1968, cached: 100, output: 9 });
        // No pieces came: the whole answer counts.
        assert_eq!(read(&[json!({"type": "result", "subtype": "success", "result": "done"})]).0, "done");
    }

    #[test]
    fn its_errors_say_what_to_do() {
        let kind = |t: &str, s: Option<u64>| {
            let (text, end) = read(&[json!({"type": "result", "subtype": "success", "is_error": true, "result": t, "api_error_status": s})]);
            assert_eq!(text, "");
            end.unwrap().unwrap_err().kind
        };
        assert_eq!(kind("Not logged in · Please run /login", None), Kind::Key);
        assert_eq!(kind("AWS authentication failed · refresh your credentials", Some(403)), Kind::Key);
        assert_eq!(kind("You've hit your limit · resets 3pm", Some(429)), Kind::Other);
        assert_eq!(kind("There's an issue with the selected model (x). It may not exist or you may not have access to it.", Some(404)), Kind::NotFound);
        assert_eq!(kind("API Error: 529 Overloaded", Some(529)), Kind::Temporary);
    }

    #[test]
    fn every_sign_in_counts() {
        let s = |t: &str| status(t).unwrap();
        assert_eq!(s(r#"{"loggedIn":true,"authMethod":"claude.ai","subscriptionType":"pro"}"#), Login::Plan { name: "pro".into() });
        assert_eq!(s(r#"{"loggedIn":true,"authMethod":"claude.ai","apiKeySource":"none","subscriptionType":"max"}"#), Login::Plan { name: "max".into() });
        // A key beside the plan may be billed instead of it.
        assert_eq!(s(r#"{"loggedIn":true,"authMethod":"claude.ai","apiKeySource":"ANTHROPIC_API_KEY","subscriptionType":"pro"}"#), Login::Key);
        assert_eq!(s(r#"{"loggedIn":true,"authMethod":"api_key"}"#), Login::Key);
        assert_eq!(s(r#"{"loggedIn":true,"authMethod":"third_party","apiProvider":"bedrock"}"#), Login::Cloud { name: "Amazon Bedrock".into() });
        assert_eq!(status(r#"{"loggedIn":false,"authMethod":"none"}"#).unwrap_err().kind, Kind::Key);
        assert_eq!(status("error: unknown command").unwrap_err().message, OLD);
    }
}
