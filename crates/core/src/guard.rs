//! What Breeze may do by itself, what needs the user's yes, and what it never
//! does. The rules are code: a model, or text on a page that talks a model
//! into something, cannot switch them off.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use freefall_gate::rules::{self, Platform, Rules};
use freefall_lines::commands::Command;
use regex::Regex;

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    Go,
    /// Ask first: what is about to happen, and why it needs a yes.
    Ask { what: String, why: String },
    Never(String),
}

/// What the guard knows about the moment.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// The front app's program name without `.exe`, lower case.
    pub app: String,
    pub title: String,
    /// The control a click or press lands on: role and name.
    pub target: Option<(String, String)>,
    /// Title and text of the dialog that control sits in.
    pub dialog: Option<String>,
    /// Keyboard focus is in a password field.
    pub password: bool,
    /// Text typed since the last Return.
    pub typed: String,
    /// What the user asked for, all of it.
    pub request: String,
}

pub struct Guard {
    rules: Rules,
}

struct Words {
    send: Regex,
    delete: Regex,
    pay: Regex,
    install: Regex,
    harmless: Regex,
    close: Regex,
    dialog: Regex,
}

fn words() -> &'static Words {
    static W: OnceLock<Words> = OnceLock::new();
    W.get_or_init(|| {
        let r = |s: &str| Regex::new(&format!("(?i){s}")).expect("a fixed pattern");
        Words {
            send: r(r"^(send|post|publish|tweet|submit|reply all|send now|send message|send email|share now|go live|invite)\b"),
            delete: r(
                r"\b(delete|erase|empty (the )?(recycle bin|trash|bin)|discard|don.t save|format|factory reset|reset this pc|uninstall|remove (account|user|device)|permanently|wipe|unsubscribe|deactivate)\b",
            ),
            pay: r(
                r"\b(buy|pay|purchase|place (your )?order|order now|check ?out|subscribe|donate|transfer|send money|confirm (order|payment|booking|purchase)|book now|start (free )?trial|bid|swap|withdraw)\b",
            ),
            install: r(r"^(install|i agree|agree|accept (all|terms|and)|allow|grant|authorize|authorise|sign out|log out|shut ?down|restart)\b"),
            harmless: r(
                r"^(send feedback|sent|undo|format (painter|cells|text|options)|formatting|post(s|ed)\b|delete key|recently deleted|deleted items|payment methods|pay ?day|cancel|discard pile|sort|filter)",
            ),
            close: r(r"\b(close|quit|exit|cerrar|cierra)\b"),
            dialog: r(r"^(ok|yes|continue|confirm|proceed|remove|replace)$"),
        }
    })
}

/// Programs that run what is typed into them when Return is pressed.
const TERMINALS: &[&str] = &[
    "windowsterminal", "cmd", "powershell", "pwsh", "conhost", "openconsole", "wezterm-gui", "alacritty", "mintty",
    "putty", "kitty", "wt",
];
/// Programs where Return sends what was typed.
const CHATS: &[&str] = &[
    "teams", "ms-teams", "slack", "discord", "whatsapp", "whatsapp.root", "telegram", "signal", "messenger", "skype",
    "wechat", "viber", "zoom", "line",
];
/// The same, open in a browser: the page's title says so.
const CHAT_TITLES: &[&str] = &[
    "whatsapp", "messenger", "slack", "discord", "microsoft teams", "telegram web", "google chat", "instagram",
    "linkedin", "messages",
];
const BROWSERS: &[&str] = &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "zen", "chromium"];

fn sends_on_return(s: &Scene) -> bool {
    let title = s.title.to_lowercase();
    CHATS.contains(&s.app.as_str())
        || BROWSERS.contains(&s.app.as_str()) && CHAT_TITLES.iter().any(|t| title.contains(t))
}

fn short(s: &str, n: usize) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= n { one } else { one.chars().take(n - 1).collect::<String>() + "…" }
}

/// A field that asks for a number only its owner should enter.
fn secret_field(name: &str) -> bool {
    static F: OnceLock<Regex> = OnceLock::new();
    F.get_or_init(|| {
        Regex::new(
            r"(?i)\b(card ?(number|no\b|#)|(credit|debit) card|cvv2?|cvc2?|(card )?security (code|number)|(one.?time|verification|2fa|authentication) (pass)?code|passcode|social security|ssn|iban)\b|^(enter |your |card )*pin$",
        )
        .expect("a fixed pattern")
    })
    .is_match(name.trim())
}

/// Does `text`, typed after `before`, write out a payment card's number? The
/// issuer's prefix and the check digit keep order numbers and phones out.
fn has_card_number(before: &str, text: &str) -> bool {
    static N: OnceLock<Regex> = OnceLock::new();
    let runs = N.get_or_init(|| Regex::new(r"\d(?:[ -]?\d){14,}").expect("a fixed pattern"));
    let all = format!("{before}{text}");
    runs.find_iter(&all).filter(|m| m.end() > before.len()).any(|m| {
        let d: Vec<u32> = m.as_str().chars().filter_map(|c| c.to_digit(10)).collect();
        let head = |n: usize| d[..n].iter().fold(0, |a, x| a * 10 + x);
        let issued = match d.len() {
            15 => matches!(head(2), 34 | 37),
            16 => matches!(head(1), 4 | 6) || matches!(head(2), 35 | 51..=55) || (2221..=2720).contains(&head(4)),
            19 => matches!(head(1), 4 | 6),
            _ => false,
        };
        let sum: u32 = d.iter().rev().enumerate().map(|(i, x)| if i % 2 == 0 { *x } else { x * 2 / 10 + x * 2 % 10 }).sum();
        issued && sum % 10 == 0
    })
}

/// Why pressing a control with this name needs a yes.
fn risky(role: &str, name: &str, dialog: Option<&str>) -> Option<&'static str> {
    let w = words();
    let name = name.trim();
    // A long name is content (an email in a list), not a button's label.
    if name.is_empty() || name.chars().count() > 60 || matches!(role, "field" | "document" | "text" | "row") {
        return None;
    }
    if w.harmless.is_match(name) {
        return None;
    }
    let find = |t: &str| {
        if w.pay.is_match(t) {
            Some("it may spend money")
        } else if w.send.is_match(t) {
            Some("other people will see it")
        } else if w.delete.is_match(t) {
            Some("it may not be possible to undo")
        } else {
            None
        }
    };
    find(name)
        .or_else(|| w.install.is_match(name).then_some("it changes this PC or an account"))
        .or_else(|| w.dialog.is_match(name).then(|| dialog.and_then(find)).flatten())
}

/// Does a yes to `said` (the model's own question) cover `what` (the guard's)?
/// Only when it named the same kind of risk: a yes to "Continue?" must not
/// let a payment through.
pub fn covers(said: &str, what: &str) -> bool {
    static K: OnceLock<[Regex; 4]> = OnceLock::new();
    let kinds = K.get_or_init(|| {
        [
            r"(?i)\b(send|sent|post|publish|tweet|submit|reply|share|invite|message)\b",
            r"(?i)\b(delete|erase|empty|discard|don.t save|format|reset|uninstall|remove|wipe|unsubscribe|deactivate|close)\b",
            r"(?i)\b(buy|pay|purchase|order|check ?out|subscribe|donate|transfer|money|booking|book|trial|bid)\b",
            r"(?i)\b(install|agree|accept|allow|grant|authori[sz]e|sign out|log out|shut ?down|restart|run)\b",
        ]
        .map(|s| Regex::new(s).expect("a fixed pattern"))
    });
    // The guard's question starts with the act; the rest is the app's words.
    let act = what.split(" in ").next().unwrap_or(what);
    let needed: Vec<&Regex> = kinds.iter().filter(|k| k.is_match(act)).collect();
    !needed.is_empty() && needed.iter().all(|k| k.is_match(said))
}

fn as_rule(c: &Command) -> rules::Command {
    let text = |k: &str| c.args.get(k).and_then(|v| v.as_str()).map(str::to_string);
    rules::Command {
        verb: c.verb.clone(),
        text: matches!(c.verb.as_str(), "type" | "el_type").then(|| text("text")).flatten(),
        keys: c.args.get("keys").and_then(|v| v.as_array()).map(|a| {
            a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect()
        }),
        key: text("key"),
        modifier: c.args.get("modifier").and_then(|v| v.as_bool()),
    }
}

impl Default for Guard {
    fn default() -> Guard {
        Guard { rules: Rules::new(Platform::Windows) }
    }
}

impl Guard {
    pub fn check(&self, c: &Command, s: &Scene) -> Verdict {
        let verb = c.verb.as_str();
        let text = c.args.get("text").and_then(|v| v.as_str()).unwrap_or("");
        if matches!(verb, "type" | "el_type") {
            let into_password = s.password || s.target.as_ref().is_some_and(|(r, _)| r == "password");
            if into_password {
                return Verdict::Never("that is a password field: ask the user to type it themselves".into());
            }
            let field = s.target.as_ref().map_or("", |(_, name)| name.as_str());
            if has_card_number(&s.typed, text) || text.chars().any(|c| c.is_ascii_digit()) && secret_field(field) {
                return Verdict::Never("Breeze never types card numbers or codes: ask the user to type it themselves".into());
            }
        }
        if let Some(v) = self.rules.rule_check(&as_rule(c), &[]) {
            match v.action {
                rules::Action::Deny => return Verdict::Never(format!("Breeze never does this: {}", v.reason)),
                rules::Action::Confirm => {
                    if let Some(ask) = self.weigh(c, s, text, &v.reason) {
                        return ask;
                    }
                }
                rules::Action::Allow => {}
            }
        }
        match verb {
            "press" if has_return(c) => self.on_return(s),
            "click" | "double" | "el_press" => self.on_click(s),
            _ => Verdict::Go,
        }
    }

    /// Freefall's always-confirm rules, minus the cases where the user's own
    /// words or the app make the question pointless.
    fn weigh(&self, c: &Command, s: &Scene, text: &str, reason: &str) -> Option<Verdict> {
        if reason.starts_with("multiline text") {
            let terminal = TERMINALS.contains(&s.app.as_str());
            if !terminal && !sends_on_return(s) {
                return None;
            }
            let why = if terminal { "each line runs as a command" } else { "each line is sent as a message" };
            return Some(Verdict::Ask { what: format!("Type “{}”?", short(text, 160)), why: why.into() });
        }
        if reason.starts_with(rules::CLOSE_REASON) && words().close.is_match(&s.request) {
            return None;
        }
        let keys = c
            .args
            .get("keys")
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|k| k.as_str()).map(key_label).collect::<Vec<_>>().join("+"))
            .unwrap_or_default();
        let what = if keys.is_empty() { short(&c.raw, 160) } else { format!("Press {keys} in {}?", place(s)) };
        Some(Verdict::Ask { what, why: plain_reason(reason) })
    }

    fn on_return(&self, s: &Scene) -> Verdict {
        let typed = s.typed.trim();
        if TERMINALS.contains(&s.app.as_str()) {
            let what = if typed.is_empty() { "Press Enter in the terminal?".into() } else { format!("Run “{}”?", short(typed, 200)) };
            return Verdict::Ask { what, why: "it runs a command on this PC".into() };
        }
        if sends_on_return(s) && !typed.is_empty() {
            return Verdict::Ask {
                what: format!("Send “{}” in {}?", short(typed, 200), place(s)),
                why: "other people will see it".into(),
            };
        }
        self.on_click(s)
    }

    fn on_click(&self, s: &Scene) -> Verdict {
        let Some((role, name)) = &s.target else { return Verdict::Go };
        match risky(role, name, s.dialog.as_deref()) {
            Some(why) => {
                let what = match &s.dialog {
                    Some(d) => format!("Choose “{}” for “{}”?", short(name, 60), short(d, 140)),
                    None => format!("Click “{}” in {}?", short(name, 60), place(s)),
                };
                Verdict::Ask { what, why: why.into() }
            }
            None => Verdict::Go,
        }
    }
}

fn place(s: &Scene) -> String {
    let t = short(&s.title, 50);
    if t.is_empty() { "this app".into() } else { t }
}

fn has_return(c: &Command) -> bool {
    let keys: BTreeSet<&str> =
        c.args.get("keys").and_then(|v| v.as_array()).into_iter().flatten().filter_map(|k| k.as_str()).collect();
    keys == BTreeSet::from(["return"]) || keys == BTreeSet::from(["space"])
}

pub fn key_label(k: &str) -> String {
    match k {
        "control" | "rightcontrol" => "Ctrl".into(),
        "option" | "rightoption" => "Alt".into(),
        "cmd" | "rightcmd" => "Win".into(),
        "return" => "Enter".into(),
        "delete" => "Backspace".into(),
        "forwarddelete" => "Delete".into(),
        "escape" => "Esc".into(),
        k => {
            let mut c = k.chars();
            c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
        }
    }
}

fn plain_reason(r: &str) -> String {
    if r.starts_with(rules::CLOSE_REASON) {
        "unsaved work could be lost".into()
    } else if r.contains("Freefall") {
        "it starts another agent".into()
    } else {
        r.into()
    }
}

#[cfg(test)]
mod tests {
    use freefall_lines::commands::{Parsed, parse_line};

    use super::*;

    fn cmd(line: &str) -> Command {
        match parse_line(line, Some(1920), Some(1080), 0, None, true) {
            Some(Parsed::Command(c)) => c,
            other => panic!("{line}: {other:?}"),
        }
    }

    fn check(line: &str, s: Scene) -> Verdict {
        Guard::default().check(&cmd(line), &s)
    }

    fn on(role: &str, name: &str) -> Scene {
        Scene { app: "chrome".into(), title: "Inbox".into(), target: Some((role.into(), name.into())), ..Default::default() }
    }

    fn asks(v: Verdict) -> bool {
        matches!(v, Verdict::Ask { .. })
    }

    #[test]
    fn buttons_that_reach_other_people_money_or_files_ask() {
        for name in ["Send", "Send message", "Post", "Delete", "Empty Recycle Bin", "Place your order", "Buy now", "Pay £12.00", "Uninstall", "Don't save", "Install"] {
            assert!(asks(check("click 5 5", on("button", name))), "{name}");
        }
        for name in ["Reply", "Compose", "Sent", "Search", "Send feedback", "Formatting options", "Undo", "Posts", "Cancel", "Next"] {
            assert_eq!(check("click 5 5", on("button", name)), Verdict::Go, "{name}");
        }
    }

    #[test]
    fn card_numbers_and_codes_are_left_to_the_user() {
        let never = |line: &str, s: Scene| matches!(check(line, s), Verdict::Never(_));
        // Published test numbers of the card networks.
        for n in ["4242424242424242", "4242 4242 4242 4242", "5555-5555-5555-4444", "378282246310005", "2223003122003222"] {
            assert!(never(&format!(r#"type "{n}""#), on("field", "Notes")), "{n}");
        }
        // In two halves.
        assert!(never(r#"type " 4242 4242""#, Scene { typed: "4242 4242".into(), ..on("field", "Notes") }));
        for f in ["Card number", "CVC", "Security code", "PIN", "Verification code", "Debit card"] {
            assert!(never(r#"type "123""#, on("field", f)), "{f}");
        }
        // Order numbers, phones, dates, postcodes and names are fine.
        for (n, f) in [
            ("4242424242424241", "Order"),
            ("+44 7700 900123", "Phone"),
            ("2026-12-24 20:51", "Date"),
            ("560001", "PIN code"),
            ("Ada Lovelace", "Name on card"),
            ("9780306406157", "ISBN"),
        ] {
            assert_eq!(check(&format!(r#"type "{n}""#), on("field", f)), Verdict::Go, "{n}");
        }
        // Already written before: new words are not held back by it.
        assert_eq!(check(r#"type "hello""#, Scene { typed: "4242424242424242".into(), ..on("field", "Notes") }), Verdict::Go);
    }

    #[test]
    fn a_long_list_row_is_content_not_a_button() {
        let row = "Sam Lee, Delete the old files before Friday, please look at the attached plan and tell me";
        assert_eq!(check("click 5 5", on("link", row)), Verdict::Go);
        assert_eq!(check("click 5 5", on("field", "Delete")), Verdict::Go);
    }

    #[test]
    fn ok_means_what_its_dialog_says() {
        let mut s = on("button", "OK");
        assert_eq!(check("click 5 5", s.clone()), Verdict::Go);
        s.dialog = Some("Delete \"Report 12\"? This cannot be undone.".into());
        assert!(asks(check("click 5 5", s)));
    }

    #[test]
    fn return_sends_in_a_chat_and_runs_in_a_terminal() {
        let chat = Scene { app: "slack".into(), typed: "on my way".into(), ..Default::default() };
        assert!(asks(check("press return", chat.clone())));
        assert_eq!(check("press return", Scene { typed: String::new(), ..chat }), Verdict::Go);
        let web = Scene { app: "chrome".into(), title: "WhatsApp - Google Chrome".into(), typed: "hi".into(), ..Default::default() };
        assert!(asks(check("press return", web)));
        assert!(asks(check("press return", Scene { app: "windowsterminal".into(), ..Default::default() })));
        assert_eq!(check("press return", Scene { app: "notepad".into(), typed: "hi".into(), ..Default::default() }), Verdict::Go);
    }

    #[test]
    fn a_yes_covers_only_what_it_named() {
        assert!(covers("Send this email to Sam?", "Click “Send” in Inbox?"));
        assert!(!covers("Shall I continue?", "Click “Send” in Inbox?"));
        assert!(!covers("Send this email to Sam?", "Click “Buy now” in Shop?"));
        assert!(!covers("Send this email?", "Click “OK” in this app?"));
    }

    #[test]
    fn typing_rules() {
        let note = Scene { app: "notepad".into(), ..Default::default() };
        assert_eq!(check(r#"type "a\nb""#, note.clone()), Verdict::Go);
        assert!(asks(check(r#"type "a\nb""#, Scene { app: "discord".into(), ..Default::default() })));
        assert!(matches!(check(r#"type "hunter2""#, Scene { password: true, ..note.clone() }), Verdict::Never(_)));
        assert!(matches!(check(r#"type "powershell Remove-Item -Recurse -Force C:\\""#, note), Verdict::Never(_)));
    }

    #[test]
    fn closing_asks_unless_the_user_asked_for_it() {
        let s = Scene { app: "chrome".into(), request: "find me a recipe".into(), ..Default::default() };
        assert!(asks(check("press ctrl+w", s.clone())));
        assert_eq!(check("press ctrl+w", Scene { request: "close this tab".into(), ..s.clone() }), Verdict::Go);
        assert!(asks(check("press shift+delete", s.clone())));
        assert!(asks(check("press ctrl+enter", s.clone())));
        assert_eq!(check("press ctrl+t", s), Verdict::Go);
    }
}
