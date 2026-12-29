//! Talking to models. One request shape (`Ask`), three wire formats, and one
//! stream of text deltas back. What an endpoint refuses is learned from its
//! own error and not sent again (`Learned`).

pub mod catalog;
pub mod claude_code;
pub mod probe;
mod sse;
mod wire;

use std::time::Duration;

use futures_util::StreamExt;
use reqwest::StatusCode;
use serde_json::Value;

use crate::config::{Api, Endpoint, LimitField, Model, Thinking};

#[derive(Clone, Debug, Default)]
pub struct Ask {
    pub system: String,
    pub text: String,
    /// JPEG pictures, sent before the text.
    pub images: Vec<Vec<u8>>,
    pub thinking: Thinking,
    pub max_tokens: u32,
    /// A small question beside the work, with rules of its own.
    pub aside: bool,
}

impl Ask {
    /// About how many tokens it is, for an endpoint that does not say.
    pub fn weight(&self) -> u64 {
        (self.system.len() + self.text.len()) as u64 / 4 + self.images.len() as u64 * 1600
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// No key, or the endpoint refused it.
    Key,
    /// Wrong address, unknown model, or unsupported format.
    NotFound,
    RateLimit,
    /// The model declined.
    Refused,
    /// The user's own spending limit.
    Limit,
    /// Worth trying again: overload, a dropped connection.
    Temporary,
    Other,
}

#[derive(Clone, Debug)]
pub struct Error {
    pub kind: Kind,
    pub message: String,
    pub retry_after: Option<Duration>,
}

impl Error {
    pub fn new(kind: Kind, message: impl Into<String>) -> Error {
        Error { kind, message: message.into(), retry_after: None }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

/// What this call found out about the model, to be saved with it.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Learned {
    pub api: Option<Api>,
    pub no_effort: bool,
    pub limit: Option<LimitField>,
}

impl Learned {
    pub fn of(m: &Model) -> Learned {
        Learned { api: m.api, no_effort: m.no_effort, limit: m.limit }
    }
    pub fn save_to(&self, m: &mut Model) -> bool {
        let before = Learned::of(m);
        m.api = self.api;
        m.no_effort = self.no_effort;
        m.limit = self.limit;
        before != *self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Usage {
    /// All of it, with `cached`.
    pub input: u64,
    /// The part the endpoint still had from before.
    pub cached: u64,
    pub output: u64,
}

/// One endpoint with its key, ready to be asked.
#[derive(Clone)]
pub struct Line {
    pub client: reqwest::Client,
    pub endpoint: Endpoint,
    pub key: Option<String>,
}

pub fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(10))
        // A stream may pause while the model thinks.
        .read_timeout(Duration::from_secs(120))
        // The key must not follow a redirect to another address.
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("Breeze/0.1")
        .build()
        .expect("TLS is part of Windows")
}

/// The address without a trailing slash or a pasted-in route.
pub fn tidy_base(url: &str) -> String {
    let mut s = url.trim().trim_end_matches('/').to_string();
    for route in ["/chat/completions", "/responses", "/messages", "/models"] {
        if let Some(cut) = s.strip_suffix(route) {
            s = cut.trim_end_matches('/').to_string();
        }
    }
    if !s.is_empty() && !s.contains("://") {
        let host = s.split(['/', ':']).next().unwrap_or("");
        let local = is_local_host(host);
        s = format!("{}://{s}", if local { "http" } else { "https" });
    }
    s
}

fn is_local_host(host: &str) -> bool {
    let h = host.trim_matches(['[', ']']);
    h == "localhost" || h.ends_with(".localhost") || h == "::1" || h.starts_with("127.")
}

/// The address is this PC.
pub fn is_local(url: &str) -> bool {
    reqwest::Url::parse(&tidy_base(url)).is_ok_and(|u| is_local_host(u.host_str().unwrap_or("")))
}

/// True when a key would travel unencrypted to another computer.
pub fn is_exposed(url: &str) -> bool {
    match reqwest::Url::parse(&tidy_base(url)) {
        Ok(u) => u.scheme() == "http" && !is_local_host(u.host_str().unwrap_or("")),
        Err(_) => false,
    }
}

impl Line {
    pub fn check(&self) -> Result<(), Error> {
        // A program on this PC has no address.
        if self.endpoint.api == Api::ClaudeCode {
            return Ok(());
        }
        let base = tidy_base(&self.endpoint.base_url);
        match reqwest::Url::parse(&base) {
            Ok(u) if matches!(u.scheme(), "http" | "https") => {}
            _ => return Err(Error::new(Kind::NotFound, "The endpoint's address is not a web address.")),
        }
        if is_exposed(&base) && !self.endpoint.allow_http {
            return Err(Error::new(
                Kind::Other,
                "This address is not encrypted (http), so the key and your screen could be read on the way. Use https, or allow it in the endpoint's settings.",
            ));
        }
        Ok(())
    }

    /// Addresses to try: as written, then with `/v1` when no version is in it.
    pub fn bases(&self) -> Vec<String> {
        let base = tidy_base(&self.endpoint.base_url);
        let path = reqwest::Url::parse(&base).map(|u| u.path().to_string()).unwrap_or_default();
        let versioned = path.split('/').any(|p| {
            p.strip_prefix('v').is_some_and(|r| r.chars().next().is_some_and(|c| c.is_ascii_digit()))
        });
        if versioned { vec![base] } else { vec![format!("{base}/v1"), base] }
    }

    /// Never let a key show in a message.
    pub(crate) fn scrub(&self, text: &str) -> String {
        let mut t = text.to_string();
        if let Some(k) = self.key.as_deref().filter(|k| k.len() >= 6) {
            t = t.replace(k, "[key]");
        }
        for (_, v) in &self.endpoint.headers {
            if v.len() >= 12 {
                t = t.replace(v.as_str(), "[header]");
            }
        }
        t
    }

    /// Error text from a reply body, short and without secrets.
    fn reason(&self, body: &str) -> String {
        let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
        let e = v.get("error").unwrap_or(&v);
        let text = e
            .get("message")
            .and_then(Value::as_str)
            .or_else(|| e.as_str())
            .or_else(|| v.get("detail").and_then(Value::as_str))
            .or_else(|| v.get("message").and_then(Value::as_str))
            .map(str::to_string)
            .unwrap_or_else(|| if body.trim_start().starts_with('<') { String::new() } else { body.to_string() });
        let one: String = self.scrub(&text).split_whitespace().collect::<Vec<_>>().join(" ");
        one.chars().take(300).collect()
    }

    fn http_error(&self, status: StatusCode, retry_after: Option<Duration>, body: &str) -> Error {
        let why = self.reason(body);
        let tail = if why.is_empty() { String::new() } else { format!(" It said: {why}") };
        let name = &self.endpoint.name;
        let (kind, lead) = match status.as_u16() {
            401 | 403 => (Kind::Key, format!("{name} refused the key ({status}).")),
            404 | 405 => (Kind::NotFound, format!("{name} does not know this model or route ({status}).")),
            429 => (Kind::RateLimit, format!("{name} is limiting requests right now.")),
            300..=399 => (Kind::NotFound, format!("{name} answered with a redirect. Use the final address.")),
            408 | 500..=599 => (Kind::Temporary, format!("{name} had a problem ({status}).")),
            _ => (Kind::Other, format!("{name} refused the request ({status}).")),
        };
        Error { kind, message: lead + &tail, retry_after }
    }

    fn send_error(&self, e: reqwest::Error) -> Error {
        let name = &self.endpoint.name;
        let text = if e.is_connect() {
            format!("Breeze could not reach {name}. Check the address and your connection.")
        } else if e.is_timeout() {
            format!("{name} took too long to answer.")
        } else {
            format!("The connection to {name} broke: {}", self.scrub(&e.without_url().to_string()))
        };
        Error::new(Kind::Temporary, text)
    }

    /// Stream one answer. `on_text` gets each piece as it arrives. `learned`
    /// starts from what is known about the model and is updated in place.
    pub async fn stream(
        &self,
        model: &str,
        ask: &Ask,
        learned: &mut Learned,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<Usage, Error> {
        self.check()?;
        if self.endpoint.api == Api::ClaudeCode {
            return claude_code::stream(model, self.endpoint.use_key, ask, on_text).await;
        }
        let fixed = (self.endpoint.api != Api::Auto).then_some(self.endpoint.api).or(learned.api);
        let apis = match fixed {
            Some(a) => vec![a],
            None => catalog::api_order(model),
        };
        let mut first_miss: Option<Error> = None;
        for api in apis {
            for base in self.bases() {
                match self.try_one(api, &base, model, ask, learned, on_text).await {
                    Ok(u) => {
                        learned.api = Some(api);
                        return Ok(u);
                    }
                    // Not this route or format: the next one may work.
                    Err(e) if e.kind == Kind::NotFound => {
                        first_miss.get_or_insert(e);
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Err(first_miss.unwrap_or_else(|| Error::new(Kind::NotFound, "The endpoint did not answer.")))
    }

    async fn try_one(
        &self,
        api: Api,
        base: &str,
        model: &str,
        ask: &Ask,
        learned: &mut Learned,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<Usage, Error> {
        // Each refused setting is dropped once, then the request is repeated.
        for _ in 0..4 {
            let body = wire::body(api, model, ask, learned);
            let req = self.headers(self.client.post(format!("{base}{}", wire::route(api))), api).json(&body);
            let res = req.send().await.map_err(|e| self.send_error(e))?;
            let status = res.status();
            if !status.is_success() {
                let retry = res
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok()?.parse::<u64>().ok())
                    .map(Duration::from_secs);
                let text = res.text().await.unwrap_or_default();
                if matches!(status.as_u16(), 400 | 422) && wire::adapt(&text, api, learned) {
                    continue;
                }
                return Err(self.http_error(status, retry, &text));
            }
            return self.read(api, res, on_text).await;
        }
        Err(Error::new(Kind::Other, format!("{} kept refusing the request's settings.", self.endpoint.name)))
    }

    async fn read(
        &self,
        api: Api,
        res: reqwest::Response,
        on_text: &mut (dyn FnMut(&str) + Send),
    ) -> Result<Usage, Error> {
        let kind = res.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        if kind.starts_with("application/json") {
            // The endpoint ignored `stream`: take the whole answer at once.
            let v: Value = res.json().await.map_err(|e| self.send_error(e))?;
            let (text, usage) = wire::whole(api, &v);
            if text.is_empty() {
                return Err(Error::new(Kind::Other, format!("{} sent an empty answer. {}", self.endpoint.name, self.reason(&v.to_string()))));
            }
            on_text(&text);
            return Ok(usage);
        }
        if kind.starts_with("text/html") {
            return Err(Error::new(Kind::NotFound, format!("{} answered with a web page, not an API reply. Check the address.", self.endpoint.name)));
        }
        let mut out = wire::Reader::new(api);
        let mut events = sse::Events::default();
        let mut stream = res.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| self.send_error(e))?;
            for data in events.feed(&chunk) {
                self.event(&mut out, &data, on_text)?;
            }
            if out.done {
                return Ok(out.usage);
            }
        }
        if let Some(data) = events.finish() {
            self.event(&mut out, &data, on_text)?;
        }
        if out.done || out.any {
            return Ok(out.usage);
        }
        Err(Error::new(Kind::Temporary, format!("{} ended the answer before it began.", self.endpoint.name)))
    }

    fn event(&self, out: &mut wire::Reader, data: &str, on_text: &mut (dyn FnMut(&str) + Send)) -> Result<(), Error> {
        if data == "[DONE]" {
            out.done = true;
            return Ok(());
        }
        let Ok(v) = serde_json::from_str::<Value>(data) else { return Ok(()) };
        match out.take(&v) {
            wire::Step::Text(t) => {
                if !t.is_empty() {
                    out.any = true;
                    on_text(&t);
                }
                Ok(())
            }
            wire::Step::None => Ok(()),
            wire::Step::Refused => Err(Error::new(Kind::Refused, "The model declined this request.")),
            wire::Step::Failed(why, temporary) => Err(Error::new(
                if temporary { Kind::Temporary } else { Kind::Other },
                format!("{}: {}", self.endpoint.name, self.reason(&why)),
            )),
        }
    }

    pub(crate) fn headers(&self, mut r: reqwest::RequestBuilder, api: Api) -> reqwest::RequestBuilder {
        let official = self.endpoint.base_url.contains("://api.anthropic.com");
        if let Some(k) = &self.key {
            // Anthropic takes x-api-key; most gateways in front of it take
            // either header, so a custom address gets both.
            if api == Api::Anthropic {
                r = r.header("x-api-key", k);
            }
            if api != Api::Anthropic || !official {
                r = r.bearer_auth(k);
            }
        }
        if api == Api::Anthropic {
            let version = if official { "2026-10-21" } else { "2023-06-01" };
            r = r.header("anthropic-version", version);
        }
        for (k, v) in &self.endpoint.headers {
            r = r.header(k.trim(), v.trim());
        }
        r
    }

    /// The endpoint's model list.
    pub async fn models(&self) -> Result<Vec<Model>, Error> {
        self.check()?;
        if self.endpoint.api == Api::ClaudeCode {
            return claude_code::models(self.endpoint.use_key).await;
        }
        let mut last = None;
        let first = if self.endpoint.api == Api::Anthropic { Api::Anthropic } else { Api::Chat };
        for api in [first, Api::Anthropic] {
            for base in self.bases() {
                let limit = if base.contains("://api.anthropic.com") { "?limit=1000" } else { "" };
                let req = self.headers(self.client.get(format!("{base}/models{limit}")), api);
                let res = match req.timeout(Duration::from_secs(20)).send().await {
                    Ok(r) => r,
                    Err(e) => return Err(self.send_error(e)),
                };
                let status = res.status();
                let text = res.text().await.unwrap_or_default();
                if status.is_success()
                    && let Some(list) = wire::model_list(&text)
                {
                    return Ok(list);
                }
                last = Some(if status.is_success() {
                    Error::new(Kind::NotFound, format!("{} did not send a model list.", self.endpoint.name))
                } else {
                    self.http_error(status, None, &text)
                });
            }
            if first == Api::Anthropic {
                break;
            }
        }
        Err(last.unwrap_or_else(|| Error::new(Kind::Other, "The endpoint has no address.")))
    }

    /// Start a GPT-Live session: the body holds the session and the WebRTC
    /// offer, the answer to the offer comes back.
    pub async fn live(&self, body: &Value) -> Result<String, Error> {
        self.check()?;
        let mut miss = None;
        for base in self.bases() {
            let req = self.headers(self.client.post(format!("{base}/live/sessions")), Api::Chat).json(body);
            let res = req.timeout(Duration::from_secs(20)).send().await.map_err(|e| self.send_error(e))?;
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            if status.is_success() {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                return match v["transport"]["sdp"].as_str() {
                    Some(sdp) => Ok(sdp.to_string()),
                    None => Err(Error::new(Kind::Other, format!("{} did not answer the voice connection the way GPT-Live does.", self.endpoint.name))),
                };
            }
            let e = self.http_error(status, None, &text);
            if e.kind != Kind::NotFound {
                return Err(e);
            }
            miss.get_or_insert(e);
        }
        Err(miss.unwrap())
    }

    /// Where Gemini Live listens on this endpoint. The key is part of it, as
    /// Google wants it: never show this address.
    pub fn gemini_socket(&self) -> Result<String, Error> {
        self.check()?;
        let base = tidy_base(&self.endpoint.base_url);
        let mut u = reqwest::Url::parse(&base).map_err(|_| Error::new(Kind::NotFound, "The endpoint's address is not a web address."))?;
        let scheme = if u.scheme() == "http" { "ws" } else { "wss" };
        let _ = u.set_scheme(scheme);
        u.set_path("/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent");
        u.set_query(None);
        if let Some(k) = &self.key {
            u.query_pairs_mut().append_pair("key", k);
        }
        Ok(u.to_string())
    }

    /// Speech to text through `/audio/transcriptions`.
    pub async fn transcribe(&self, model: &str, wav: Vec<u8>, language: &str) -> Result<String, Error> {
        self.check()?;
        let mut miss = None;
        for base in self.bases() {
            let file = reqwest::multipart::Part::bytes(wav.clone())
                .file_name("speech.wav")
                .mime_str("audio/wav")
                .map_err(|e| self.send_error(e))?;
            let mut form = reqwest::multipart::Form::new().part("file", file).text("model", model.to_string());
            if let Some(l) = language.split('-').next().filter(|l| l.len() == 2) {
                form = form.text("language", l.to_string());
            }
            let req = self.headers(self.client.post(format!("{base}/audio/transcriptions")), Api::Chat).multipart(form);
            let res = req.timeout(Duration::from_secs(30)).send().await.map_err(|e| self.send_error(e))?;
            let status = res.status();
            let text = res.text().await.unwrap_or_default();
            if status.is_success() {
                let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                return Ok(v.get("text").and_then(Value::as_str).unwrap_or(&text).trim().to_string());
            }
            let e = self.http_error(status, None, &text);
            if e.kind != Kind::NotFound {
                return Err(e);
            }
            miss.get_or_insert(e);
        }
        Err(miss.unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_tidied() {
        for (typed, want) in [
            (" https://host.example/v1/ ", "https://host.example/v1"),
            ("https://host.example/v1/chat/completions", "https://host.example/v1"),
            ("host.example/api", "https://host.example/api"),
            ("localhost:4000", "http://localhost:4000"),
            ("127.0.0.1:1234/v1/models", "http://127.0.0.1:1234/v1"),
        ] {
            assert_eq!(tidy_base(typed), want);
        }
    }

    #[test]
    fn plain_http_to_another_computer_is_exposed() {
        assert!(is_exposed("http://10.0.0.5:4000/v1"));
        assert!(is_exposed("http://localhost.evil.example"));
        assert!(!is_exposed("http://localhost:4000"));
        assert!(!is_exposed("http://127.0.0.1:4000"));
        assert!(!is_exposed("https://host.example"));
    }

    fn line(base: &str) -> Line {
        Line {
            client: client(),
            endpoint: Endpoint { name: "Test".into(), base_url: base.into(), ..Default::default() },
            key: Some("sk-secret-value".into()),
        }
    }

    #[test]
    fn a_version_is_added_only_when_missing() {
        assert_eq!(line("https://a.example").bases(), ["https://a.example/v1", "https://a.example"]);
        assert_eq!(line("https://a.example/v1beta/openai").bases(), ["https://a.example/v1beta/openai"]);
        assert_eq!(line("https://a.example/vault").bases().len(), 2);
    }

    #[test]
    fn gemini_live_is_found_next_to_the_chat_address() {
        let u = line("https://generativelanguage.googleapis.com/v1beta/openai").gemini_socket().unwrap();
        assert_eq!(u, "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key=sk-secret-value");
        assert!(line("http://localhost:9/v1").gemini_socket().unwrap().starts_with("ws://localhost:9/ws/"));
    }

    #[test]
    fn a_key_never_shows_in_an_error() {
        let l = line("https://a.example");
        let e = l.http_error(StatusCode::UNAUTHORIZED, None, r#"{"error":{"message":"bad key sk-secret-value"}}"#);
        assert_eq!(e.kind, Kind::Key);
        assert!(!e.message.contains("secret"), "{}", e.message);
    }
}
