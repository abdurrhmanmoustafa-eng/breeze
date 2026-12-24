//! Model text to commands, line by line as it streams. Freefall's parser
//! reads the pointer, keyboard and drawing lines; the few verbs Breeze adds
//! are read here.

use freefall_lines::commands::{Command, Elements, LineParser, NORM1000, PIXELS, Parsed, unquote};

use crate::config::Space;

#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Act(Command),
    /// `confirm "..."`: get the user's yes before what follows.
    Confirm(String),
    /// `ask "..."`: wait for the user's answer.
    Ask(String),
    /// `title "..."`: the short name shown in the bar.
    Title(String),
    /// `remember "..."`: keep for next time.
    Remember(String),
    /// `forget "..."`: drop a remembered line.
    Forget(String),
    /// `ignore`: this was not meant for Breeze.
    Ignore,
    /// `follow`: wait until the user has done the step just shown.
    Follow,
    /// `style size=1.5 color=red`: how captions look.
    Style { size: Option<f64>, color: Option<String> },
    /// `display 2`: look at another monitor.
    Display(u32),
    Rejected { raw: String, reason: String },
}

pub struct Grammar {
    parser: LineParser,
    buf: String,
    /// Inside a `<think>` block that some open models write into the answer.
    thinking: bool,
}

const TEXT_VERBS: [&str; 5] = ["confirm", "ask", "title", "remember", "forget"];

impl Grammar {
    pub fn new(width: u32, height: u32, space: Space, elements: Option<Elements>) -> Grammar {
        let space = if space == Space::Grid { NORM1000 } else { PIXELS };
        let parser = LineParser::new(Some(width as i64), Some(height as i64), space, elements, true)
            .expect("a frame always has a size");
        Grammar { parser, buf: String::new(), thinking: false }
    }

    pub fn feed(&mut self, chunk: &str) -> Vec<Item> {
        self.buf.push_str(chunk);
        let mut out = vec![];
        while let Some(i) = self.buf.find('\n') {
            let line: String = self.buf.drain(..=i).collect();
            self.line(line.trim_end(), &mut out);
        }
        out
    }

    /// The last line, when the text ended without a line break.
    pub fn finish(&mut self) -> Vec<Item> {
        let line = std::mem::take(&mut self.buf);
        let mut out = vec![];
        self.line(line.trim_end(), &mut out);
        out
    }

    /// Text that was not a command, for the "write commands only" reminder.
    pub fn prose(&self) -> String {
        self.parser.prose.join(" ")
    }

    fn line(&mut self, line: &str, out: &mut Vec<Item>) {
        let mut s = line.trim();
        if s.starts_with("<think") {
            self.thinking = true;
        }
        if self.thinking {
            let Some(i) = s.find("</think") else { return };
            self.thinking = false;
            s = s[i..].split_once('>').map_or("", |(_, rest)| rest).trim();
        }
        if s.is_empty() {
            return;
        }
        let bare = s.trim_start_matches(['-', '*', '`', ' ']).trim_end_matches('`').trim();
        let (verb, rest) = bare.split_once(|c: char| c.is_whitespace() || c == ':').unwrap_or((bare, ""));
        let rest = rest.trim();
        if TEXT_VERBS.contains(&verb) && rest.starts_with(['"', '\'', '“']) {
            let text = unquote(&rest.replace(['“', '”'], "\""));
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            let text: String = text.trim_matches('"').chars().take(400).collect();
            if text.is_empty() {
                out.push(Item::Rejected { raw: bare.into(), reason: format!("{verb} needs text") });
                return;
            }
            out.push(match verb {
                "confirm" => Item::Confirm(text),
                "ask" => Item::Ask(text),
                "title" => Item::Title(text.chars().take(48).collect()),
                "remember" => Item::Remember(text),
                _ => Item::Forget(text),
            });
            return;
        }
        match verb {
            "ignore" if rest.is_empty() => out.push(Item::Ignore),
            "follow" if rest.is_empty() => out.push(Item::Follow),
            "display" if rest.parse::<u32>().is_ok_and(|n| (1..=16).contains(&n)) => {
                out.push(Item::Display(rest.parse().unwrap()));
            }
            "style" if rest.contains('=') => out.push(style(bare, rest)),
            _ => out.extend(self.parser.feed(&format!("{s}\n")).into_iter().map(|p| match p {
                Parsed::Command(c) => Item::Act(c),
                Parsed::Rejected(r) => Item::Rejected { raw: r.raw, reason: r.reason },
            })),
        }
    }
}

fn style(raw: &str, rest: &str) -> Item {
    let (mut size, mut color) = (None, None);
    for part in rest.split_whitespace() {
        match part.split_once('=') {
            Some(("size", v)) => {
                size = match v {
                    "small" => Some(0.8),
                    "normal" => Some(1.0),
                    "big" | "large" => Some(1.5),
                    "huge" => Some(2.2),
                    v => v.parse::<f64>().ok().map(|n| n.clamp(0.6, 3.0)),
                }
            }
            Some(("color" | "colour", v)) if is_color(v) => color = Some(v.to_ascii_lowercase()),
            _ => {}
        }
    }
    if size.is_none() && color.is_none() {
        return Item::Rejected { raw: raw.into(), reason: "style takes size=1.5 and color=red or #RRGGBB".into() };
    }
    Item::Style { size, color }
}

fn is_color(v: &str) -> bool {
    let hex = v.strip_prefix('#').is_some_and(|h| h.len() == 6 && h.chars().all(|c| c.is_ascii_hexdigit()));
    hex || freefall_lines::draw::COLORS.contains(&v.to_ascii_lowercase().as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(text: &str) -> Vec<Item> {
        let mut g = Grammar::new(1920, 1080, Space::Pixels, None);
        // One character at a time: the worst way a stream can arrive.
        let mut out: Vec<Item> = text.chars().flat_map(|c| g.feed(&c.to_string())).collect();
        out.extend(g.finish());
        out
    }

    #[test]
    fn breeze_and_freefall_lines_mix() {
        let got = all("title \"Play 2048\"\nclick 10 20\n- confirm \"Send it to Sam?\"\nstyle size=big color=red\nignore");
        assert_eq!(got[0], Item::Title("Play 2048".into()));
        assert!(matches!(&got[1], Item::Act(c) if c.verb == "click" && c.int("y") == 20));
        assert_eq!(got[2], Item::Confirm("Send it to Sam?".into()));
        assert_eq!(got[3], Item::Style { size: Some(1.5), color: Some("red".into()) });
        assert_eq!(got[4], Item::Ignore);
    }

    #[test]
    fn prose_and_thoughts_are_not_commands() {
        assert_eq!(all("<think>\nclick 1 1\n</think>\nI will ask the user.\nAsk them nicely"), []);
        assert!(matches!(&all("<think>x</think>done \"ok\"")[..], [Item::Act(c)] if c.verb == "done"));
    }

    #[test]
    fn grid_positions_become_pixels() {
        let mut g = Grammar::new(1920, 1080, Space::Grid, None);
        let got = g.feed("click 500 500\n");
        assert!(matches!(&got[0], Item::Act(c) if (c.int("x"), c.int("y")) == (960, 540)));
    }

    #[test]
    fn a_point_off_the_screen_is_refused() {
        assert!(matches!(&all("click 5000 20")[..], [Item::Rejected { .. }]));
    }
}
