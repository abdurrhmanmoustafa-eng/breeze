//! A small stand-in for a model endpoint: scripted answers over real HTTP.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Speaks {
    Chat,
    Responses,
    Anthropic,
}

pub struct Seen {
    pub path: String,
    pub headers: String,
    pub body: Value,
}

impl Seen {
    /// The text part of the user message, in any format.
    pub fn text(&self) -> String {
        let m = if self.body["input"].is_array() { &self.body["input"][0] } else { self.body["messages"].as_array().unwrap().last().unwrap() };
        match &m["content"] {
            Value::String(s) => s.clone(),
            v => v.as_array().unwrap().iter().filter_map(|p| p["text"].as_str()).collect::<Vec<_>>().join(""),
        }
    }
    pub fn pictures(&self) -> usize {
        self.body.to_string().matches("/9j/").count()
    }
}

pub struct Mock {
    pub url: String,
    pub seen: Arc<Mutex<Vec<Seen>>>,
}

/// `answer(n, request)`: the text of the n-th answer. `|` in it is a pause of
/// 150 ms. `refuse`: parameter names that get a 400.
pub async fn serve(speaks: Speaks, refuse: &'static [&'static str], answer: impl Fn(usize, &Seen) -> String + Send + Sync + 'static) -> Mock {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let (log, answer) = (seen.clone(), Arc::new(answer));
    let count = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let (log, answer, count) = (log.clone(), answer.clone(), count.clone());
            tokio::spawn(async move {
                let _ = one(s, speaks, refuse, log, answer, count).await;
            });
        }
    });
    Mock { url, seen }
}

async fn one(
    mut s: TcpStream,
    speaks: Speaks,
    refuse: &[&str],
    log: Arc<Mutex<Vec<Seen>>>,
    answer: Arc<impl Fn(usize, &Seen) -> String>,
    count: Arc<std::sync::atomic::AtomicUsize>,
) -> std::io::Result<()> {
    let mut buf = vec![];
    let mut tmp = [0u8; 65536];
    let (head, body) = loop {
        let n = s.read(&mut tmp).await?;
        if n == 0 {
            return Ok(());
        }
        buf.extend_from_slice(&tmp[..n]);
        let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let head = String::from_utf8_lossy(&buf[..i]).to_string();
        let len = head
            .lines()
            .find_map(|l| l.to_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
            .unwrap_or(0);
        while buf.len() < i + 4 + len {
            let n = s.read(&mut tmp).await?;
            buf.extend_from_slice(&tmp[..n]);
        }
        break (head, buf[i + 4..i + 4 + len].to_vec());
    };
    let path = head.split(' ').nth(1).unwrap_or("").to_string();
    let plain = async |s: &mut TcpStream, code: &str, v: Value| {
        let t = v.to_string();
        s.write_all(format!("HTTP/1.1 {code}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{t}", t.len()).as_bytes()).await
    };
    if path.ends_with("/models") {
        return plain(&mut s, "200 OK", json!({"data": [{"id": "claude-fable-5-2"}, {"id": "gpt-6.3-astra"}, {"id": "text-embedding-9"}]})).await;
    }
    let route = match speaks {
        Speaks::Chat => "/v1/chat/completions",
        Speaks::Responses => "/v1/responses",
        Speaks::Anthropic => "/v1/messages",
    };
    let req = Seen { path: path.clone(), headers: head, body: serde_json::from_slice(&body).unwrap_or(Value::Null) };
    if path != route {
        return plain(&mut s, "404 Not Found", json!({"error": {"message": "no such route"}})).await;
    }
    if let Some(p) = refuse.iter().find(|p| req.body.get(**p).is_some()) {
        return plain(&mut s, "400 Bad Request", json!({"error": {"message": format!("Unsupported parameter: '{p}'")}})).await;
    }
    let n = count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    let text = answer(n, &req);
    log.lock().unwrap().push(req);
    if let Some(code) = text.strip_prefix("HTTP ") {
        return plain(&mut s, code, json!({"error": {"message": "mock says no"}})).await;
    }
    s.write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n").await?;
    let send = |v: Value| format!("event: x\ndata: {v}\n\n");
    if speaks == Speaks::Anthropic {
        s.write_all(send(json!({"type": "message_start", "message": {"usage": {"input_tokens": 3}}})).as_bytes()).await?;
    }
    for (i, part) in text.split('|').enumerate() {
        if i > 0 {
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        // Small pieces, cut in the middle of lines.
        for piece in part.chars().collect::<Vec<_>>().chunks(7) {
            let t: String = piece.iter().collect();
            let v = match speaks {
                Speaks::Chat => json!({"choices": [{"delta": {"content": t}}]}),
                Speaks::Responses => json!({"type": "response.output_text.delta", "delta": t}),
                Speaks::Anthropic => json!({"type": "content_block_delta", "delta": {"type": "text_delta", "text": t}}),
            };
            s.write_all(send(v).as_bytes()).await?;
        }
        s.flush().await?;
    }
    let end = match speaks {
        Speaks::Chat => "data: [DONE]\n\n".to_string(),
        Speaks::Responses => send(json!({"type": "response.completed", "response": {"usage": {"input_tokens": 3, "output_tokens": 4}}})),
        Speaks::Anthropic => send(json!({"type": "message_stop"})),
    };
    s.write_all(end.as_bytes()).await
}
