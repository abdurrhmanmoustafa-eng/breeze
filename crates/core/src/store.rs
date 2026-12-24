//! The live settings, shared by the engine and the windows.

use std::sync::RwLock;

use crate::config::{self, Config, Pick};
use crate::llm::{Kind, Learned, Line};
use crate::meter::Meter;
use crate::secrets;

pub struct Store {
    inner: RwLock<Config>,
    client: reqwest::Client,
    meter: Meter,
}

impl Store {
    pub fn open() -> Store {
        Store { meter: Meter::open(), ..Store::with(config::load()) }
    }

    /// Counts what it uses in memory only.
    pub fn with(c: Config) -> Store {
        crate::eyes::set_private(&c.private);
        Store { inner: RwLock::new(c), client: crate::llm::client(), meter: Meter::memory() }
    }

    pub fn meter(&self) -> &Meter {
        &self.meter
    }

    pub fn get(&self) -> Config {
        self.inner.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Change the settings and save them.
    pub fn update(&self, f: impl FnOnce(&mut Config)) -> Result<Config, String> {
        let mut c = self.inner.write().unwrap_or_else(|e| e.into_inner());
        f(&mut c);
        config::save(&c)?;
        crate::eyes::set_private(&c.private);
        Ok(c.clone())
    }

    /// The endpoint ready to be asked, with its key.
    pub fn line(&self, endpoint: &str) -> Option<Line> {
        let endpoint = self.get().endpoint(endpoint)?.clone();
        let key = secrets::get(&endpoint.id);
        Some(Line { client: self.client.clone(), endpoint, key })
    }

    /// The chosen model, or what is missing.
    pub fn picked(&self) -> Result<(Line, crate::config::Model), crate::llm::Error> {
        let c = self.get();
        let Some((e, m)) = c.picked() else {
            let text = if c.endpoints.is_empty() {
                "Add an endpoint and key first."
            } else {
                "Pick a model first."
            };
            return Err(crate::llm::Error::new(Kind::Key, text));
        };
        let line = self.line(&e.id).expect("just found");
        Ok((line, m.clone()))
    }

    pub fn learn(&self, pick: &Pick, learned: &Learned) {
        let known = self.get().model_mut(pick).map(|m| Learned::of(m));
        if known.is_some_and(|k| k != *learned) {
            let _ = self.update(|c| {
                if let Some(m) = c.model_mut(pick) {
                    learned.save_to(m);
                }
            });
        }
    }
}
