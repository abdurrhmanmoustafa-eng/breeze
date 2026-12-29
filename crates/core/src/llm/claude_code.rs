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

use super::{Ask, Error, Kind, Usage, catalog, wire};
use crate::config::{Model, Thinking, data_dir};

/// A console program would open a black window.
const NO_WINDOW: u32 = 0x0800_0000;
/// Silence for this long means it hangs.
const SILENT: Duration = Duration::from_secs(120);
/// One that was started ahead waits this long for its question.
const KEEP: Duration = Duration::from_secs(60);

const MISSING: &str = "Claude Code is not on this PC. Install it from claude.com/claude-code, start it once with the command claude and sign in.";
const NO_PLAN: &str = "Claude Code is not signed in with a Claude plan any more. Start it with the command claude and sign in, or choose the API key on this PC in Breeze: Settings, Models, Edit.";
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

/// What a PC can have set for Claude Code beside a plan: a key, and the
/// address the key is for. They win over the plan when they are there.
const KEYS: [&str; 3] = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "ANTHROPIC_BASE_URL"];

fn has_key() -> bool {
    KEYS.iter().any(|k| std::env::var_os(k).is_some_and(|v| !v.is_empty()))
}

/// The address set on this PC, when it is not Anthropic's own.
fn address() -> Option<String> {
    let url = reqwest::Url::parse(std::env::var("ANTHROPIC_BASE_URL").ok()?.trim()).ok()?;
    url.host_str().filter(|h| *h != "api.anthropic.com").map(str::to_string)
}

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

/// The sign-in Breeze goes with.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Found {
    #[serde(flatten)]
    pub login: Login,
    /// Its answers come from here and not from Anthropic.
    pub address: Option<String>,
    /// A plan and a key are both there, so the user can choose.
    pub both: bool,
}

/// The sign-ins this PC has.
#[derive(Clone, Debug, Default)]
struct Seen {
    /// What Claude Code goes with by itself.
    usual: Option<Login>,
    /// A plan it would go with if the PC had no key for it.
    plan: Option<Login>,
}
static SEEN: Mutex<Option<(Seen, Instant)>> = Mutex::new(None);

impl Seen {
    /// Which one it is, and whether the PC's key is left out for it. The user
    /// decides with `use_key`.
    fn choose(&self, use_key: bool) -> Option<(&Login, bool)> {
        match (&self.plan, &self.usual) {
            (Some(p), None) => Some((p, true)),
            (Some(p), _) if !use_key => Some((p, true)),
            (_, u) => u.as_ref().map(|u| (u, false)),
        }
    }

    /// Is the PC's key left out? The key may be for another address, and
    /// pictures of the screen go there. So it is never used by surprise, such
    /// as when the plan's sign-in has run out.
    fn alone(&self, use_key: bool) -> Result<bool, Error> {
        match self.choose(use_key) {
            Some((Login::Key, _)) if !use_key => Err(Error::new(Kind::Key, NO_PLAN)),
            Some((_, alone)) => Ok(alone),
            None => Err(Error::new(Kind::Key, SIGN_IN)),
        }
    }
}

fn known() -> Option<(Seen, Instant)> {
    SEEN.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Are its answers paid with a plan, and not by the token?
pub fn by_plan(use_key: bool) -> bool {
    let seen = known().map(|(s, _)| s).unwrap_or_default();
    !matches!(seen.choose(use_key), Some((Login::Key | Login::Cloud { .. }, _)))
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
/// another Claude Code that Breeze may have been started from are taken off,
/// and with `plan` the PC's key, when the user goes with their plan.
fn command(program: &Path, plan: bool) -> Command {
    let mut c = Command::new(program);
    c.creation_flags(NO_WINDOW).kill_on_drop(true);
    for name in ["CLAUDECODE", "CLAUDE_CODE_SIMPLE", "CLAUDE_CODE_ENTRYPOINT"] {
        c.env_remove(name);
    }
    // The address goes with the key: a plan's sign-in is for Anthropic only.
    for name in KEYS.iter().filter(|_| plan) {
        c.env_remove(name);
    }
    c
}

/// Is it there and signed in, and how?
pub async fn check(use_key: bool) -> Result<Found, Error> {
    let program = program().ok_or_else(|| Error::new(Kind::Key, MISSING))?;
    let (usual, plan) = if has_key() {
        tokio::join!(sign_in(&program, false), sign_in(&program, true))
    } else {
        (sign_in(&program, false).await, Err(Error::new(Kind::Key, SIGN_IN)))
    };
    let plan = match plan {
        Ok(l) => Some(l).filter(|l| matches!(l, Login::Plan { .. })),
        Err(e) if e.kind == Kind::Key => None,
        // It did not say whether there is a plan. Don't take that for a no.
        Err(e) => return Err(e),
    };
    let seen = Seen { usual: usual.as_ref().ok().cloned(), plan };
    let Some((login, alone)) = seen.choose(use_key) else {
        return Err(usual.err().unwrap_or_else(|| Error::new(Kind::Key, SIGN_IN)));
    };
    let both = seen.plan.is_some() && seen.usual.is_some();
    let found = Found { login: login.clone(), address: address().filter(|_| !alone), both };
    *SEEN.lock().unwrap_or_else(|e| e.into_inner()) = Some((seen, Instant::now()));
    Ok(found)
}

async fn sign_in(program: &Path, plan: bool) -> Result<Login, Error> {
    let run = command(program, plan).args(["auth", "status"]).stdin(Stdio::null()).output();
    let out = match tokio::time::timeout(Duration::from_secs(25), run).await {
        Ok(Ok(o)) => String::from_utf8_lossy(&o.stdout).into_owned(),
        Ok(Err(e)) => return Err(Error::new(Kind::Other, format!("Claude Code did not start: {e}"))),
        Err(_) => return Err(Error::new(Kind::Other, "Claude Code did not answer. Start it once yourself with the command claude, then try again.")),
    };
    status(&out)
}

/// Look the sign-in up again when that was long ago.
async fn refresh() {
    if known().is_none_or(|(_, at)| at.elapsed() > KNOWN) {
        let _ = check(false).await;
    }
}

/// Is the PC's key left out? None: not known yet.
fn alone(use_key: bool) -> Option<Result<bool, Error>> {
    if !has_key() {
        return Some(Ok(false));
    }
    known().map(|(s, _)| s.alone(use_key))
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

const SWITCH: &str = "To use your Claude plan instead, open Settings, Models and edit this endpoint.";
const OLD: &str = "This Claude Code is too old for Breeze. Bring it up to date with the command claude update, then try again.";

/// Models that Claude Code takes by their full name. Its own list leaves some
/// out: the older ones after it ran with a key, and the newest ones until it
/// is updated.
const TAKES: [&str; 14] = [
    "claude-opus-5-6",
    "claude-opus-5-5",
    "claude-opus-5",
    "claude-opus-4-8",
    "claude-opus-4-7",
    "claude-opus-4-6",
    "claude-sonnet-5-6",
    "claude-sonnet-5-5",
    "claude-sonnet-5",
    "claude-fable-5-2",
    "claude-fable-5-1",
    "claude-fable-5",
    "claude-haiku-5-5",
    "claude-haiku-4-5-20251001",
];
const FAMILIES: [&str; 4] = ["opus", "sonnet", "fable", "haiku"];
const CREDITS: &str = " (usage credits)";

fn family(id: &str) -> Option<&'static str> {
    FAMILIES.into_iter().find(|f| id.contains(f))
}

fn model(id: &str) -> Model {
    Model { id: id.into(), name: Some(catalog::pretty(id)), vision: Some(true), ..Default::default() }
}

/// The models the user's sign-in offers, as Claude Code lists them. That takes
/// a second and uses up nothing of the plan.
pub async fn models(use_key: bool) -> Result<Vec<Model>, Error> {
    let found = check(use_key).await?;
    let plan = alone(use_key).unwrap_or(Ok(false))?;
    let list = tokio::time::timeout(Duration::from_secs(20), offered(plan)).await.ok().flatten().unwrap_or(Value::Null);
    Ok(from_list(&list, &found))
}

/// Ask for the list its own model menu shows.
async fn offered(plan: bool) -> Option<Value> {
    let mut child = command(&program()?, plan)
        .args(PLAIN)
        .current_dir(folder().ok()?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut to = child.stdin.take()?;
    let ask = json!({"type": "control_request", "request_id": "models", "request": {"subtype": "initialize"}}).to_string() + "\n";
    let _ = to.write_all(ask.as_bytes()).await;
    let _ = to.flush().await;
    let mut lines = BufReader::new(child.stdout.take()?).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(mut v) = serde_json::from_str::<Value>(&line) else { continue };
        if v["type"] == "control_response" {
            let _ = child.start_kill();
            return Some(v["response"]["response"]["models"].take());
        }
    }
    None
}

fn from_list(list: &Value, found: &Found) -> Vec<Model> {
    let cloud = matches!(found.login, Login::Cloud { .. });
    let mut out: Vec<Model> = vec![];
    for m in list.as_array().into_iter().flatten() {
        let word = |k: &str| m[k].as_str().unwrap_or("");
        let value = word("value");
        // "default" is one of the others, and so is a long-context variant.
        // Some only say that Claude Code should be updated for a model.
        if matches!(value, "" | "default") || value.contains('[') || m["disabled"] == true || value.starts_with("cc-") {
            continue;
        }
        let mut new = if cloud || word("resolvedModel").is_empty() {
            // Cloud providers have names of their own; its short ones work.
            let shown = word("displayName");
            let name = if shown.is_empty() || shown.starts_with("Claude") { shown.to_string() } else { format!("Claude {shown}") };
            Model { name: Some(name).filter(|n| !n.is_empty()), ..model(value) }
        } else {
            // "opus" is another model after an update. The full name stays.
            model(word("resolvedModel"))
        };
        if word("description").to_lowercase().contains("usage credits") {
            new.name = new.name.map(|n| n + CREDITS);
        }
        if !out.iter().any(|o| o.id == new.id) {
            out.push(new);
        }
    }
    if cloud || found.address.is_some() {
        // Only what it offers. Without a list, its short names.
        if out.is_empty() {
            out.extend(["opus", "sonnet", "haiku"].map(model));
        }
    } else {
        // The rest of each family that the sign-in has.
        let listed: Vec<_> = out.iter().map(|m| (family(&m.id), m.name.as_ref().is_some_and(|n| n.ends_with(CREDITS)))).collect();
        for id in TAKES {
            let like: Vec<_> = listed.iter().filter(|(f, _)| *f == family(id)).collect();
            if out.iter().any(|o| o.id == id) || (like.is_empty() && !listed.is_empty()) {
                continue;
            }
            let mut m = model(id);
            if like.iter().any(|(_, credits)| *credits) {
                m.name = m.name.map(|n| n + CREDITS);
            }
            out.push(m);
        }
    }
    out.sort_by_key(|m| rank(&m.id));
    out
}

/// By family, the newest first.
fn rank(id: &str) -> (usize, std::cmp::Reverse<Vec<u32>>) {
    let family = FAMILIES.iter().position(|f| id.contains(f)).unwrap_or(9);
    (family, std::cmp::Reverse(id.split('-').filter(|p| p.len() < 3).filter_map(|p| p.parse().ok()).collect()))
}

/// The model that takes the place of one that is no longer on the list, such
/// as `opus` from before Breeze had the full names.
pub fn instead<'a>(old: &str, now: &'a [Model]) -> Option<&'a Model> {
    now.iter().find(|m| m.id == full_name(old)).or_else(|| {
        let family = family(old)?;
        now.iter().find(|m| m.id.contains(family))
    })
}

// ---------------------------------------------------------------- one question

/// It takes a second or two to start, so the next one is started ahead: one
/// for the work, and one for small questions beside it.
struct Ready {
    key: u64,
    child: Child,
    since: Instant,
}
static READY: Mutex<[Option<Ready>; 2]> = Mutex::new([None, None]);

fn key(model: &str, plan: bool, thinking: Thinking, system: &str) -> u64 {
    let mut h = DefaultHasher::new();
    (model, plan, wire::effort(thinking), system).hash(&mut h);
    h.finish()
}

/// One answer in plain words: no tools, none of the user's own additions,
/// nothing kept.
const PLAIN: [&str; 11] = [
    "-p", "--safe-mode", "--tools", "", "--strict-mcp-config", "--no-session-persistence", "--input-format", "stream-json", "--output-format",
    "stream-json", "--verbose",
];

/// An empty folder: nothing of the user's is around for it to pick up.
fn folder() -> std::io::Result<PathBuf> {
    let dir = data_dir().join("claude");
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Start it, up to the point where it waits for the question.
fn start(model: &str, plan: bool, thinking: Thinking, system: &str) -> Result<Child, Error> {
    let program = program().ok_or_else(|| Error::new(Kind::Key, MISSING))?;
    let fail = |e: std::io::Error| Error::new(Kind::Other, format!("Claude Code did not start: {e}"));
    let dir = folder().map_err(fail)?;
    let rules = dir.join(format!("rules-{:016x}.txt", key("", false, Thinking::Quick, system)));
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
    command(&program, plan)
        .args(PLAIN)
        .args(["--include-partial-messages", "--model", model, "--effort", wire::effort(thinking), "--system-prompt-file"])
        .arg(&rules)
        .current_dir(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(fail)
}

/// Have one waiting for the next question.
pub fn warm(model: &str, use_key: bool, thinking: Thinking, system: &str, aside: bool) {
    let Some(plan) = alone(use_key) else {
        // First find out which sign-in it is started with.
        let (model, system) = (model.to_string(), system.to_string());
        tokio::spawn(async move {
            if check(use_key).await.is_ok() {
                warm(&model, use_key, thinking, &system, aside);
            }
        });
        return;
    };
    // What is wrong is said when there is a question.
    let Ok(plan) = plan else { return };
    let key = key(model, plan, thinking, system);
    let mut both = READY.lock().unwrap_or_else(|e| e.into_inner());
    let slot = &mut both[aside as usize];
    if slot.as_mut().is_some_and(|r| r.key == key && r.since.elapsed() < KEEP / 2 && r.child.try_wait().is_ok_and(|s| s.is_none())) {
        return;
    }
    let Ok(child) = start(model, plan, thinking, system) else { return };
    let since = Instant::now();
    *slot = Some(Ready { key, child, since });
    drop(both);
    // Not wanted after all: it should not sit in memory.
    tokio::spawn(async move {
        refresh().await;
        tokio::time::sleep(KEEP).await;
        let slot = &mut READY.lock().unwrap_or_else(|e| e.into_inner())[aside as usize];
        if slot.as_ref().is_some_and(|r| r.since == since) {
            *slot = None;
        }
    });
}

fn take(model: &str, plan: bool, thinking: Thinking, system: &str, aside: bool) -> Option<Child> {
    let mut r = READY.lock().unwrap_or_else(|e| e.into_inner())[aside as usize].take()?;
    let alive = r.child.try_wait().is_ok_and(|s| s.is_none());
    (alive && r.key == key(model, plan, thinking, system)).then_some(r.child)
}

pub async fn stream(model: &str, use_key: bool, ask: &Ask, on_text: &mut (dyn FnMut(&str) + Send)) -> Result<Usage, Error> {
    let plan = match alone(use_key) {
        Some(Ok(p)) => p,
        // Not known, or no good when it was looked at last.
        _ => {
            check(use_key).await?;
            alone(use_key).unwrap_or(Ok(false))?
        }
    };
    let mut child = match take(model, plan, ask.thinking, &ask.system, ask.aside) {
        Some(c) => c,
        None => start(model, plan, ask.thinking, &ask.system)?,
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
    let (next, thinking, system, aside) = (model.to_string(), ask.thinking, ask.system.clone(), ask.aside);
    let ahead = tokio::spawn(async move {
        // Not in the way of the answer that is wanted now.
        tokio::time::sleep(Duration::from_millis(700)).await;
        // Work goes on; a small question may stay the only one.
        if !aside {
            warm(&next, use_key, thinking, &system, false);
        }
    });

    // Who pays has to be known by the time the answer is counted.
    let login = tokio::spawn(refresh());

    let mut lines = BufReader::new(from).lines();
    let mut answer = Answer { address: address().filter(|_| !plan), ..Default::default() };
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
                        // It may still be trying.
                        let _ = child.start_kill();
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
    /// Where its answers come from, when that is not Anthropic.
    address: Option<String>,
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
            // It tries ten times, longer and longer. Nobody waits for that.
            "system" if v["subtype"] == "api_retry" && !self.any => {
                let (tries, status) = (v["attempt"].as_u64().unwrap_or(0), v["error_status"].as_u64());
                self.end = match (status, &self.address) {
                    (None, Some(a)) if tries >= 3 => Some(Err(Error::new(Kind::Other, format!("Claude Code can't reach {a}, the address that is set for it on this PC (ANTHROPIC_BASE_URL). {SWITCH}")))),
                    (Some(s), Some(a)) if tries >= 3 => Some(Err(Error::new(Kind::Other, format!("{a}, the address that is set for Claude Code on this PC, answers with error {s}. {SWITCH}")))),
                    (None, None) if tries >= 4 => Some(Err(Error::new(Kind::Temporary, "Claude Code can't reach Claude. Check your internet connection."))),
                    (Some(s), None) if tries >= 6 => Some(Err(Error::new(Kind::Temporary, format!("Claude is not answering right now (error {s}). Try again in a moment.")))),
                    _ => None,
                };
                None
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
        return Error::new(Kind::NotFound, format!("Your Claude Code can't use this model. Pick another one, or bring Claude Code up to date with the command claude update. It says: {said}"));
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
    fn it_does_not_wait_for_an_address_that_is_dead() {
        let tries = |n: u64, status: Option<u64>, address: Option<&str>| {
            let mut a = Answer { address: address.map(str::to_string), ..Default::default() };
            a.take(&json!({"type": "system", "subtype": "api_retry", "attempt": n, "max_retries": 10, "error_status": status}));
            a.end.map(|e| e.unwrap_err())
        };
        assert!(tries(2, None, Some("gate.example")).is_none());
        let e = tries(3, None, Some("gate.example")).unwrap();
        assert!(e.kind == Kind::Other && e.message.contains("gate.example") && e.message.contains("plan"), "{}", e.message);
        assert!(tries(3, None, None).is_none() && tries(5, Some(529), None).is_none());
        assert_eq!(tries(4, None, None).unwrap().kind, Kind::Temporary);
        assert_eq!(tries(6, Some(529), None).unwrap().kind, Kind::Temporary);
    }

    #[test]
    fn the_plan_goes_first_and_the_user_can_switch() {
        let (key, plan) = (Login::Key, Login::Plan { name: "pro".into() });
        let both = Seen { usual: Some(key.clone()), plan: Some(plan.clone()) };
        assert_eq!(both.choose(false), Some((&plan, true)));
        assert_eq!(both.choose(true), Some((&key, false)));
        // Only one there: that one, whatever was chosen.
        let only = Seen { usual: Some(key.clone()), plan: None };
        assert_eq!((only.choose(false), only.choose(true)), (Some((&key, false)), Some((&key, false))));
        assert_eq!(Seen { usual: None, plan: Some(plan.clone()) }.choose(true), Some((&plan, true)));
        assert_eq!(Seen::default().choose(false), None);
        // The key is used when it was chosen, and never in place of a plan
        // that is gone.
        assert_eq!((both.alone(false).unwrap(), both.alone(true).unwrap()), (true, false));
        assert_eq!(only.alone(false).unwrap_err().message, NO_PLAN);
        assert!(!only.alone(true).unwrap());
        assert!(!Seen { usual: Some(Login::Cloud { name: "x".into() }), plan: None }.alone(false).unwrap());
    }

    #[test]
    fn the_list_has_full_names_and_the_newest_models() {
        let row = |value: &str, real: &str, shown: &str, about: &str| json!({"value": value, "resolvedModel": real, "displayName": shown, "description": about});
        let list = json!([
            row("default", "claude-opus-5-5", "Default (recommended)", ""),
            row("haiku", "claude-haiku-5-5", "Haiku 5.5", "Fastest"),
            row("opus", "claude-opus-5-5", "Opus 5.5", "For complex work"),
            row("fable", "claude-fable-5-2", "Fable 5.2", "For your toughest challenges · Requires usage credits"),
            row("claude-haiku-4-5-20251001", "claude-haiku-4-5-20251001", "Haiku 4.5", ""),
            row("claude-opus-4-8", "claude-opus-4-8", "Opus 4.8", ""),
            row("opus[1m]", "claude-opus-4-6[1m]", "Opus 4.6 (1M)", ""),
            row("sonnet", "claude-sonnet-5-5", "Sonnet 5.5", ""),
            row("cc-update-required-1", "", "Opus 5.6 (disabled)", "Update to use Opus 5.6"),
        ]);
        let plan = Found { login: Login::Plan { name: "pro".into() }, address: None, both: false };
        let names = |l: &Value, f: &Found| from_list(l, f).into_iter().map(|m| m.name.unwrap()).collect::<Vec<_>>();
        let all = [
            "Claude Opus 5.6",
            "Claude Opus 5.5",
            "Claude Opus 5",
            "Claude Opus 4.8",
            "Claude Opus 4.7",
            "Claude Opus 4.6",
            "Claude Sonnet 5.6",
            "Claude Sonnet 5.5",
            "Claude Sonnet 5",
            "Claude Fable 5.2 (usage credits)",
            "Claude Fable 5.1 (usage credits)",
            "Claude Fable 5 (usage credits)",
            "Claude Haiku 5.5",
            "Claude Haiku 4.5",
        ];
        assert_eq!(names(&list, &plan), all);
        assert_eq!(from_list(&list, &plan)[13].id, "claude-haiku-4-5-20251001");
        // After it ran with a key it lists the newest only. Nothing gets lost.
        let short = json!([row("opus", "claude-opus-5-5", "Opus", ""), row("fable", "claude-fable-5-2", "Fable", "Requires usage credits"), row("sonnet", "claude-sonnet-5-5", "Sonnet", ""), row("haiku", "claude-haiku-5-5", "Haiku", "")]);
        assert_eq!(names(&short, &plan), all);
        // A family that the sign-in does not have stays out, a new model comes in.
        let some = json!([row("sonnet", "claude-sonnet-6", "Sonnet", "")]);
        assert_eq!(names(&some, &plan), ["Claude Sonnet 6", "Claude Sonnet 5.6", "Claude Sonnet 5.5", "Claude Sonnet 5"]);
        // Another address or a cloud provider: only what it offers.
        let gate = Found { address: Some("gate.example".into()), login: Login::Key, both: true };
        assert_eq!(names(&list, &gate).len(), 6);
        let cloud = Found { login: Login::Cloud { name: "Amazon Bedrock".into() }, ..plan.clone() };
        assert_eq!(from_list(&json!([row("opus", "us.anthropic.claude-opus-5-6", "Opus", "")]), &cloud)[0].id, "opus");
        assert_eq!(names(&Value::Null, &plan).len(), TAKES.len());
        assert_eq!(names(&Value::Null, &gate).len(), 3);
        // A choice from before the full names goes on with the newest.
        let now = from_list(&list, &plan);
        assert_eq!(instead("opus", &now).unwrap().id, "claude-opus-5-6");
        assert_eq!(instead("haiku", &now).unwrap().id, "claude-haiku-5-5");
        assert_eq!(instead("claude-sonnet-4-5", &now).unwrap().id, "claude-sonnet-5-6");
        assert!(instead("gpt-6.3-astra", &now).is_none());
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
