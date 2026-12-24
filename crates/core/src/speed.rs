//! The speed test: how long until something happens. It only listens to what
//! the engine tells the windows; the practice window is the app's business.

use std::time::Instant;

use serde::Serialize;

use crate::event::Event;

/// An instant command: a key that does nothing on the practice page.
pub const QUICK: &str = "press escape";
pub const TITLE: &str = "Breeze practice";
/// The practice page puts this behind its title when the form is right.
pub const FINISHED: &str = "all done";
pub const TASK: &str = "In the Breeze practice window, type Ada in the Name field, tick Blue, then press Finish.";

/// What Breeze aims for, in seconds.
pub const AIM_QUICK: f64 = 0.15;
pub const AIM_FIRST: f64 = 1.5;

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Report {
    pub ok: bool,
    pub message: String,
    /// Seconds from the words to the key press, without a model.
    pub quick: Option<f64>,
    /// Seconds from the words to the model's first action on screen.
    pub first: Option<f64>,
    pub total: Option<f64>,
    pub steps: u32,
}

/// Times one request.
#[derive(Debug)]
pub struct Watch {
    from: Instant,
    pub first: Option<f64>,
    pub total: Option<f64>,
    pub steps: u32,
    pub how: &'static str,
    /// It wants something from the user, or it was held up.
    pub snag: Option<String>,
    busy: bool,
}

impl Watch {
    pub fn new(from: Instant) -> Watch {
        Watch { from, first: None, total: None, steps: 0, how: "", snag: None, busy: false }
    }

    /// True when the request is over.
    pub fn take(&mut self, at: Instant, e: &Event) -> bool {
        let t = at.saturating_duration_since(self.from).as_secs_f64();
        match e {
            // Coming out to wait is not acting.
            Event::Cursor { act: "look", .. } => {}
            Event::Cursor { .. } => {
                self.first.get_or_insert(t);
            }
            Event::Activity { ok, .. } => {
                self.first.get_or_insert(t);
                self.steps += *ok as u32;
            }
            Event::Error { message, .. } => self.snag = Some(message.clone()),
            Event::Confirm { text, .. } | Event::Question { text } => {
                self.snag = Some(format!("It stopped to ask: {text}"));
                return true;
            }
            Event::Phase { phase: crate::event::Phase::Paused, .. } => {
                self.snag = Some("You used the mouse or keyboard, so it paused. Try again and leave them alone for a moment.".into());
                return true;
            }
            Event::Phase { phase: crate::event::Phase::Idle, .. } => {
                if self.busy {
                    self.total = Some(t);
                }
                return self.busy;
            }
            Event::Phase { .. } => self.busy = true,
            Event::Ended { how } => {
                self.how = how;
                self.busy = true;
            }
            _ => {}
        }
        false
    }
}

/// `finished`: the practice form was filled in right.
pub fn report(quick: Option<f64>, w: &Watch, finished: bool) -> Report {
    let mut r = Report { quick, first: w.first, total: w.total, steps: w.steps, ..Default::default() };
    if let Some(s) = &w.snag {
        r.message = s.clone();
    } else if !finished {
        r.message = "It ended without filling in the form. Try a stronger model or more thinking.".into();
    } else {
        r.ok = true;
        let first = w.first.unwrap_or_default();
        r.message = if first <= AIM_FIRST {
            "Fast: it starts moving about as soon as you finish asking.".into()
        } else if first <= 3.0 {
            "Works, with a short wait before each step.".into()
        } else {
            "Works, but slowly. Quick thinking or a smaller model will feel better.".into()
        };
    }
    r
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::event::Phase;

    fn run(events: Vec<(u64, Event)>) -> (Watch, bool) {
        let t = Instant::now();
        let mut w = Watch::new(t);
        let mut over = false;
        for (ms, e) in events {
            assert!(!over, "an event after the end");
            over = w.take(t + Duration::from_millis(ms), &e);
        }
        (w, over)
    }

    fn phase(phase: Phase) -> Event {
        Event::Phase { phase, label: String::new() }
    }

    #[test]
    fn it_times_the_first_action_and_the_whole() {
        let act = || Event::Activity { line: "click 1 2".into(), ok: true, note: String::new() };
        let cursor = Event::Cursor { x: 1.0, y: 2.0, act: "click", ms: 100, label: String::new() };
        let (w, over) = run(vec![
            // The end of what ran before is not the end of this.
            (1, phase(Phase::Idle)),
            (5, phase(Phase::Thinking)),
            (60, Event::Cursor { x: 9.0, y: 9.0, act: "look", ms: 600, label: String::new() }),
            (1200, cursor),
            (1400, act()),
            (2600, act()),
            (4000, Event::Ended { how: "done" }),
            (4001, phase(Phase::Idle)),
        ]);
        assert!(over);
        assert_eq!((w.first, w.total, w.steps, w.how), (Some(1.2), Some(4.001), 2, "done"));
        assert!(report(Some(0.05), &w, true).ok);
        assert!(!report(None, &w, false).ok);
    }

    #[test]
    fn a_question_or_the_users_hand_ends_it() {
        let (w, over) = run(vec![(5, phase(Phase::Working)), (900, phase(Phase::Paused))]);
        assert!(over && !report(None, &w, true).ok);
        let (w, over) = run(vec![(900, Event::Question { text: "Which one?".into() })]);
        assert!(over && report(None, &w, true).message.contains("Which one?"));
    }
}
