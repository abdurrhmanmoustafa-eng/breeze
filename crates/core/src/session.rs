//! The loop that does the work: look, ask the model, run its lines as they
//! arrive, look again. The user can speak, take over or stop at any moment,
//! and that always wins over whatever is running.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use freefall_client_core::lines::Button;
use freefall_lines::commands::Command;
use freefall_lines::draw::is_any_draw_verb;
use serde_json::Value;
use tokio::sync::{mpsc, watch};

use crate::body::{Act, Body, Look, Manner, name_of};
use crate::config::{Config, Pick};
use crate::event::{Emit, Event, Phase, TaskItem};
use crate::eyes::Shot;
use crate::grammar::{Grammar, Item};
use crate::guard::{Guard, Scene, Verdict, covers};
use crate::instant::{self, Instant as Quick};
use crate::llm::{self, Ask, Kind, Learned, catalog};
use crate::prompt::{self, Ctx};
use crate::store::Store;
use crate::watch::Sign;

/// Hands off until the user has been still for this long.
const QUIET: Duration = Duration::from_millis(1200);
/// Model lines that act, per turn. Moves while a button is held don't count.
const MAX_ACTS: u32 = 12;
const MAX_DRAWN: usize = 160;
/// An approval is used once, and soon.
const APPROVAL: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub text: String,
    pub spoken: bool,
    /// Speech is sent before the sentence ends; the finished sentence comes
    /// with the same number and replaces it.
    pub phrase: Option<u64>,
}

#[derive(Default)]
struct Live {
    said: Vec<Said>,
    stop: bool,
    /// When the user last used the mouse or keyboard.
    input_at: Option<Instant>,
    /// They clicked, typed or scrolled: the screen may have changed.
    touched: bool,
    resume: bool,
    /// The question on screen, and the answer to it.
    confirming: Option<u64>,
    reply: Option<bool>,
    dismissed: Vec<String>,
    /// What it is at, since when, and the task's name.
    phase: Option<(Phase, Instant)>,
    title: String,
}

struct Inner {
    store: Arc<Store>,
    body: Body,
    emit: Emit,
    live: Mutex<Live>,
    change: watch::Sender<u64>,
    busy: Arc<AtomicBool>,
}

/// What cuts a turn short.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Cut {
    Stop,
    /// The user said something new.
    Steer,
    Touched,
    Moved,
}

impl Inner {
    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn poke(&self) {
        self.change.send_modify(|n| *n += 1);
    }

    fn cut(&self) -> Option<Cut> {
        let l = self.live();
        if l.stop {
            Some(Cut::Stop)
        } else if !l.said.is_empty() {
            Some(Cut::Steer)
        } else if l.touched {
            Some(Cut::Touched)
        } else if l.input_at.is_some_and(|t| t.elapsed() < QUIET) {
            Some(Cut::Moved)
        } else {
            None
        }
    }

    /// Wait until `f` finds something in the live state.
    async fn until<T>(&self, mut f: impl FnMut(&mut Live) -> Option<T>) -> T {
        let mut rx = self.change.subscribe();
        loop {
            rx.borrow_and_update();
            if let Some(v) = f(&mut self.live()) {
                return v;
            }
            let _ = rx.changed().await;
        }
    }
}

/// The handle the windows and the microphone talk to.
#[derive(Clone)]
pub struct Session {
    inner: Arc<Inner>,
}

impl Session {
    /// Must be called inside a tokio runtime.
    pub fn start(store: Arc<Store>, body: Body, emit: Emit) -> Session {
        let inner = Arc::new(Inner {
            store,
            body,
            emit,
            live: Mutex::default(),
            change: watch::Sender::new(0),
            busy: Arc::default(),
        });
        tokio::spawn(Runner::new(inner.clone()).run());
        Session { inner }
    }

    /// A task will probably follow: Claude Code takes a moment to start.
    pub fn get_ready(&self) {
        let c = self.inner.store.get();
        if let Some((e, m)) = c.picked()
            && e.api == crate::config::Api::ClaudeCode
        {
            llm::claude_code::warm(&m.id, e.use_key, c.thinking, &prompt::system(&c, catalog::space(m)), false);
        }
    }

    pub fn busy(&self) -> Arc<AtomicBool> {
        self.inner.busy.clone()
    }

    /// What is going on, for telling whether someone talks to Breeze.
    pub fn scene(&self) -> crate::whom::Scene {
        let l = self.inner.live();
        let at = |p: Phase| l.phase.filter(|(now, _)| *now == p).map(|(_, t)| t.elapsed());
        crate::whom::Scene {
            busy: self.inner.busy.load(Ordering::SeqCst),
            confirming: at(Phase::Confirming),
            asking: at(Phase::Asking),
            since: at(Phase::Idle),
            ..Default::default()
        }
    }

    /// The name of the task it is at, if it has one.
    pub fn doing(&self) -> String {
        self.inner.live().title.clone()
    }

    /// Something the user typed or said.
    pub fn say(&self, said: Said) {
        let text = said.text.trim().to_string();
        if text.is_empty() {
            return;
        }
        let busy = self.inner.busy.load(Ordering::SeqCst);
        {
            let mut l = self.inner.live();
            if let Some(id) = l.confirming {
                // A plain yes or no answers the question on screen. Anything
                // else is a new wish, and never counts as a yes.
                match instant::yes_no(&text) {
                    Some(yes) => {
                        l.reply = Some(yes);
                        drop(l);
                        (self.inner.emit)(Event::ConfirmEnd { id });
                        return self.inner.poke();
                    }
                    None => l.reply = Some(false),
                }
            }
            if busy && instant::is_stop(&text) {
                drop(l);
                return self.stop();
            }
            match l.said.iter_mut().find(|s| s.phrase.is_some() && s.phrase == said.phrase) {
                Some(s) => s.text = text,
                None => l.said.push(Said { text, ..said }),
            }
            // Asking for something is a reason to go on.
            l.resume = true;
        }
        self.inner.poke();
    }

    pub fn stop(&self) {
        if self.inner.busy.load(Ordering::SeqCst) {
            let mut l = self.inner.live();
            l.stop = true;
            l.said.clear();
            self.inner.body.halt.store(true, Ordering::SeqCst);
        }
        self.inner.poke();
    }

    /// The Allow or Don't button.
    pub fn answer(&self, id: u64, yes: bool) {
        let mut l = self.inner.live();
        if l.confirming == Some(id) {
            l.reply = Some(yes);
        }
        drop(l);
        self.inner.poke();
    }

    /// The user is done with the mouse: go on now.
    pub fn resume(&self) {
        let mut l = self.inner.live();
        l.input_at = None;
        l.resume = true;
        drop(l);
        self.inner.poke();
    }

    /// The user closed a drawing.
    pub fn dismiss(&self, id: String) {
        self.inner.live().dismissed.push(id);
        self.inner.poke();
    }

    pub fn sign(&self, s: Sign) {
        if !self.inner.busy.load(Ordering::SeqCst) {
            return;
        }
        match s {
            Sign::Stop => return self.stop(),
            Sign::Moved | Sign::Touched => {
                let mut l = self.inner.live();
                l.input_at = Some(Instant::now());
                l.resume = false;
                l.touched |= s == Sign::Touched;
            }
        }
        self.inner.poke();
    }
}

enum End {
    Done,
    /// Nothing was meant for Breeze.
    Ignored,
    /// Look again and go on.
    Next,
    Asked,
    Follow,
    Cut(Cut),
    Failed(llm::Error),
}

enum Flow {
    Go,
    End(End),
}

struct Drawing {
    id: String,
    line: String,
    keep: bool,
}

struct Runner {
    x: Arc<Inner>,
    guard: Guard,
    history: Vec<(String, String)>,
    wishes: Vec<Said>,
    steps: Vec<String>,
    feedback: Vec<String>,
    notes: Vec<String>,
    tasks: Vec<TaskItem>,
    drawings: Vec<Drawing>,
    drawn: u32,
    confirms: u64,
    title: String,
    said_this_task: String,
    display: Option<u32>,
    zoom: Option<([i64; 4], Shot)>,
    /// Typed since the last Return, for "Send “...”?".
    typed: String,
    approval: Option<(String, Instant)>,
    mouse_held: bool,
    acted: bool,
    refusals: u32,
    empty_turns: u32,
    /// The lines of the last turns, to notice going in circles.
    recent: VecDeque<String>,
}

struct Abort(Option<tokio::task::JoinHandle<()>>);
impl Abort {
    fn let_go(mut self) {
        self.0 = None;
    }
}
impl Drop for Abort {
    fn drop(&mut self) {
        if let Some(t) = &self.0 {
            t.abort();
        }
    }
}

/// How long an answer may go on after Breeze has read all it needs. The
/// endpoint reports what it used at the very end.
const TAIL: Duration = Duration::from_secs(6);

/// Counts one answer, also one that was cut off.
pub(crate) struct Bill {
    store: Arc<Store>,
    emit: Emit,
    pick: Pick,
    /// What went out, in tokens, as far as Breeze can tell.
    pub sent: u64,
    /// Characters that came back.
    pub got: Arc<AtomicUsize>,
    pub used: Option<llm::Usage>,
}

impl Bill {
    pub fn new(store: Arc<Store>, emit: Emit, pick: Pick, sent: u64) -> Bill {
        Bill { store, emit, pick, sent, got: Arc::default(), used: None }
    }
}

impl Drop for Bill {
    fn drop(&mut self) {
        let mut u = self.used.take().unwrap_or_default();
        if u.input + u.output == 0 {
            u = llm::Usage { input: self.sent, cached: 0, output: self.got.load(Ordering::Relaxed) as u64 / 4 };
        }
        let c = self.store.get();
        self.store.meter().tokens(&c, &self.pick.endpoint, &self.pick.model, &u);
        (self.emit)(Event::Cost { cost: self.store.meter().cost(&c) });
    }
}

impl Runner {
    fn new(x: Arc<Inner>) -> Runner {
        Runner {
            x,
            guard: Guard::default(),
            history: vec![],
            wishes: vec![],
            steps: vec![],
            feedback: vec![],
            notes: vec![],
            tasks: vec![],
            drawings: vec![],
            drawn: 0,
            confirms: 0,
            title: String::new(),
            said_this_task: String::new(),
            display: None,
            zoom: None,
            typed: String::new(),
            approval: None,
            mouse_held: false,
            acted: false,
            refusals: 0,
            empty_turns: 0,
            recent: VecDeque::new(),
        }
    }

    fn emit(&self, e: Event) {
        (self.x.emit)(e);
    }

    fn phase(&self, phase: Phase) {
        {
            let mut l = self.x.live();
            if l.phase.is_none_or(|(p, _)| p != phase) {
                l.phase = Some((phase, Instant::now()));
            }
            l.title = self.title.clone();
        }
        self.emit(Event::Phase { phase, label: self.title.clone() });
    }

    async fn run(mut self) {
        loop {
            let first = self
                .x
                .until(|l| (!l.said.is_empty()).then(|| std::mem::take(&mut l.said)))
                .await;
            self.x.busy.store(true, Ordering::SeqCst);
            {
                let mut l = self.x.live();
                l.stop = false;
                l.touched = false;
                l.input_at = None;
                l.reply = None;
            }
            self.wishes = first;
            self.steps.clear();
            self.feedback.clear();
            self.notes.clear();
            self.title.clear();
            self.said_this_task.clear();
            self.typed.clear();
            self.approval = None;
            self.display = None;
            self.zoom = None;
            self.acted = false;
            (self.refusals, self.empty_turns) = (0, 0);
            self.recent.clear();
            if !self.tasks.is_empty() {
                self.tasks.clear();
                self.emit(Event::Tasks { items: vec![] });
            }
            self.phase(Phase::Thinking);
            self.task().await;
            self.x.busy.store(false, Ordering::SeqCst);
            self.x.body.rest();
            self.mouse_held = false;
            self.title.clear();
            self.phase(Phase::Idle);
        }
    }

    /// One request, from first look to done.
    async fn task(&mut self) {
        let mut ending = "";
        let c = self.x.store.get();
        if let Some(q) = self.quick() {
            match q {
                Quick::Clear => return self.clear(),
                Quick::Stop => return,
                Quick::Lines(lines) => match self.quick_lines(&lines, &c).await {
                    Ok(()) => return self.close("done"),
                    // It did not work out: let the model look at it.
                    Err(why) => self.feedback.push(why),
                },
            }
        }
        let mut turn = 0;
        let mut errors = 0;
        while turn < c.max_turns {
            if self.x.live().stop {
                ending = "stopped by the user";
                break;
            }
            let c = self.x.store.get();
            turn += 1;
            match self.turn(&c, turn).await {
                End::Done => {
                    ending = "done";
                    break;
                }
                End::Ignored => {
                    self.wishes.clear();
                    return;
                }
                End::Next => errors = 0,
                End::Cut(Cut::Stop) => {
                    ending = "stopped by the user";
                    break;
                }
                End::Cut(Cut::Steer) => self.absorb(),
                End::Cut(_) => self
                    .feedback
                    .push("the user just used the mouse or keyboard, so the screen may have changed; carry on from what you see now".into()),
                End::Asked => {
                    self.phase(Phase::Asking);
                    let wait = self.x.until(|l| (l.stop || !l.said.is_empty()).then_some(()));
                    if tokio::time::timeout(Duration::from_secs(600), wait).await.is_err() {
                        ending = "waited for an answer";
                        break;
                    }
                    self.absorb();
                    self.x.live().touched = false;
                }
                End::Follow => {
                    if !self.follow().await {
                        ending = "waited for the user's step";
                        break;
                    }
                }
                End::Failed(e) => {
                    errors += 1;
                    let again = matches!(e.kind, Kind::Temporary | Kind::RateLimit) && errors < 4;
                    if !again {
                        let fix = match e.kind {
                            Kind::Key | Kind::NotFound => "settings",
                            Kind::Limit => "costs",
                            _ => "",
                        };
                        self.emit(Event::Error { message: e.message, fix });
                        ending = "failed";
                        break;
                    }
                    turn -= 1;
                    let pause = e.retry_after.unwrap_or(Duration::from_millis(700 * errors * errors)).min(Duration::from_secs(20));
                    let wait = self.x.until(|l| l.stop.then_some(()));
                    let _ = tokio::time::timeout(pause, wait).await;
                }
            }
        }
        if ending.is_empty() {
            ending = "ran out of steps";
            self.say(&format!("I stopped after {} steps. Say “go on” if you want me to continue.", c.max_turns));
        }
        self.close(ending);
    }

    /// Keep what a follow-up like "make that red" needs.
    fn close(&mut self, ending: &'static str) {
        for w in std::mem::take(&mut self.wishes) {
            self.history.push(("User".into(), w.text));
        }
        let mut told = std::mem::take(&mut self.said_this_task);
        if let Some(last) = self.steps.last() {
            told = format!("{told} [last step: {last}]");
        }
        self.history.push((format!("Breeze ({ending})"), told.trim().to_string()));
        let extra = self.history.len().saturating_sub(12);
        self.history.drain(..extra);
        self.emit(Event::ConfirmEnd { id: self.confirms });
        self.emit(Event::Ended { how: ending });
    }

    /// New words from the user join the request; a finished sentence takes
    /// the place of its half-heard start.
    fn absorb(&mut self) {
        let new = std::mem::take(&mut self.x.live().said);
        for s in new {
            match self.wishes.iter_mut().find(|w| w.phrase.is_some() && w.phrase == s.phrase) {
                Some(w) => *w = s,
                None => self.wishes.push(s),
            }
        }
    }

    fn quick(&self) -> Option<Quick> {
        let [one] = &self.wishes[..] else { return None };
        // A half-heard sentence may still grow: "open paint | and draw a cat".
        if one.phrase.is_some() && !one.spoken {
            return None;
        }
        let f = crate::body::front(std::process::id());
        let browser = ["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc", "zen"].contains(&f.app.as_str());
        instant::read(&one.text, browser, (1920, 1080))
    }

    async fn quick_lines(&mut self, lines: &[String], c: &Config) -> Result<(), String> {
        self.x.body.halt.store(false, Ordering::SeqCst);
        let look = self.x.body.glance().await?;
        let space = crate::config::Space::Pixels;
        let mut g = Grammar::new(1920.max(look.shot.width), 1080.max(look.shot.height), space, None);
        for l in lines {
            for mut item in g.feed(&format!("{l}\n")) {
                if let Item::Act(cmd) = &mut item
                    && cmd.verb == "scroll"
                {
                    // Scroll what is under the user's pointer.
                    let (x, y) = look.pointer.unwrap_or((look.shot.width as i64 / 2, look.shot.height as i64 / 2));
                    cmd.args.insert("x".into(), x.into());
                    cmd.args.insert("y".into(), y.into());
                }
                let before = self.feedback.len();
                match self.item(item, &look, c, &mut 0).await {
                    Flow::Go => {}
                    Flow::End(End::Cut(Cut::Stop)) => return Ok(()),
                    Flow::End(_) => {
                        return Err(self.feedback.split_off(before).pop().unwrap_or_else(|| "that did not work".into()));
                    }
                }
            }
        }
        Ok(())
    }

    /// Hold still while the user uses the computer. None: go on.
    async fn hands_off(&mut self, c: &Config) -> Option<Cut> {
        let mut paused = false;
        loop {
            let left = {
                let l = self.x.live();
                if l.stop {
                    return Some(Cut::Stop);
                }
                if !l.said.is_empty() {
                    return Some(Cut::Steer);
                }
                match l.input_at {
                    None => None,
                    Some(_) if !c.resume && !l.resume => Some(Duration::from_secs(3600)),
                    Some(t) => QUIET.checked_sub(t.elapsed()).filter(|d| !d.is_zero()),
                }
            };
            let Some(left) = left else {
                let mut l = self.x.live();
                l.input_at = None;
                if l.touched {
                    return Some(Cut::Touched);
                }
                drop(l);
                if paused {
                    self.phase(Phase::Working);
                }
                return None;
            };
            if !paused {
                paused = true;
                self.phase(Phase::Paused);
            }
            let mut rx = self.x.change.subscribe();
            let _ = tokio::time::timeout(left, rx.changed()).await;
        }
    }

    /// After showing one step: wait until the user has done something, then
    /// until they are still. False: they left it.
    async fn follow(&mut self) -> bool {
        self.x.live().touched = false;
        self.phase(Phase::Asking);
        let wait = self.x.until(|l| (l.stop || l.touched || !l.said.is_empty()).then_some(()));
        if tokio::time::timeout(Duration::from_secs(300), wait).await.is_err() {
            return false;
        }
        let settled = || {
            let l = self.x.live();
            l.stop || !l.said.is_empty() || l.input_at.is_none_or(|t| t.elapsed() > Duration::from_millis(900))
        };
        while !settled() {
            tokio::time::sleep(Duration::from_millis(60)).await;
        }
        {
            let mut l = self.x.live();
            l.touched = false;
            l.input_at = None;
        }
        self.absorb();
        self.feedback.push("the user did something; see whether your step is done, then show the next one".into());
        self.drop_drawings(false);
        true
    }

    async fn turn(&mut self, c: &Config, n: u32) -> End {
        if let Some(cut) = self.hands_off(c).await
            && cut != Cut::Touched
        {
            return End::Cut(cut);
        }
        let (line, model) = match self.x.store.picked() {
            Ok(p) => p,
            Err(e) => return End::Failed(e),
        };
        if catalog::card(&model).vision == Some(false) {
            return End::Failed(llm::Error::new(
                Kind::NotFound,
                format!("{} can't see pictures, so it can't use your screen. Pick another model.", catalog::card(&model).label),
            ));
        }
        if let Some(why) = self.x.store.meter().over(c) {
            return End::Failed(llm::Error::new(Kind::Limit, why));
        }
        self.phase(Phase::Thinking);
        self.x.body.halt.store(false, Ordering::SeqCst);
        self.x.live().touched = false;
        for id in std::mem::take(&mut self.x.live().dismissed) {
            self.drawings.retain(|d| d.id != id);
        }
        let look = match self.x.body.look(self.display, self.acted).await {
            Ok(l) => l,
            Err(e) => {
                let e = format!("Breeze can't see the screen: {e}");
                return End::Failed(llm::Error::new(Kind::Other, e));
            }
        };
        if let Some(cut @ (Cut::Stop | Cut::Steer)) = self.x.cut() {
            return End::Cut(cut);
        }
        self.acted = false;
        let space = catalog::space(&model);
        let ask = self.ask(c, &look, space, n);
        let shown = look.controls.as_ref().map(|t| t.table());
        let mut grammar = Grammar::new(look.shot.width, look.shot.height, space, shown);

        // The answer is read on its own task, so lines run while it streams.
        let (tx, mut rx) = mpsc::unbounded_channel::<Result<String, Result<(), llm::Error>>>();
        let pick = Pick { endpoint: line.endpoint.id.clone(), model: model.id.clone() };
        let (store, emit) = (self.x.store.clone(), self.x.emit.clone());
        let stream = Abort(Some(tokio::spawn(async move {
            let mut learned = Learned::of(&model);
            let text = tx.clone();
            let mut bill = Bill::new(store.clone(), emit, pick.clone(), ask.weight());
            let got = bill.got.clone();
            let mut on_text = |t: &str| {
                got.fetch_add(t.chars().count(), Ordering::Relaxed);
                let _ = text.send(Ok(t.to_string()));
            };
            let end = tokio::select! {
                end = line.stream(&model.id, &ask, &mut learned, &mut on_text) => end,
                _ = async { tx.closed().await; tokio::time::sleep(TAIL).await } => return,
            };
            store.learn(&pick, &learned);
            match &end {
                Ok(u) => bill.used = Some(u.clone()),
                // Refused before it began: nothing was used.
                Err(_) if bill.got.load(Ordering::Relaxed) == 0 => bill.sent = 0,
                Err(_) => {}
            }
            drop(bill);
            let _ = tx.send(Err(end.map(|_| ())));
        })));

        let mut queue: VecDeque<Item> = VecDeque::new();
        let (mut acts, mut lines, mut ended) = (0, vec![], false);
        self.feedback.clear();
        let end = loop {
            if let Some(item) = queue.pop_front() {
                if let Item::Act(cmd) = &item {
                    lines.push(cmd.raw.clone());
                } else {
                    lines.push(format!("{item:?}"));
                }
                match self.item(item, &look, c, &mut acts).await {
                    Flow::Go => continue,
                    Flow::End(e) => break e,
                }
            }
            if ended {
                break End::Next;
            }
            tokio::select! {
                got = rx.recv() => match got {
                    Some(Ok(text)) => queue.extend(grammar.feed(&text)),
                    Some(Err(Ok(()))) | None => {
                        queue.extend(grammar.finish());
                        ended = true;
                    }
                    Some(Err(Err(e))) => {
                        // What it wrote before breaking off has been done.
                        if lines.is_empty() {
                            break End::Failed(e);
                        }
                        ended = true;
                    }
                },
                cut = self.x.until(|l| if l.stop { Some(Cut::Stop) } else if !l.said.is_empty() { Some(Cut::Steer) } else { None }) => {
                    break End::Cut(cut);
                }
            }
        };
        // Cut off, the endpoint should stop writing at once. Otherwise the
        // answer is over, but for the count of what it used.
        if !matches!(end, End::Cut(_)) {
            stream.let_go();
        }
        if let End::Next = end {
            return self.judge(&lines, &grammar);
        }
        end
    }

    /// A turn that ended without a final word: did it get anywhere?
    fn judge(&mut self, lines: &[String], grammar: &Grammar) -> End {
        if lines.is_empty() {
            self.empty_turns += 1;
            let prose = prompt::one_line(&grammar.prose(), 600);
            if self.empty_turns >= 2 {
                // It would rather talk: show that instead of looping.
                if !prose.is_empty() {
                    self.say(&prose);
                    return End::Done;
                }
                return End::Failed(llm::Error::new(Kind::Other, "The model answered without any command Breeze can use. Try another model."));
            }
            self.feedback.push("your last answer had no command lines. Write command lines only, for example: say \"...\" or click X Y".into());
            return End::Next;
        }
        self.empty_turns = 0;
        let all = lines.join("\n");
        self.recent.push_back(all);
        if self.recent.len() > 3 {
            self.recent.pop_front();
        }
        if self.recent.len() == 3 && self.recent.iter().all(|r| *r == self.recent[0]) {
            self.feedback.push("you wrote the same commands three times. They do not work here: try a different way, or tell the user what is in the way".into());
        }
        if self.refusals >= 4 {
            self.say("I can't finish this one without steps I'm not allowed to take.");
            return End::Done;
        }
        // Only talk and drawings, no `done`: the answer has been given.
        let only_shown = lines.iter().all(|l| {
            let v = l.split(' ').next().unwrap_or("");
            matches!(v, "say" | "answer" | "clear" | "point") || is_any_draw_verb(v) || l.starts_with("Title") || l.starts_with("Style")
        });
        if only_shown && self.feedback.is_empty() && lines.iter().any(|l| l.starts_with("say") || l.starts_with("answer")) {
            return End::Done;
        }
        End::Next
    }

    fn ask(&mut self, c: &Config, look: &Look, space: crate::config::Space, turn: u32) -> Ask {
        let zoom = self.zoom.take();
        let wishes: Vec<(String, bool)> = self.wishes.iter().map(|s| (s.text.clone(), s.spoken)).collect();
        let drawings: Vec<(String, String)> = self.drawings.iter().map(|d| (d.id.clone(), d.line.clone())).collect();
        let text = prompt::context(&Ctx {
            history: &self.history,
            wishes: &wishes,
            steps: &self.steps,
            feedback: &self.feedback,
            notes: &self.notes,
            tasks: &self.tasks,
            drawings: &drawings,
            look,
            space,
            turn,
            max_turns: c.max_turns,
            zoom: zoom.as_ref().map(|z| z.0),
            now: crate::clock::now(),
        });
        let mut images: Vec<Vec<u8>> = zoom.into_iter().map(|z| z.1.jpeg).collect();
        images.push(look.shot.jpeg.clone());
        Ask { system: prompt::system(c, space), text, images, thinking: c.thinking, max_tokens: 8192, aside: false }
    }

    fn say(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        self.said_this_task = text.to_string();
        self.emit(Event::Say { text: text.to_string() });
    }

    fn log(&mut self, line: &str, ok: bool, note: &str) {
        let line = prompt::one_line(line, 160);
        self.steps.push(if note.is_empty() { line.clone() } else { format!("{line}  -> {note}") });
        self.emit(Event::Activity { line, ok, note: note.into() });
    }

    async fn item(&mut self, item: Item, look: &Look, c: &Config, acts: &mut u32) -> Flow {
        match item {
            Item::Act(cmd) => self.command(cmd, look, c, acts).await,
            Item::Title(t) => {
                self.title = t;
                self.phase(Phase::Working);
                Flow::Go
            }
            Item::Ask(q) => {
                self.said_this_task = q.clone();
                self.history.push(("Breeze asked".into(), q.clone()));
                self.emit(Event::Question { text: q });
                Flow::End(End::Asked)
            }
            Item::Confirm(what) => match self.confirm(&what, "").await {
                Ok(true) => {
                    self.steps.push(format!("the user said yes to: {what}"));
                    self.approval = Some((what, Instant::now()));
                    Flow::End(End::Next)
                }
                Ok(false) => self.declined(&what),
                Err(cut) => Flow::End(End::Cut(cut)),
            },
            Item::Remember(t) => {
                if c.remember {
                    let _ = self.x.store.update(|c| {
                        c.memory.retain(|m| m != &t);
                        c.memory.push(t.clone());
                        let extra = c.memory.len().saturating_sub(60);
                        c.memory.drain(..extra);
                    });
                    self.emit(Event::Settings);
                    self.log(&format!("remember \"{t}\""), true, "");
                } else {
                    self.feedback.push("memory is switched off in the settings; tell the user".into());
                }
                Flow::Go
            }
            Item::Forget(t) => {
                let want = t.to_lowercase();
                let _ = self.x.store.update(|c| c.memory.retain(|m| !m.to_lowercase().contains(&want)));
                self.emit(Event::Settings);
                Flow::Go
            }
            Item::Ignore => {
                // Alone it ends a request that never was one. While working,
                // only the newest words are dropped.
                if self.wishes.len() > 1 {
                    self.wishes.pop();
                    return Flow::End(End::Next);
                }
                if self.steps.is_empty() { Flow::End(End::Ignored) } else { Flow::End(End::Next) }
            }
            Item::Follow => Flow::End(End::Follow),
            Item::Style { size, color } => {
                self.emit(Event::Style { size, color });
                Flow::Go
            }
            Item::Display(n) => {
                self.display = Some(n);
                Flow::End(End::Next)
            }
            Item::Rejected { raw, reason } => {
                let first = raw.split_whitespace().next().unwrap_or("").to_lowercase();
                self.feedback.push(format!("`{}` was not understood: {reason}", prompt::one_line(&raw, 100)));
                // A bad drawing spoils nothing; a bad step makes the next ones wrong.
                if is_any_draw_verb(&first) || first == "note" || first == "task" { Flow::Go } else { Flow::End(End::Next) }
            }
        }
    }

    fn declined(&mut self, what: &str) -> Flow {
        self.steps.push(format!("the user said no to: {what}"));
        self.feedback.push(format!("the user said NO to: {what}. Do not do it or work around it. If nothing else is left, say so and write done"));
        self.refusals += 1;
        Flow::End(End::Next)
    }

    /// Ask the user for a yes. Err: they did something else instead.
    async fn confirm(&mut self, text: &str, why: &str) -> Result<bool, Cut> {
        self.confirms += 1;
        let id = self.confirms;
        {
            let mut l = self.x.live();
            l.reply = None;
            l.confirming = Some(id);
        }
        self.phase(Phase::Confirming);
        self.emit(Event::Confirm { id, text: text.into(), why: why.into() });
        let answer = self
            .x
            .until(|l| {
                if l.stop {
                    Some(Err(Cut::Stop))
                } else if !l.said.is_empty() {
                    Some(Err(Cut::Steer))
                } else {
                    l.reply.take().map(Ok)
                }
            })
            .await;
        {
            let mut l = self.x.live();
            l.confirming = None;
            l.reply = None;
            // Moving to the button is not a takeover.
            l.input_at = None;
        }
        self.emit(Event::ConfirmEnd { id });
        if answer == Ok(true) {
            self.phase(Phase::Working);
        }
        answer
    }

    async fn command(&mut self, cmd: Command, look: &Look, c: &Config, acts: &mut u32) -> Flow {
        let text = |k: &str| cmd.args.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        match cmd.verb.as_str() {
            "say" | "answer" | "el_answer" => {
                self.say(&text("text"));
                self.steps.push(prompt::one_line(&cmd.raw, 160));
                return Flow::Go;
            }
            "done" => {
                let t = text("text");
                if self.said_this_task.is_empty() || !t.is_empty() && instant::squash(&t) != instant::squash(&self.said_this_task) {
                    self.say(&t);
                }
                return Flow::End(End::Done);
            }
            "note" => {
                self.notes.push(prompt::one_line(&text("text"), 300));
                let extra = self.notes.len().saturating_sub(12);
                self.notes.drain(..extra);
                return Flow::Go;
            }
            "task" => {
                self.checklist(&cmd);
                return Flow::Go;
            }
            "clear" => {
                self.clear();
                return Flow::Go;
            }
            "erase" => {
                let id = text("id");
                if id.is_empty() {
                    self.feedback.push("erase needs @id; use clear to remove everything".into());
                } else {
                    self.drawings.retain(|d| d.id != id);
                    self.emit(Event::Erase { id });
                }
                return Flow::Go;
            }
            "inspect" => {
                let n = |k: &str| cmd.int(k);
                let (x, y) = look.to_desktop(n("x"), n("y"));
                let s = look.scale();
                let area = [x, y, n("w") as f64 * s, n("h") as f64 * s];
                match self.x.body.zoom(area, look.display).await {
                    Ok(shot) => self.zoom = Some(([n("x"), n("y"), n("w"), n("h")], shot)),
                    Err(e) => self.feedback.push(format!("inspect did not work: {e}")),
                }
                return Flow::End(End::Next);
            }
            "wait" => {
                let ms = cmd.int("ms").clamp(0, 10_000) as u64;
                let stop = self.x.until(|l| if l.stop { Some(Cut::Stop) } else if !l.said.is_empty() { Some(Cut::Steer) } else { None });
                if let Ok(cut) = tokio::time::timeout(Duration::from_millis(ms), stop).await {
                    return Flow::End(End::Cut(cut));
                }
                self.acted = true;
                return Flow::Go;
            }
            "copy" | "point" => {
                self.feedback.push(format!("{} is not available", cmd.verb));
                return Flow::Go;
            }
            "point_at" | "el_point" => return self.draw(&cmd, look),
            v if is_any_draw_verb(v) => return self.draw(&cmd, look),
            _ => {}
        }
        self.act(cmd, look, c, acts).await
    }

    fn checklist(&mut self, cmd: &Command) {
        let op = cmd.args.get("op").and_then(Value::as_str).unwrap_or("");
        if op == "add" {
            if self.tasks.len() < 20 {
                let text = cmd.args.get("text").and_then(Value::as_str).unwrap_or("");
                let id = self.tasks.len() as u32 + 1;
                self.tasks.push(TaskItem { id, text: prompt::one_line(text, 90), state: "todo" });
            }
        } else {
            let id = cmd.int("id") as u32;
            for t in &mut self.tasks {
                if t.id == id {
                    t.state = if op == "done" { "done" } else { "now" };
                } else if op == "activate" && t.state == "now" {
                    t.state = "todo";
                }
            }
        }
        self.emit(Event::Tasks { items: self.tasks.clone() });
    }

    fn draw(&mut self, cmd: &Command, look: &Look) -> Flow {
        let Some(shape) = crate::sketch::shape(cmd, look) else { return Flow::Go };
        let id = match cmd.args.get("id").and_then(Value::as_str) {
            Some(id) => id.to_string(),
            None => {
                self.drawn += 1;
                format!("d{}", self.drawn)
            }
        };
        let keep = cmd.args.get("keep").and_then(Value::as_bool).unwrap_or(false);
        self.drawings.retain(|d| d.id != id);
        if self.drawings.len() >= MAX_DRAWN {
            self.feedback.push("too many drawings on screen; clear some first".into());
            return Flow::Go;
        }
        self.drawings.push(Drawing { id: id.clone(), line: cmd.raw.clone(), keep });
        self.emit(Event::Draw { id, shape, keep });
        Flow::Go
    }

    fn clear(&mut self) {
        self.drawings.clear();
        self.emit(Event::Clear);
    }

    /// Acting changes the screen, so marks that pointed at things go away.
    fn drop_drawings(&mut self, all: bool) {
        let (gone, stay): (Vec<Drawing>, Vec<Drawing>) = std::mem::take(&mut self.drawings).into_iter().partition(|d| all || !d.keep);
        self.drawings = stay;
        for d in gone {
            self.emit(Event::Erase { id: d.id });
        }
    }

    /// The control an action lands on, from the list and from the live screen.
    async fn target(&self, cmd: &Command, look: &Look, at: Option<(f64, f64)>) -> (Option<(String, String)>, Option<String>) {
        if let Some(e) = cmd.args.get("el").and_then(Value::as_i64).and_then(|n| look.controls.as_ref()?.get(n)) {
            return (Some((e.role.clone(), name_of(e))), e.dialog.clone());
        }
        let live = match cmd.verb.as_str() {
            "click" | "double" | "drag" => match at {
                Some(p) => self.x.body.name_at(Some(p)).await,
                None => None,
            },
            "press" | "type" => self.x.body.name_at(None).await,
            _ => None,
        };
        let listed = match cmd.verb.as_str() {
            "click" | "double" => look.controls.as_ref().and_then(|t| t.at(cmd.int("x"), cmd.int("y"))),
            _ => None,
        };
        let dialog = listed.and_then(|e| e.dialog.clone());
        (live.or_else(|| listed.map(|e| (e.role.clone(), name_of(e)))), dialog)
    }

    async fn act(&mut self, cmd: Command, look: &Look, c: &Config, acts: &mut u32) -> Flow {
        let along_path = self.mouse_held && cmd.verb == "move";
        if !along_path {
            *acts += 1;
            if *acts > MAX_ACTS {
                self.feedback.push("only the first commands ran; look again before doing more".into());
                return Flow::End(End::Next);
            }
        }
        if let Some(cut) = self.hands_off(c).await {
            return Flow::End(End::Cut(cut));
        }
        let int = |k: &str| cmd.int(k);
        let at = match cmd.args.get("el").and_then(Value::as_i64) {
            Some(n) => look.controls.as_ref().and_then(|t| t.get(n)).map(|e| look.to_desktop(e.x + e.w / 2, e.y + e.h / 2)),
            None if cmd.verb == "drag" => Some(look.to_desktop(int("x2"), int("y2"))),
            None if cmd.args.contains_key("x") => Some(look.to_desktop(int("x"), int("y"))),
            None => None,
        };
        let text = |k: &str| cmd.args.get(k).and_then(Value::as_str).unwrap_or("").to_string();

        // Is it allowed?
        let (target, dialog) = self.target(&cmd, look, at).await;
        let scene = Scene {
            app: look.front.app.clone(),
            title: look.front.title.clone(),
            password: cmd.verb == "type" && look.controls.as_ref().is_some_and(|t| t.password_focused),
            target: target.clone(),
            dialog,
            typed: self.typed.clone(),
            request: self.wishes.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(". "),
        };
        match self.guard.check(&cmd, &scene) {
            Verdict::Go => {}
            Verdict::Never(why) => {
                self.refusals += 1;
                self.log(&cmd.raw, false, "refused");
                self.feedback.push(format!("`{}` was refused: {why}", prompt::one_line(&cmd.raw, 80)));
                return Flow::End(End::Next);
            }
            Verdict::Ask { what, why } => {
                let covered = self.approval.take().is_some_and(|(t, when)| when.elapsed() < APPROVAL && covers(&t, &what));
                if !covered {
                    match self.confirm(&what, &why).await {
                        Ok(true) => {}
                        Ok(false) => return self.declined(&what),
                        Err(cut) => return Flow::End(End::Cut(cut)),
                    }
                    // The yes was for this control. Is it still the one there?
                    if cmd.args.get("el").is_none() {
                        let (now, _) = self.target(&cmd, look, at).await;
                        if now != target {
                            self.feedback.push("the screen changed while the user decided; look again".into());
                            return Flow::End(End::Next);
                        }
                    }
                    self.x.live().touched = false;
                }
            }
        }

        let (x, y) = at.unwrap_or_default();
        let act = match cmd.verb.as_str() {
            "move" => Act::Move { x, y },
            "click" => Act::Click {
                x,
                y,
                button: match text("button").as_str() {
                    "right" => Button::Right,
                    "middle" => Button::Middle,
                    _ => Button::Left,
                },
                count: int("count").clamp(1, 3) as u32,
            },
            "double" => Act::Click { x, y, button: Button::Left, count: 2 },
            "drag" => {
                let (x1, y1) = look.to_desktop(int("x1"), int("y1"));
                Act::Drag { x1, y1, x2: x, y2: y }
            }
            "scroll" => {
                let s = look.scale();
                Act::Scroll { x, y, dx: (int("dx") as f64 * s) as i64, dy: (int("dy") as f64 * s) as i64 }
            }
            "type" => Act::Type { text: text("text") },
            "press" => Act::Press {
                keys: cmd.args.get("keys").and_then(Value::as_array).into_iter().flatten().filter_map(|k| k.as_str().map(str::to_string)).collect(),
            },
            "hold" | "release" => {
                let key = match text("key").as_str() {
                    "mouse" => format!("mouse_{}", if text("button").is_empty() { "left".into() } else { text("button") }),
                    k => k.to_string(),
                };
                if key.starts_with("mouse") {
                    self.mouse_held = cmd.verb == "hold";
                }
                if cmd.verb == "hold" { Act::Hold { key } } else { Act::Release { key } }
            }
            "open" => Act::Open { name: text("text") },
            "el_press" | "el_focus" | "el_type" => {
                let Some(el) = cmd.args.get("el").and_then(Value::as_i64).and_then(|n| look.controls.as_ref()?.get(n)).cloned() else {
                    self.feedback.push("that control is not in the list".into());
                    return Flow::End(End::Next);
                };
                Act::Control { el, focus: cmd.verb != "el_press", x, y }
            }
            v => {
                self.feedback.push(format!("{v} is not available"));
                return Flow::Go;
            }
        };
        if !along_path {
            self.drop_drawings(false);
            self.phase(Phase::Working);
        }
        self.acted = true;
        let manner = Manner { pace: c.pace, keep_pointer: c.keep_pointer, held: self.mouse_held };
        let mut done = self.run_act(act, manner).await;
        if done.is_ok() && cmd.verb == "el_type" {
            done = self.run_act(Act::Type { text: text("text") }, manner).await;
        }
        match done {
            Ok(note) => {
                match cmd.verb.as_str() {
                    "type" | "el_type" => self.typed += &text("text"),
                    "move" | "hold" | "release" | "scroll" => {}
                    _ => self.typed.clear(),
                }
                if !along_path {
                    let note = if cmd.verb == "open" { note.as_str() } else { "" };
                    self.log(&describe(&cmd, target.as_ref()), true, note);
                }
                Flow::Go
            }
            Err(e) => {
                self.mouse_held = false;
                if e.starts_with("interrupted") {
                    let cut = self.x.cut().unwrap_or(Cut::Touched);
                    self.log(&describe(&cmd, target.as_ref()), false, "interrupted by the user");
                    return Flow::End(End::Cut(if cut == Cut::Moved { Cut::Touched } else { cut }));
                }
                self.log(&describe(&cmd, target.as_ref()), false, &e);
                self.feedback.push(format!("`{}` did not work: {e}", prompt::one_line(&cmd.raw, 80)));
                Flow::End(End::Next)
            }
        }
    }

    /// Run one action. The user's own input or Stop ends it at once; new
    /// words let it finish.
    async fn run_act(&self, act: Act, manner: Manner) -> Result<String, String> {
        let job = self.x.body.act(act, manner);
        tokio::pin!(job);
        let cut = self.x.until(|l| (l.stop || l.input_at.is_some()).then_some(()));
        tokio::select! {
            r = &mut job => r,
            _ = cut => {
                self.x.body.halt.store(true, Ordering::SeqCst);
                let r = job.await;
                if !self.x.live().stop {
                    self.x.body.halt.store(false, Ordering::SeqCst);
                }
                r
            }
        }
    }
}

/// `click 10 20` says little later on: add what was there.
fn describe(cmd: &Command, target: Option<&(String, String)>) -> String {
    match target {
        Some((role, name)) if !name.is_empty() && matches!(cmd.verb.as_str(), "click" | "double" | "el_press" | "el_type" | "el_focus") => {
            format!("{} ({role} \"{}\")", cmd.raw, prompt::one_line(name, 50))
        }
        _ => cmd.raw.clone(),
    }
}
