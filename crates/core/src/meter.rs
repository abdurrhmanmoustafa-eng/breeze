//! What was used and what it should cost. Prices are list prices, or the
//! ones the user typed in; the bill itself comes from the endpoint.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::config::{Config, Per, Price};
use crate::llm::Usage;

const KEEP_DAYS: usize = 70;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Used {
    pub requests: u64,
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    /// Live voice: seconds talked and rested.
    pub active: u64,
    pub paused: u64,
    pub dollars: f64,
    /// Some of it had no known price.
    pub unpriced: bool,
}

/// By day (`2026-12-24`), then by `endpoint/model`.
type Days = BTreeMap<String, BTreeMap<String, Used>>;

pub struct Meter {
    path: Option<PathBuf>,
    days: Mutex<Days>,
    today: fn() -> String,
}

/// For the windows: dollars so far.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Cost {
    pub today: f64,
    pub month: f64,
    /// A model without a known price was used this month.
    pub unpriced: bool,
    pub limit: f64,
    pub per: Per,
    pub over: bool,
}

/// List prices per million tokens in dollars: input, output, cached input.
/// Taken from the providers' price pages on 2026-12-24.
const LIST: &[(&str, f64, f64, f64)] = &[
    ("claude-fable-5-2", 8.0, 40.0, 0.2),
    ("claude-mythos-5-2", 8.0, 40.0, 0.2),
    ("claude-fable-5-1", 10.0, 50.0, 0.25),
    ("claude-mythos-5-1", 10.0, 50.0, 0.25),
    ("claude-fable-5", 10.0, 50.0, 1.0),
    ("claude-mythos-5", 10.0, 50.0, 1.0),
    ("claude-opus-5-6", 4.0, 20.0, 0.2),
    ("claude-opus-5-5", 4.0, 20.0, 0.2),
    ("claude-opus-5", 5.0, 25.0, 0.5),
    ("claude-opus-4-8", 5.0, 25.0, 0.5),
    ("claude-opus-4-7", 5.0, 25.0, 0.5),
    ("claude-opus-4-6", 5.0, 25.0, 0.5),
    ("claude-opus-4-5", 5.0, 25.0, 0.5),
    ("claude-sonnet-5-6", 2.0, 10.0, 0.1),
    ("claude-sonnet-5-5", 2.0, 10.0, 0.1),
    ("claude-sonnet-5", 2.0, 10.0, 0.2),
    ("claude-sonnet-4-6", 3.0, 15.0, 0.3),
    ("claude-sonnet-4-5", 3.0, 15.0, 0.3),
    ("claude-haiku-5-5", 0.1, 0.5, 0.01),
    ("claude-haiku-4-5", 1.0, 5.0, 0.1),
    ("gpt-6-3-astra", 8.0, 40.0, 0.4),
    ("gpt-6-2-astra", 8.0, 40.0, 0.4),
    ("gpt-6-astra", 10.0, 50.0, 1.0),
    ("gpt-6-2-sol", 2.0, 10.0, 0.1),
    ("gpt-6-1-sol", 2.0, 10.0, 0.1),
    ("gpt-6-sol", 2.0, 10.0, 0.2),
    ("gpt-6-1-terra", 1.0, 5.0, 0.05),
    ("gpt-6-luna", 0.1, 0.5, 0.01),
    ("gpt-5-6-sol", 5.0, 30.0, 0.5),
    ("gpt-5-6-terra", 2.0, 12.0, 0.2),
    ("gpt-5-6-luna", 0.2, 1.2, 0.02),
    ("gpt-5-5", 5.0, 30.0, 0.5),
    ("gpt-5-4-mini", 0.75, 4.5, 0.075),
    ("gpt-5-4-nano", 0.2, 1.25, 0.02),
    ("gpt-5-4", 2.5, 15.0, 0.25),
    ("gpt-5-2", 1.75, 14.0, 0.175),
    ("gpt-5-1", 1.25, 10.0, 0.125),
    // Live voice, at its price for sound.
    ("gemini-live-1", 3.0, 12.0, 0.15),
];

/// GPT-Live, dollars per minute: talking and resting.
const LIVE_MINUTE: (f64, f64) = (0.05, 0.02);

/// The list price of a model, when its name leaves no doubt.
pub fn list_price(model: &str) -> Option<Price> {
    let id = model.rsplit('/').next()?.to_ascii_lowercase().replace('.', "-");
    LIST.iter()
        .find(|(name, ..)| {
            id.strip_prefix(name).is_some_and(|rest| {
                // A date or "latest" is the same model; "-3" or "-pro" is not.
                rest.is_empty() || rest.strip_prefix('-').is_some_and(|r| r == "latest" || r.replace('-', "").len() == 8 && r.chars().all(|c| c.is_ascii_digit() || c == '-'))
            })
        })
        .map(|&(_, input, output, cached)| Price { input, output, cached: Some(cached) })
}

/// The user's own price or the list price. An address on this PC is free
/// unless the model is one that can't run there: then a gateway passes it on.
pub fn price(c: &Config, endpoint: &str, model: &str) -> Option<Price> {
    let e = c.endpoint(endpoint)?;
    if let Some(p) = e.models.iter().find(|m| m.id == model).and_then(|m| m.price.clone()) {
        return Some(p);
    }
    if e.api == crate::config::Api::ClaudeCode {
        use crate::llm::claude_code::{by_plan, full_name};
        // A plan is not paid by the token.
        return if by_plan(e.use_key) { Some(Price { input: 0.0, output: 0.0, cached: None }) } else { list_price(full_name(model)) };
    }
    let free = crate::llm::is_local(&e.base_url).then_some(Price { input: 0.0, output: 0.0, cached: None });
    list_price(model).or(free)
}

pub fn dollars(p: &Price, u: &Usage) -> f64 {
    let cached = u.cached.min(u.input);
    let cheap = p.cached.unwrap_or(p.input);
    ((u.input - cached) as f64 * p.input + cached as f64 * cheap + u.output as f64 * p.output) / 1e6
}

impl Meter {
    pub fn open() -> Meter {
        let path = crate::config::data_dir().join("usage.json");
        let days = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Meter { path: Some(path), days: Mutex::new(days), today: crate::clock::today }
    }

    pub fn memory() -> Meter {
        Meter { path: None, days: Mutex::default(), today: crate::clock::today }
    }

    fn add(&self, key: String, f: impl FnOnce(&mut Used)) {
        let mut days = self.days.lock().unwrap_or_else(|e| e.into_inner());
        f(days.entry((self.today)()).or_default().entry(key).or_default());
        while days.len() > KEEP_DAYS {
            days.pop_first();
        }
        if let Some(p) = &self.path
            && let Ok(text) = serde_json::to_string(&*days)
        {
            let new = p.with_extension("json.new");
            if std::fs::write(&new, text).is_ok() {
                let _ = std::fs::rename(new, p);
            }
        }
    }

    pub fn tokens(&self, c: &Config, endpoint: &str, model: &str, u: &Usage) {
        if u.input + u.output == 0 {
            return;
        }
        let p = price(c, endpoint, model);
        self.add(format!("{endpoint}/{model}"), |x| {
            x.requests += 1;
            x.input += u.input;
            x.cached += u.cached;
            x.output += u.output;
            match &p {
                Some(p) => x.dollars += dollars(p, u),
                None => x.unpriced = true,
            }
        });
    }

    /// Seconds of GPT-Live.
    pub fn voice(&self, c: &Config, active: u64, paused: u64) {
        let Some(endpoint) = c.voice.live_endpoint.as_deref().filter(|_| active + paused > 0) else { return };
        let per = LIVE_MINUTE;
        self.add(format!("{endpoint}/{}", c.voice.live_model), |x| {
            x.active += active;
            x.paused += paused;
            x.dollars += (active as f64 * per.0 + paused as f64 * per.1) / 60.0;
        });
    }

    pub fn cost(&self, c: &Config) -> Cost {
        let days = self.days.lock().unwrap_or_else(|e| e.into_inner());
        let today = (self.today)();
        let month = &today[..today.len().min(7)];
        let sum = |d: &BTreeMap<String, Used>| d.values().map(|u| u.dollars).sum::<f64>();
        let mut out = Cost { limit: c.limit.max(0.0), per: c.limit_per, ..Default::default() };
        for (day, by) in days.iter().filter(|(d, _)| d.starts_with(month)) {
            out.month += sum(by);
            out.unpriced |= by.values().any(|u| u.unpriced);
            if *day == today {
                out.today = sum(by);
            }
        }
        let spent = if c.limit_per == Per::Day { out.today } else { out.month };
        out.over = out.limit > 0.0 && spent >= out.limit;
        out
    }

    /// Why Breeze must not spend more, if so.
    pub fn over(&self, c: &Config) -> Option<String> {
        let x = self.cost(c);
        x.over.then(|| {
            let when = if x.per == Per::Day { "Today's" } else { "This month's" };
            format!("{when} spending limit of ${:.2} is reached. You can raise it in Settings, Costs.", x.limit)
        })
    }

    /// This month by model, most expensive first.
    pub fn month(&self) -> Vec<(String, Used)> {
        let days = self.days.lock().unwrap_or_else(|e| e.into_inner());
        let today = (self.today)();
        let mut by: BTreeMap<String, Used> = BTreeMap::new();
        for (_, d) in days.iter().filter(|(d, _)| d.starts_with(&today[..today.len().min(7)])) {
            for (k, u) in d {
                let x = by.entry(k.clone()).or_default();
                x.requests += u.requests;
                x.input += u.input;
                x.cached += u.cached;
                x.output += u.output;
                x.active += u.active;
                x.paused += u.paused;
                x.dollars += u.dollars;
                x.unpriced |= u.unpriced;
            }
        }
        let mut out: Vec<_> = by.into_iter().collect();
        out.sort_by(|a, b| b.1.dollars.total_cmp(&a.1.dollars));
        out
    }

    pub fn reset(&self) {
        self.days.lock().unwrap_or_else(|e| e.into_inner()).clear();
        if let Some(p) = &self.path {
            let _ = std::fs::remove_file(p);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Endpoint, Model};

    fn config(price: Option<Price>) -> Config {
        Config {
            endpoints: vec![
                Endpoint { id: "a".into(), base_url: "https://a.example/v1".into(), models: vec![Model { id: "house".into(), price, ..Default::default() }], ..Default::default() },
                Endpoint { id: "home".into(), base_url: "http://localhost:11434/v1".into(), ..Default::default() },
            ],
            ..Default::default()
        }
    }

    fn meter() -> Meter {
        Meter { path: None, days: Mutex::default(), today: || "2026-12-24".into() }
    }

    fn used(input: u64, cached: u64, output: u64) -> Usage {
        Usage { input, cached, output }
    }

    #[test]
    fn only_a_model_that_is_surely_the_same_gets_a_list_price() {
        for (id, input) in [("claude-fable-5-2", 8.0), ("anthropic/claude-fable-5.2", 8.0), ("gpt-6.3-astra", 8.0), ("claude-haiku-4-5-20251001", 1.0), ("gpt-5.4-mini", 0.75), ("gpt-6.3-astra-2026-12-01", 8.0)] {
            assert_eq!(list_price(id).map(|p| p.input), Some(input), "{id}");
        }
        for id in ["claude-fable-5-3", "gpt-5.4-pro", "gpt-6.3-astra-law", "house", "my-gpt-6.3-astra"] {
            assert_eq!(list_price(id), None, "{id}");
        }
    }

    #[test]
    fn cached_tokens_are_cheaper() {
        let p = list_price("gpt-6.3-astra").unwrap();
        let d = dollars(&p, &used(1_000_000, 500_000, 100_000));
        assert!((d - (4.0 + 0.2 + 4.0)).abs() < 1e-9, "{d}");
    }

    #[test]
    fn the_limit_counts_days_or_months() {
        let mut c = config(None);
        let m = meter();
        m.tokens(&c, "a", "claude-fable-5-2", &used(100_000, 0, 5_000));
        let one = m.cost(&c);
        assert!((one.today - 1.0).abs() < 1e-9 && !one.over && !one.unpriced, "{one:?}");
        c.limit = 1.0;
        assert!(m.over(&c).unwrap().contains("$1.00"));
        // Earlier this month counts for the month, not for today.
        let old = m.days.lock().unwrap().remove("2026-12-24").unwrap();
        m.days.lock().unwrap().insert("2026-12-02".into(), old.clone());
        m.days.lock().unwrap().insert("2026-11-30".into(), old);
        assert_eq!((m.cost(&c).today, m.over(&c)), (0.0, None));
        c.limit_per = Per::Month;
        assert!(m.over(&c).unwrap().starts_with("This month's"));
        assert!((m.cost(&c).month - 1.0).abs() < 1e-9);
    }

    #[test]
    fn a_price_can_be_typed_in_and_an_unknown_one_is_admitted() {
        let m = meter();
        m.tokens(&config(None), "a", "house", &used(1000, 0, 10));
        assert!(m.cost(&config(None)).unpriced);
        let own = config(Some(Price { input: 1.0, output: 2.0, cached: None }));
        m.tokens(&own, "a", "house", &used(1_000_000, 400_000, 500_000));
        assert!((m.cost(&own).today - 2.0).abs() < 1e-9);
        // A model on this PC costs nothing.
        m.tokens(&own, "home", "qwen3-vl:8b", &used(1_000_000, 0, 1_000_000));
        assert!((m.cost(&own).today - 2.0).abs() < 1e-9);
        // One that can't run here comes through a gateway, and is paid for.
        m.tokens(&own, "home", "claude-fable-5-2", &used(1_000_000, 0, 0));
        assert!((m.cost(&own).today - 10.0).abs() < 1e-9);
    }

    #[test]
    fn live_voice_counts_minutes() {
        let mut c = config(None);
        c.voice.live_endpoint = Some("a".into());
        c.voice.live_model = "gpt-live-1.2".into();
        let m = meter();
        m.voice(&c, 120, 60);
        assert!((m.cost(&c).today - 0.12).abs() < 1e-9);
    }
}
