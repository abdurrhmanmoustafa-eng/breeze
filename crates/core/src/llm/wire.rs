//! The three request and reply formats.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Value, json};

use super::{Ask, Learned, Usage};
use crate::config::{Api, LimitField, Model, Thinking};

pub fn route(api: Api) -> &'static str {
    match api {
        Api::Anthropic => "/messages",
        Api::Responses => "/responses",
        _ => "/chat/completions",
    }
}

pub fn effort(t: Thinking) -> &'static str {
    match t {
        Thinking::Quick => "low",
        Thinking::Balanced => "medium",
        Thinking::Thorough => "high",
    }
}

pub fn body(api: Api, model: &str, ask: &Ask, learned: &Learned) -> Value {
    let b64: Vec<String> = ask.images.iter().map(|i| STANDARD.encode(i)).collect();
    let mut v = match api {
        Api::Anthropic => {
            let mut parts: Vec<Value> = b64
                .iter()
                .map(|d| json!({"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": d}}))
                .collect();
            parts.push(json!({"type": "text", "text": ask.text}));
            json!({
                "model": model, "max_tokens": ask.max_tokens, "stream": true,
                "system": [{"type": "text", "text": ask.system, "cache_control": {"type": "ephemeral"}}],
                "messages": [{"role": "user", "content": parts}],
            })
        }
        Api::Responses => {
            let mut parts: Vec<Value> = b64
                .iter()
                .map(|d| json!({"type": "input_image", "image_url": format!("data:image/jpeg;base64,{d}"), "detail": "high"}))
                .collect();
            parts.push(json!({"type": "input_text", "text": ask.text}));
            json!({
                "model": model, "stream": true, "store": false, "max_output_tokens": ask.max_tokens,
                "instructions": ask.system, "input": [{"role": "user", "content": parts}],
            })
        }
        _ => {
            let mut parts: Vec<Value> = b64
                .iter()
                .map(|d| json!({"type": "image_url", "image_url": {"url": format!("data:image/jpeg;base64,{d}"), "detail": "high"}}))
                .collect();
            parts.push(json!({"type": "text", "text": ask.text}));
            let content = if b64.is_empty() { json!(ask.text) } else { json!(parts) };
            let mut v = json!({
                "model": model, "stream": true,
                "messages": [{"role": "system", "content": ask.system}, {"role": "user", "content": content}],
            });
            match learned.limit.unwrap_or(LimitField::MaxCompletionTokens) {
                LimitField::MaxCompletionTokens => v["max_completion_tokens"] = json!(ask.max_tokens),
                LimitField::MaxTokens => v["max_tokens"] = json!(ask.max_tokens),
                LimitField::None => {}
            }
            v
        }
    };
    if !learned.no_effort {
        let e = effort(ask.thinking);
        match api {
            Api::Anthropic => v["output_config"] = json!({"effort": e}),
            Api::Responses => v["reasoning"] = json!({"effort": e}),
            _ => v["reasoning_effort"] = json!(e),
        }
    }
    v
}

/// Read a 400: when it names a setting that can be left out or renamed,
/// change `learned` and say so.
pub fn adapt(error: &str, api: Api, learned: &mut Learned) -> bool {
    let e = error.to_ascii_lowercase();
    let effort_named = ["reasoning_effort", "output_config", "reasoning.effort", "'reasoning'", "\"reasoning\"", "effort"]
        .iter()
        .any(|w| e.contains(w));
    if effort_named && !learned.no_effort {
        learned.no_effort = true;
        return true;
    }
    if api == Api::Chat && (e.contains("max_completion_tokens") || e.contains("max_tokens")) {
        let next = match learned.limit {
            None | Some(LimitField::MaxCompletionTokens) => LimitField::MaxTokens,
            Some(LimitField::MaxTokens) => LimitField::None,
            Some(LimitField::None) => return false,
        };
        learned.limit = Some(next);
        return true;
    }
    false
}

pub enum Step {
    Text(String),
    None,
    Refused,
    /// The JSON of the error, and whether trying again may help.
    Failed(String, bool),
}

pub struct Reader {
    api: Api,
    pub done: bool,
    pub any: bool,
    pub usage: Usage,
}

fn num(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

impl Reader {
    pub fn new(api: Api) -> Reader {
        Reader { api, done: false, any: false, usage: Usage::default() }
    }

    fn count(&mut self, u: &Value) {
        let input = num(u, "input_tokens").max(num(u, "prompt_tokens"))
            + num(u, "cache_read_input_tokens")
            + num(u, "cache_creation_input_tokens");
        // Anthropic counts what it remembered apart, OpenAI inside the input.
        let cached = num(u, "cache_read_input_tokens")
            .max(num(&u["prompt_tokens_details"], "cached_tokens"))
            .max(num(&u["input_tokens_details"], "cached_tokens"));
        self.usage.input = self.usage.input.max(input);
        self.usage.cached = self.usage.cached.max(cached);
        self.usage.output = self.usage.output.max(num(u, "output_tokens").max(num(u, "completion_tokens")));
    }

    pub fn take(&mut self, v: &Value) -> Step {
        let kind = v.get("type").and_then(Value::as_str).unwrap_or("");
        if kind == "error" || (kind.is_empty() && v.get("error").is_some_and(|e| !e.is_null())) {
            let t = v.to_string();
            let again = ["overloaded", "rate_limit", "timeout", "server_error", "api_error"].iter().any(|w| t.contains(w));
            return Step::Failed(t, again);
        }
        match self.api {
            Api::Anthropic => match kind {
                "message_start" => {
                    self.count(&v["message"]["usage"]);
                    Step::None
                }
                "content_block_delta" if v["delta"]["type"] == "text_delta" => {
                    Step::Text(v["delta"]["text"].as_str().unwrap_or("").to_string())
                }
                "message_delta" => {
                    self.count(&v["usage"]);
                    if v["delta"]["stop_reason"] == "refusal" { Step::Refused } else { Step::None }
                }
                "message_stop" => {
                    self.done = true;
                    Step::None
                }
                _ => Step::None,
            },
            Api::Responses => match kind {
                "response.output_text.delta" => Step::Text(v["delta"].as_str().unwrap_or("").to_string()),
                "response.refusal.done" => Step::Refused,
                "response.failed" => Step::Failed(v["response"].to_string(), false),
                "response.completed" | "response.incomplete" => {
                    self.count(&v["response"]["usage"]);
                    self.done = true;
                    Step::None
                }
                _ => Step::None,
            },
            _ => {
                if let Some(u) = v.get("usage").filter(|u| u.is_object()) {
                    self.count(u);
                }
                let c = &v["choices"][0];
                if c["finish_reason"] == "content_filter" {
                    return Step::Refused;
                }
                match c["delta"]["content"].as_str() {
                    Some(t) => Step::Text(t.to_string()),
                    None => Step::None,
                }
            }
        }
    }
}

/// A reply that was not streamed.
pub fn whole(api: Api, v: &Value) -> (String, Usage) {
    let mut r = Reader::new(api);
    r.count(&v["usage"]);
    let join = |list: &Value, key: &str| -> String {
        list.as_array()
            .map(|a| a.iter().filter_map(|b| b[key].as_str()).collect::<Vec<_>>().join(""))
            .unwrap_or_default()
    };
    let text = match api {
        Api::Anthropic => join(&v["content"], "text"),
        Api::Responses => v["output"]
            .as_array()
            .map(|o| o.iter().map(|i| join(&i["content"], "text")).collect::<Vec<_>>().join(""))
            .unwrap_or_default(),
        _ => v["choices"][0]["message"]["content"].as_str().unwrap_or("").to_string(),
    };
    (text, r.usage)
}

/// `/models` replies: `{"data":[{"id"}]}`, `{"models":[...]}` or a bare list.
pub fn model_list(text: &str) -> Option<Vec<Model>> {
    let v: Value = serde_json::from_str(text).ok()?;
    let list = v.get("data").or_else(|| v.get("models")).unwrap_or(&v).as_array()?;
    let mut out: Vec<Model> = list
        .iter()
        .filter_map(|m| {
            let id = m.as_str().or_else(|| m["id"].as_str()).or_else(|| m["name"].as_str())?;
            let id = id.strip_prefix("models/").unwrap_or(id);
            let name = m["display_name"].as_str().filter(|n| *n != id).map(str::to_string);
            let sees = m["architecture"]["input_modalities"]
                .as_array()
                .map(|a| a.iter().any(|x| x == "image"));
            Some(Model { id: id.to_string(), name, vision: sees, ..Default::default() })
        })
        .collect();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out.dedup_by(|a, b| a.id == b.id);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(api: Api, events: &[&str]) -> (String, bool, Usage) {
        let mut r = Reader::new(api);
        let mut text = String::new();
        for e in events {
            if let Step::Text(t) = r.take(&serde_json::from_str(e).unwrap()) {
                text += &t;
            }
        }
        (text, r.done, r.usage)
    }

    #[test]
    fn every_format_gives_the_same_text() {
        let a = read(Api::Anthropic, &[
            r#"{"type":"message_start","message":{"usage":{"input_tokens":5,"cache_read_input_tokens":20,"output_tokens":1}}}"#,
            r#"{"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"hm"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":"click 1"}}"#,
            r#"{"type":"content_block_delta","index":1,"delta":{"type":"text_delta","text":" 2\n"}}"#,
            r#"{"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":9}}"#,
            r#"{"type":"message_stop"}"#,
        ]);
        assert_eq!(a, ("click 1 2\n".into(), true, Usage { input: 25, cached: 20, output: 9 }));
        let r = read(Api::Responses, &[
            r#"{"type":"response.created","response":{}}"#,
            r#"{"type":"response.output_text.delta","delta":"click 1 2\n"}"#,
            r#"{"type":"response.completed","response":{"usage":{"input_tokens":25,"input_tokens_details":{"cached_tokens":20},"output_tokens":9}}}"#,
        ]);
        assert_eq!(r, a);
        let c = read(Api::Chat, &[
            r#"{"choices":[{"delta":{"role":"assistant","content":""}}]}"#,
            r#"{"choices":[{"delta":{"content":"click 1 2\n"},"finish_reason":null}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":25,"prompt_tokens_details":{"cached_tokens":20},"completion_tokens":9}}"#,
        ]);
        assert_eq!((c.0, c.2), (a.0, a.2));
    }

    #[test]
    fn a_refused_setting_is_dropped_once() {
        let mut l = Learned::default();
        assert!(adapt("Unsupported parameter: 'max_completion_tokens'", Api::Chat, &mut l));
        assert_eq!(l.limit, Some(LimitField::MaxTokens));
        assert!(adapt("unknown field reasoning_effort", Api::Chat, &mut l));
        assert!(!adapt("unknown field reasoning_effort", Api::Chat, &mut l));
        let b = body(Api::Chat, "m", &Ask { max_tokens: 9, ..Default::default() }, &l);
        assert_eq!(b["max_tokens"], 9);
        assert!(b.get("reasoning_effort").is_none() && b.get("max_completion_tokens").is_none());
        assert!(!adapt("the image is too large", Api::Chat, &mut l));
    }

    #[test]
    fn errors_inside_a_stream_are_noticed() {
        let mut r = Reader::new(Api::Anthropic);
        let v = json!({"type": "error", "error": {"type": "overloaded_error", "message": "Overloaded"}});
        assert!(matches!(r.take(&v), Step::Failed(_, true)));
        let mut r = Reader::new(Api::Chat);
        assert!(matches!(r.take(&json!({"error": {"message": "nope"}})), Step::Failed(_, false)));
        let v = json!({"type": "message_delta", "delta": {"stop_reason": "refusal"}});
        assert!(matches!(Reader::new(Api::Anthropic).take(&v), Step::Refused));
    }

    #[test]
    fn model_lists_come_in_several_shapes() {
        let ids = |t: &str| model_list(t).unwrap().into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(ids(r#"{"data":[{"id":"b"},{"id":"a"},{"id":"a"}]}"#), ["a", "b"]);
        assert_eq!(ids(r#"{"models":[{"name":"models/gemini-x"}]}"#), ["gemini-x"]);
        assert_eq!(ids(r#"["one"]"#), ["one"]);
        assert!(model_list("<html>").is_none());
    }
}
