import { ArrowUp, ChevronDown, Copy, Mic, MicOff, Play, Settings2, Square, X } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Face, type Mood, senses } from "./Face";
import { type Cost, type Ev, invoke, money, type Phase, useApp, useBoot, useEvents } from "./lib";
import { type LiveEv, liveVoice, warmUp } from "./live";
import { Picker } from "./Picker";

const LONG = 220;
const STATUS: Record<Phase, string> = {
  idle: "Ready",
  thinking: "Looking",
  working: "Working",
  paused: "Paused while you use the mouse",
  confirming: "Waiting for your OK",
  asking: "Your turn",
};
const MOOD: Record<Phase, Mood> = { idle: "calm", thinking: "think", working: "work", paused: "hold", confirming: "wait", asking: "ask" };
/** The face travels with the cursor then; see Companion. */
const ROAMS: Phase[] = ["thinking", "working", "paused"];
/** Nothing said or typed for this long, and it naps. */
const NAP = 45_000;

type Step = { line: string; ok: boolean; note: string };

export function Bar() {
  const [boot] = useBoot();
  const [phase, setPhase] = useState<Phase>("idle");
  const [title, setTitle] = useState("");
  const [typing, setTyping] = useState(true);
  const [text, setText] = useState("");
  const [mic, setMic] = useState(false);
  const [heard, setHeard] = useState("");
  const [ask, setAsk] = useState<{ id: number; text: string; why: string } | null>(null);
  const [question, setQuestion] = useState("");
  const [error, setError] = useState<{ message: string; fix: string } | null>(null);
  const [reply, setReply] = useState("");
  const [steps, setSteps] = useState<Step[]>([]);
  const [open, setOpen] = useState<"" | "picker" | "steps">("");
  const [copied, setCopied] = useState(false);
  const [live, setLive] = useState<"connecting" | "ready" | "resting">("connecting");
  const [cost, setCost] = useState<Cost | null>(null);
  const sense = useRef(senses());
  const mark = useRef<HTMLButtonElement>(null);
  const [flash, setFlash] = useState<"glad" | "sorry" | "">("");
  const [nap, setNap] = useState(false);
  const flashing = useRef(0);
  const failed = useRef(false);
  const [away, setAway] = useState(false);
  const trip = useRef({ out: false, away: false, coming: false, timers: [] as number[] }).current;
  const input = useRef<HTMLInputElement>(null);
  const frame = useRef<HTMLDivElement>(null);
  const busy = phase !== "idle";

  useEffect(() => {
    if (boot) setMic(boot.mic);
  }, [boot?.mic]);
  useEffect(() => {
    if (boot) setCost(boot.cost);
    if (boot?.config.voice.ears === "live" && !/gemini/i.test(boot.config.voice.live_model)) warmUp();
  }, [boot]);

  const voice = useRef<((e: LiveEv) => void) | null>(null);
  voice.current ??= liveVoice((n) => (sense.current.level = n));
  useApp("live", (p) => {
    const e = p as LiveEv;
    voice.current?.(e);
    if (e.kind === "live_state") setLive(e.state);
    if (e.kind === "aloud") aloud(e.text);
  });

  /** A feeling that passes. */
  const feel = (f: "glad" | "sorry", ms: number) => {
    setFlash(f);
    clearTimeout(flashing.current);
    flashing.current = window.setTimeout(() => setFlash(""), ms);
  };
  /** Tell the overlays where the face's place in the bar is. */
  const tell = () => {
    const b = mark.current?.getBoundingClientRect();
    if (b) void invoke("face_at", { x: b.x + b.width / 2 - innerWidth / 2, y: b.y + b.height / 2 });
  };
  const leaveBar = () => {
    trip.timers.forEach(clearTimeout);
    trip.coming = false;
    if (trip.away) return;
    trip.away = true;
    tell();
    setAway(true);
  };
  const land = () => {
    trip.timers.forEach(clearTimeout);
    trip.away = trip.coming = false;
    setAway(false);
  };
  /** It comes back to a bar that may still be changing its shape. */
  const comeHome = () => {
    if (!trip.away) return;
    trip.timers.forEach(clearTimeout);
    trip.coming = true;
    trip.timers = [...[30, 150, 420, 800].map((ms) => window.setTimeout(tell, ms)), window.setTimeout(land, 2600)];
  };
  useApp("landed", () => trip.coming && land());

  const last = useRef<Phase>("idle");
  useEvents((e: Ev) => {
    switch (e.kind) {
      case "phase":
        if (last.current === "idle" && e.phase !== "idle") {
          failed.current = false;
          setFlash("");
          setSteps([]);
          setReply("");
          setError(null);
        }
        if (last.current !== "idle" && e.phase === "idle") {
          sense.current.look = null;
          if (!failed.current) feel("glad", 1500);
        }
        last.current = e.phase;
        if (!ROAMS.includes(e.phase)) comeHome();
        else if (trip.out) leaveBar();
        if (e.phase === "idle") trip.out = false;
        setPhase(e.phase);
        setTitle(e.label);
        if (e.phase === "idle") {
          setQuestion("");
          setHeard("");
        }
        if (e.phase !== "asking") setQuestion("");
        break;
      case "confirm":
        setAsk(e);
        setOpen("");
        break;
      case "confirm_end":
        setAsk(null);
        break;
      case "question":
        // Comes before the phase that keeps it on screen.
        setTimeout(() => setQuestion(e.text));
        break;
      case "say":
        setReply(e.text.length > LONG ? e.text : "");
        // A live voice says it itself.
        if (boot?.config.voice.speak && !(mic && boot.config.voice.ears === "live")) aloud(e.text);
        break;
      case "cost":
        setCost(e.cost);
        break;
      case "error":
        failed.current = true;
        feel("sorry", 4000);
        setError(e);
        break;
      case "cursor":
        trip.out = true;
        if (ROAMS.includes(last.current)) leaveBar();
        break;
      case "activity":
        setSteps((s) => [...s.slice(-29), e]);
        break;
      case "heard":
        setHeard(e.text);
        break;
      case "mic":
        setMic(e.on);
        if (!e.on) {
          sense.current.level = 0;
          setHeard("");
        }
        break;
      case "level":
        sense.current.level = e.level;
        break;
    }
  });

  const aloud = (t: string) => {
    if (!boot || !t) return;
    speechSynthesis.cancel();
    const u = new SpeechSynthesisUtterance(t.replace(/[*#`]/g, ""));
    if (boot.config.voice.language) u.lang = boot.config.voice.language;
    void invoke("speaking", { on: true });
    u.onend = u.onerror = () => setTimeout(() => void invoke("speaking", { on: false }), 350);
    speechSynthesis.speak(u);
  };

  const [shown, setShown] = useState(0);
  const [seen, setSeen] = useState(false);
  useApp("bar-shown", (on) => setSeen(on as boolean));
  useApp("bar-open", () => {
    setShown((n) => n + 1);
    setTyping(true);
    setTimeout(() => input.current?.focus(), 30);
  });

  // The window is only as big as what it shows: grow at once, shrink after
  // the content has moved.
  const size = useRef({ w: 0, h: 0, timer: 0 });
  const fit = useCallback(() => {
    const el = frame.current;
    if (!el) return;
    const w = el.offsetWidth;
    const h = el.offsetHeight;
    const s = size.current;
    clearTimeout(s.timer);
    const set = (w: number, h: number) => {
      if (w === s.w && h === s.h) return;
      s.w = w;
      s.h = h;
      void invoke("bar_size", { w, h });
    };
    set(Math.max(w, s.w), Math.max(h, s.h));
    s.timer = window.setTimeout(() => set(w, h), 420);
  }, []);
  useLayoutEffect(() => {
    const o = new ResizeObserver(fit);
    if (frame.current) o.observe(frame.current);
    return () => o.disconnect();
  }, [fit, boot === null]);

  const send = () => {
    const t = text.trim();
    if (!t) return;
    setText("");
    setTyping(false);
    setOpen("");
    void invoke("say", { text: t });
  };
  const leave = () => {
    if (open) setOpen("");
    else if (busy) setTyping(false);
    else void invoke("bar_close");
  };
  // It follows what you type, and naps when you leave it alone.
  useEffect(() => {
    setNap(false);
    if (busy) return;
    if (text) sense.current.look = [0.55 + Math.min(0.45, text.length / 90), 0.1];
    const rest = setTimeout(() => (sense.current.look = null), 1600);
    const sleep = setTimeout(() => setNap(true), NAP);
    return () => {
      clearTimeout(rest);
      clearTimeout(sleep);
    };
  }, [text, busy, mic, open, shown]);
  const toggleMic = () => void invoke("mic", { on: !mic });

  if (!boot) return null;
  const { config, cards } = boot;
  const picked = config.pick && cards[`${config.pick.endpoint}/${config.pick.model}`];
  const mood: Mood = busy ? MOOD[phase] : flash || (mic ? "listen" : nap ? "sleep" : "calm");
  const field = typing || phase === "asking";
  const talks = mic && config.voice.ears === "live";
  const listening = !talks || live === "ready" ? "Listening" : live === "connecting" ? "Connecting" : "Resting. Just speak.";
  const spent = config.show_cost && cost && (cost.today > 0 || cost.over) ? cost : null;
  const status = !busy && mic ? heard || listening : (phase === "working" || phase === "thinking") && title ? title : STATUS[phase];

  return (
    <div className="frame" ref={frame} data-dock={config.dock}>
      <div className={`top ${field ? "" : "aloft"} ${away ? "away" : ""}`}>
        <button
          ref={mark}
          className="mark"
          title="Drag to a corner"
          onPointerDown={(e) => {
            sense.current.bump++;
            setNap(false);
            drag(e.nativeEvent);
          }}
        >
          <Face mood={mood} senses={sense} size={64} off={!seen || away} />
        </button>
        <div
          className={`bar ${field ? "wide" : "small"} ${ask ? "alert" : ""}`}
          data-phase={phase}
          onKeyDown={(e) => {
            if (e.key === "Escape") leave();
          }}
        >
          {field ? (
            picked || busy ? (
              <form
                className="field"
                onSubmit={(e) => {
                  e.preventDefault();
                  send();
                }}
              >
                <input
                  ref={input}
                  autoFocus
                  value={text}
                  maxLength={8000}
                  aria-label="Tell Breeze what to do"
                  placeholder={
                    phase === "asking" ? "Answer here" : busy ? "Add something or change course" : mic ? heard || (listening === "Listening" ? "Listening. You can type too." : listening) : "What should Breeze do?"
                  }
                  onChange={(e) => setText(e.target.value)}
                />
                {text.trim() && (
                  <button className="icon go" aria-label="Send">
                    <ArrowUp size={17} />
                  </button>
                )}
              </form>
            ) : (
              <button className="field setup" onClick={() => void invoke("open_settings", { tab: "models" })}>
                {config.endpoints.length ? "Pick a model to start" : "Add your API key to start"}
              </button>
            )
          ) : (
            <button className="status" title="Type to Breeze" onClick={() => void invoke("bar_type")}>
              <bdi>{status}</bdi>
            </button>
          )}
          {spent && !text && (
            <button
              className={`cost ${spent.over ? "over" : ""}`}
              title={`About ${money(spent.today)} today and ${money(spent.month)} this month${spent.unpriced ? ", not counting models without a known price" : ""}`}
              onClick={() => void invoke("open_settings", { tab: "costs" })}
            >
              {money(spent.today)}
            </button>
          )}
          {phase === "paused" && (
            <button className="icon" aria-label="Go on now" title="Go on now" onClick={() => void invoke("resume")}>
              <Play size={15} />
            </button>
          )}
          {busy && steps.length > 0 && (
            <button className="icon" aria-label="What it did" aria-expanded={open === "steps"} title="What it did" onClick={() => setOpen(open === "steps" ? "" : "steps")}>
              <ChevronDown size={16} className={open === "steps" ? "up" : ""} />
            </button>
          )}
          <button className={`icon mic ${mic ? "on" : ""}`} aria-pressed={mic} aria-label="Microphone" title={mic ? "Stop listening" : "Talk to Breeze"} onClick={toggleMic}>
            {mic ? <Mic size={17} /> : <MicOff size={17} />}
          </button>
          {busy ? (
            <button className="stop" title="Stop (press Esc twice)" onClick={() => void invoke("stop")}>
              <Square size={11} fill="currentColor" /> Stop
            </button>
          ) : (
            <>
              {field && (
                <button className="chip" aria-expanded={open === "picker"} title="Choose the model" onClick={() => setOpen(open === "picker" ? "" : "picker")}>
                  <span>{picked ? picked.label : "Model"}</span>
                  <ChevronDown size={14} />
                </button>
              )}
              {field && (
                <button className="icon" aria-label="Settings" title="Settings" onClick={() => void invoke("open_settings", { tab: "" })}>
                  <Settings2 size={17} />
                </button>
              )}
              <button className="icon" aria-label="Close" title="Close" onClick={() => void invoke("bar_close")}>
                <X size={17} />
              </button>
            </>
          )}
        </div>
      </div>

      {ask && (
        <div className="card confirm" role="alertdialog" aria-label="Allow this?">
          <p>{ask.text}</p>
          {ask.why && <small>Breeze asks because {ask.why}.</small>}
          <div className="row">
            <button className="plain" onClick={() => void invoke("answer", { id: ask.id, yes: false })}>
              Don't
            </button>
            <button className="solid" onClick={() => void invoke("answer", { id: ask.id, yes: true })}>
              Allow
            </button>
          </div>
        </div>
      )}
      {!ask && question && (
        <div className="card">
          <p>{question}</p>
        </div>
      )}
      {error && (
        <div className="card error" role="alert">
          <p>{error.message}</p>
          <div className="row">
            <button className="plain" onClick={() => setError(null)}>
              Close
            </button>
            {["settings", "voice", "costs"].includes(error.fix) && (
              <button className="solid" onClick={() => void invoke("open_settings", { tab: error.fix === "settings" ? "models" : error.fix })}>
                Open settings
              </button>
            )}
            {(error.fix === "mic" || error.fix === "speech") && (
              <button className="solid" onClick={() => void invoke("windows_settings", { page: error.fix })}>
                Open Windows settings
              </button>
            )}
          </div>
        </div>
      )}
      {!ask && reply && (
        <div className="card reply">
          <p>{reply}</p>
          <div className="row">
            <button className="plain" onClick={() => setReply("")}>
              Close
            </button>
            <button
              className="plain"
              onClick={() => {
                void navigator.clipboard.writeText(reply).then(() => {
                  setCopied(true);
                  setTimeout(() => setCopied(false), 1500);
                });
              }}
            >
              <Copy size={14} /> {copied ? "Copied" : "Copy"}
            </button>
          </div>
        </div>
      )}
      {open === "steps" && (
        <ol className="card steps">
          {steps.slice(-8).map((s, i) => (
            <li key={i} className={s.ok ? "" : "bad"}>
              <code>{s.line}</code>
              {s.note && <small>{s.note}</small>}
            </li>
          ))}
        </ol>
      )}
      {open === "picker" && <Picker boot={boot} close={() => setOpen("")} />}
      {boot.problem && !busy && field && open === "" && (
        <div className="card">
          <p>{boot.problem}</p>
          <div className="row">
            <button className="solid" onClick={() => void invoke("open_settings", { tab: "behaviour" })}>
              Change shortcut
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

/** Drag the face sideways and the bar snaps to that side of the screen. */
function drag(down: PointerEvent) {
  const target = down.currentTarget as HTMLElement | null;
  target?.setPointerCapture(down.pointerId);
  const up = (e: PointerEvent) => {
    removeEventListener("pointerup", up);
    if (Math.abs(e.screenX - down.screenX) < 60) return;
    const at = e.screenX / screen.width;
    void invoke("bar_dock", { dock: at < 0.34 ? "left" : at > 0.66 ? "right" : "center" });
    setTimeout(() => dispatchEvent(new Event("resize")), 50);
  };
  addEventListener("pointerup", up);
}
