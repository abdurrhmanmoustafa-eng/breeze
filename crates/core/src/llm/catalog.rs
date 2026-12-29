//! What a model's name says about it, until a test or a reply says more.

use serde::Serialize;

use crate::config::{Api, Model, Space};

/// `anthropic/claude-fable-5-2` -> `claude-fable-5-2`.
fn short(id: &str) -> String {
    id.rsplit('/').next().unwrap_or(id).to_ascii_lowercase()
}

/// Formats to try for a model nobody has tried yet, most likely first.
pub fn api_order(model: &str) -> Vec<Api> {
    let m = short(model);
    if m.contains("claude") {
        vec![Api::Anthropic, Api::Chat, Api::Responses]
    } else {
        vec![Api::Chat, Api::Responses, Api::Anthropic]
    }
}

pub fn space(m: &Model) -> Space {
    m.space.unwrap_or_else(|| {
        let id = short(&m.id);
        if ["gemini", "gemma", "qwen"].iter().any(|w| id.contains(w)) { Space::Grid } else { Space::Pixels }
    })
}

/// Models that do something other than answer questions.
fn other_job(id: &str) -> bool {
    [
        "embed", "whisper", "tts", "transcribe", "dall-e", "image", "moderation", "rerank", "sora", "veo", "imagen",
        "realtime", "-live", "audio", "guard", "flux", "speech",
    ]
    .iter()
    .any(|w| id.contains(w))
}

/// A model that answers in words.
pub fn writes(id: &str) -> bool {
    let id = short(id);
    !other_job(&id) && !talks(&id)
}

/// Can it look at the screen? None when the name does not say.
fn sees(id: &str) -> Option<bool> {
    const YES: &[&str] = &[
        "claude", "gpt-4o", "gpt-4.1", "gpt-5", "gpt-6", "gemini", "gemma-3", "gemma-4", "pixtral", "llava", "-vl",
        "vision", "grok-4", "grok-5", "llama-4", "o3", "o4",
    ];
    const NO: &[&str] = &["gpt-3.5", "gpt-oss", "deepseek", "codestral", "llama-3.1", "llama-3.3", "-coder", "davinci"];
    if NO.iter().any(|w| id.contains(w)) {
        Some(false)
    } else if YES.iter().any(|w| id.contains(w)) {
        Some(true)
    } else {
        None
    }
}

/// How the picker shows a model.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct Card {
    pub label: String,
    /// None: usable. Some: why it is greyed out.
    pub blocked: Option<String>,
    pub vision: Option<bool>,
    /// `quick`, `strong` or empty, from the family's name.
    pub trait_: String,
    /// It can be the voice: GPT-Live or Gemini Live.
    pub live: bool,
    /// Known to be made for using computers.
    pub hands: bool,
}

/// A model that talks and hands work on, as opposed to one that only writes
/// down or translates speech.
fn talks(id: &str) -> bool {
    let live = id.starts_with("gpt-live") || id.starts_with("gemini") && id.contains("live");
    live && !["transcribe", "translate", "duplex"].iter().any(|w| id.contains(w))
}

pub fn card(m: &Model) -> Card {
    let id = short(&m.id);
    let vision = m.vision.or_else(|| sees(&id));
    let live = talks(&id);
    let blocked = if live {
        Some("A live voice model: it can be Breeze's voice, not its hands".to_string())
    } else if other_job(&id) {
        Some("Makes or reads sound, pictures or vectors, so it can't run tasks".to_string())
    } else if vision == Some(false) {
        Some("Can't see pictures, so it can't use your screen".to_string())
    } else {
        None
    };
    let quick = ["haiku", "mini", "nano", "luna", "terra", "flash", "lite", "small"];
    let strong = ["fable", "opus", "astra", "mythos", "-pro", "sol"];
    let trait_ = if quick.iter().any(|w| id.contains(w)) {
        "quick"
    } else if strong.iter().any(|w| id.contains(w)) {
        "strong"
    } else {
        ""
    };
    let hands = blocked.is_none() && vision == Some(true) && m.click_error.is_some_and(|e| e < 25.0);
    Card { label: m.name.clone().unwrap_or_else(|| pretty(&m.id)), blocked, vision, trait_: trait_.into(), live, hands }
}

/// `claude-fable-5-2` -> `Claude Fable 5.2`, `gpt-6.3-astra` -> `GPT-6.3 Astra`.
pub fn pretty(id: &str) -> String {
    let s = id.rsplit('/').next().unwrap_or(id);
    let low = s.to_ascii_lowercase();
    if !(low.starts_with("claude-") || low.starts_with("gpt-") || low.starts_with("gemini-")) || s.contains(':') {
        return s.to_string();
    }
    let mut out: Vec<String> = vec![];
    for p in s.split('-') {
        let digits = !p.is_empty() && p.chars().all(|c| c.is_ascii_digit());
        // A date at the end says nothing to a person.
        if digits && p.len() == 8 {
            continue;
        }
        match out.last_mut() {
            Some(last) if digits && p.len() <= 2 && last.chars().all(|c| c.is_ascii_digit()) => {
                last.push('.');
                last.push_str(p);
            }
            Some(last) if last == "GPT" => {
                last.push('-');
                last.push_str(if p == "live" { "Live" } else { p });
            }
            _ if p.eq_ignore_ascii_case("gpt") => out.push("GPT".into()),
            _ => {
                let mut c = p.chars();
                out.push(c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default());
            }
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn m(id: &str) -> Model {
        Model { id: id.into(), ..Default::default() }
    }

    #[test]
    fn names_read_well() {
        assert_eq!(pretty("claude-fable-5-2"), "Claude Fable 5.2");
        assert_eq!(pretty("gpt-6.3-astra"), "GPT-6.3 Astra");
        assert_eq!(pretty("gpt-live-1.2"), "GPT-Live 1.2");
        assert_eq!(pretty("anthropic/claude-haiku-4-5-20251001"), "Claude Haiku 4.5");
        assert_eq!(pretty("qwen3-vl:8b"), "qwen3-vl:8b");
    }

    #[test]
    fn only_models_that_can_do_the_job_are_offered() {
        assert_eq!(card(&m("claude-fable-5-2")).blocked, None);
        assert_eq!(card(&m("gpt-6.3-astra")).blocked, None);
        assert_eq!(card(&m("house-model")).vision, None);
        assert_eq!(card(&m("house-model")).blocked, None);
        for id in ["text-embedding-3-large", "whisper-1", "gpt-live-1.2", "gpt-oss-120b"] {
            assert!(card(&m(id)).blocked.is_some(), "{id}");
        }
        assert!(card(&m("gpt-live-1.2")).live && card(&m("gemini-live-1")).live && card(&m("openai/gpt-live-1")).live);
        assert!(!card(&m("gpt-live-transcribe")).live && !card(&m("claude-fable-5-2")).live);
        // What was found out beats what the name suggests.
        assert_eq!(card(&Model { vision: Some(true), ..m("deepseek-next") }).blocked, None);
    }

    #[test]
    fn claude_models_try_the_anthropic_format_first() {
        assert_eq!(api_order("claude-fable-5-2")[0], Api::Anthropic);
        assert_eq!(api_order("gpt-6.3-astra")[0], Api::Chat);
    }
}
