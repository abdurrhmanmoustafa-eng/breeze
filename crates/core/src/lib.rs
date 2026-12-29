//! Breeze's engine. It has no user interface: the app and the tests drive it
//! through `session::Session` and hear from it through `event::Event`.
#![cfg(windows)]

pub mod body;
pub mod clock;
pub mod config;
pub mod ears;
pub mod event;
pub mod eyes;
pub mod grammar;
pub mod guard;
pub mod instant;
pub mod live;
pub mod llm;
pub mod meter;
pub mod opener;
pub mod prompt;
pub mod secrets;
pub mod session;
pub mod sketch;
pub mod speed;
pub mod store;
pub mod voice;
pub mod watch;
pub mod whom;
