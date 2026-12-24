//! Short, unmistakable requests that need no model: "open Paint", "scroll
//! down", "undo". The idea and phrase rules come from Freefall's
//! `instant.py`. Anything longer goes to the model.

use std::sync::OnceLock;

use freefall_lines::commands::quote;
use regex::Regex;

#[derive(Clone, Debug, PartialEq)]
pub enum Instant {
    /// Command lines, run through the same checks as a model's.
    Lines(Vec<String>),
    /// Remove the drawings.
    Clear,
    Stop,
}

struct Res {
    polite: Regex,
    tasky: Regex,
    open: Regex,
    scroll: Regex,
    key: Regex,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    R.get_or_init(|| {
        let r = |s: &str| Regex::new(&format!("(?i){s}")).expect("a fixed pattern");
        Res {
            polite: r(r"^(please|hey|ok|okay|breeze|can you|could you|hi)[\s,]+"),
            tasky: r(r"\b(and|then|in|into|on|to|with|for|from|at|about|after|before|until|so|that|which|if|my|a|an|new|latest|last)\b|[,;:!?@]"),
            open: r(r"^(?:open|launch|start|switch to|go to)\s+(?:the\s+)?([\w .'&+-]{2,40}?)(?:\s+app)?$"),
            scroll: r(r"^scroll\s+(up|down)(?:\s+(a (?:little )?bit|a little|a lot|more))?$"),
            key: r(r"^press\s+([\w]+(?:\s*\+\s*[\w]+){0,3})$"),
        }
    })
}

/// "stop", "wait stop", "cancel that": must work on half-heard speech too.
pub fn is_stop(text: &str) -> bool {
    let t = squash(text);
    ["stop", "stop it", "stop now", "stop that", "stop stop", "wait stop", "no stop", "breeze stop", "stop breeze", "cancel", "cancel that", "cancel it", "abort"]
        .contains(&t.as_str())
}

/// A spoken or typed answer to a yes/no question.
pub fn yes_no(text: &str) -> Option<bool> {
    let t = squash(text);
    let yes = ["yes", "yeah", "yep", "yup", "sure", "ok", "okay", "yes please", "go ahead", "yes go ahead", "do it", "yes do it", "confirm", "allow", "send it", "yes send it", "sure go ahead"];
    let no = ["no", "nope", "nah", "no thanks", "don t", "dont", "do not", "cancel", "no don t", "not now", "stop", "deny", "don t do it"];
    if yes.contains(&t.as_str()) {
        Some(true)
    } else if no.contains(&t.as_str()) {
        Some(false)
    } else {
        None
    }
}

pub fn squash(text: &str) -> String {
    let s: String = text.to_lowercase().chars().map(|c| if c.is_alphanumeric() { c } else { ' ' }).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn read(text: &str, browser: bool, screen: (i64, i64)) -> Option<Instant> {
    let r = res();
    let mut t = text.trim().trim_end_matches(['.', '!']).trim().to_string();
    if is_stop(&t) {
        return Some(Instant::Stop);
    }
    while let Some(m) = r.polite.find(&t) {
        t = t[m.end()..].to_string();
    }
    if let Some(s) = t.strip_suffix(" please") {
        t = s.to_string();
    }
    let low = squash(&t);
    let lines = |l: &str| Some(Instant::Lines(vec![l.to_string()]));
    match low.as_str() {
        "clear" | "clear it" | "clear that" | "clear the screen" | "clear screen" | "clear everything" | "clear the drawings" | "clear drawings"
        | "remove the drawings" | "erase everything" | "clear all" => return Some(Instant::Clear),
        "undo" | "undo that" => return lines("press ctrl+z"),
        "redo" => return lines("press ctrl+y"),
        "next tab" if browser => return lines("press ctrl+tab"),
        "previous tab" if browser => return lines("press ctrl+shift+tab"),
        "new tab" | "open a new tab" if browser => return lines("press ctrl+t"),
        "go back" | "back" if browser => return lines("press alt+left"),
        "go forward" if browser => return lines("press alt+right"),
        "reload" | "refresh" | "reload the page" | "refresh the page" if browser => return lines("press ctrl+r"),
        "page down" => return lines("press pagedown"),
        "page up" => return lines("press pageup"),
        _ => {}
    }
    if let Some(c) = r.scroll.captures(&t) {
        let page = screen.1 as f64;
        let part = match c.get(2).map(|m| m.as_str().to_lowercase()) {
            Some(s) if s.contains("lot") => 1.7,
            Some(s) if s.contains("little") || s.contains("bit") => 0.25,
            _ => 0.6,
        };
        let dy = (page * part) as i64 * if c[1].eq_ignore_ascii_case("up") { -1 } else { 1 };
        return Some(Instant::Lines(vec![format!("scroll {} {} 0 {dy}", screen.0 / 2, screen.1 / 2)]));
    }
    if let Some(c) = r.key.captures(&t) {
        return Some(Instant::Lines(vec![format!("press {}", c[1].replace(' ', "").to_lowercase())]));
    }
    if let Some(c) = r.open.captures(&t)
        && !r.tasky.is_match(&c[1])
        && c[1].split_whitespace().count() <= 4
        // "open settings menu", "open the second one" need eyes.
        && !["menu", "tab", "file", "link", "email", "message", "one", "it", "this", "page", "folder", "window", "document"]
            .iter()
            .any(|w| c[1].to_lowercase().split_whitespace().any(|x| x == *w))
    {
        return Some(Instant::Lines(vec![format!("open {}", quote(&c[1]))]));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(t: &str) -> Option<String> {
        match read(t, true, (1920, 1080)) {
            Some(Instant::Lines(l)) => Some(l.join("|")),
            _ => None,
        }
    }

    #[test]
    fn plain_requests_skip_the_model() {
        assert_eq!(line("Open Paint.").as_deref(), Some("open \"Paint\""));
        assert_eq!(line("hey Breeze, open Visual Studio Code please").as_deref(), Some("open \"Visual Studio Code\""));
        assert_eq!(line("scroll down").as_deref(), Some("scroll 960 540 0 648"));
        assert_eq!(line("press ctrl + s").as_deref(), Some("press ctrl+s"));
        assert_eq!(line("undo").as_deref(), Some("press ctrl+z"));
        assert_eq!(read("clear the screen", false, (1, 1)), Some(Instant::Clear));
    }

    #[test]
    fn anything_with_more_to_it_goes_to_the_model() {
        for t in [
            "open paint and draw a cat",
            "open my latest email",
            "open the second link",
            "open the settings menu",
            "go to the end of this page",
            "scroll down until you see the price",
            "make that red",
            "what is this?",
        ] {
            assert_eq!(line(t), None, "{t}");
        }
        assert_eq!(read("go back", false, (1, 1)), None, "only a browser goes back with this key");
    }

    #[test]
    fn stop_and_yes_are_only_the_plain_words() {
        assert!(is_stop("Stop!") && is_stop("wait, stop") && is_stop("Cancel that."));
        assert!(!is_stop("stop the music") && !is_stop("find the bus stop"));
        assert_eq!(yes_no("Yes, go ahead."), Some(true));
        assert_eq!(yes_no("Don't."), Some(false));
        assert_eq!(yes_no("yes but change the name"), None);
    }
}
