import { Copy, Settings2, Square } from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { Face, type Mood, senses } from "./Face";
import { type Ev, hears, invoke, type Phase, useApp, useBoot, useEvents } from "./lib";
import { type LiveEv, liveVoice, warmUp } from "./live";

const LONG = 220;
const STATUS: Record<Phase, string> = {
  idle: "",
  thinking: "Looking",
  working: "Working",
  paused: "Paused for you",
  confirming: "Waiting for your OK",
  asking: "Your turn",
};
const MOOD: Record<Phase, Mood> = { idle: "calm", thinking: "think", working: "work", paused: "hold", confirming: "wait", asking: "ask" };
/** The face travels with the cursor then; see Companion. */
const ROAMS: Phase[] = ["thinking", "working", "paused"];
/** Called by voice while it was away, it leaves again after this long. */
const VISIT = 7000;

type Words = { text: string; whose: "mine" | "name" | "maybe" };

/** The face at the top of the screen, and under it a tiny bar: a place to
 * type that says what is going on, and one button. */
export function Bar() {
  const [boot] = useBoot();
  const [phase, setPhase] = useState<Phase>("idle");
  const [title, setTitle] = useState("");
  const [typing, setTyping] = useState(true);
  const [text, setText] = useState("");
  const [hearing, setHearing] = useState(boot?.hearing);
  const [heard, setHeard] = useState<Words | null>(null);
  const [ask, setAsk] = useState<{ id: number; text: string; why: string } | null>(null);
  const [question, setQuestion] = useState("");
  const [error, setError] = useState<{ message: string; fix: string } | null>(null);
  const [reply, setReply] = useState("");
  const [copied, setCopied] = useState(false);
  const [live, setLive] = useState<"connecting" | "ready" | "resting">("connecting");
  const sense = useRef(senses());
  const mark = useRef<HTMLButtonElement>(null);
  const [flash, setFlash] = useState<"glad" | "sorry" | "">("");
  const flashing = useRef(0);
  const failed = useRef(false);
  const [away, setAway] = useState(false);
  /** On its way home: its place opens now, before anyone reaches for a card. */
  const [back, setBack] = useState(false);
  const trip = useRef({ out: false, away: false, coming: false, timers: [] as number[] }).current;
  const input = useRef<HTMLInputElement>(null);
  const frame = useRef<HTMLDivElement>(null);
  const busy = phase !== "idle";
  const talks = !!boot && boot.config.voice.ears === "live" && hearing?.state === "ready";

  useEffect(() => {
    if (boot) setHearing(boot.hearing);
    if (boot?.config.voice.ears === "live" && !/gemini/i.test(boot.config.voice.live_model)) warmUp();
  }, [boot]);

  const voice = useRef<((e: LiveEv) => void) | null>(null);
  voice.current ??= liveVoice((n) => (sense.current.level = n));
  useApp("live", (p) => {
    const e = p as LiveEv;
    if (e.kind === "level") {
      sense.current.level = e.level;
      return;
    }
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
    setBack(false);
    if (trip.away) return;
    trip.away = true;
    tell();
    setAway(true);
  };
  const land = () => {
    trip.timers.forEach(clearTimeout);
    trip.away = trip.coming = false;
    setAway(false);
    setBack(false);
  };
  /** It comes back to a bar that may still be changing its shape. */
  const comeHome = () => {
    if (!trip.away) return;
    trip.timers.forEach(clearTimeout);
    trip.coming = true;
    setBack(true);
    trip.timers = [...[30, 150, 420, 800].map((ms) => window.setTimeout(tell, ms)), window.setTimeout(land, 2600)];
  };
  useApp("landed", () => trip.coming && land());

  // What it hears stays until something takes its place, but not for ever.
  const forget = useRef(0);
  const hear = (w: Words | null, ms = 16_000) => {
    clearTimeout(forget.current);
    setHeard(w);
    if (w) forget.current = window.setTimeout(() => setHeard(null), ms);
  };

  const last = useRef<Phase>("idle");
  useEvents((e: Ev) => {
    switch (e.kind) {
      case "phase":
        if (last.current === "idle" && e.phase !== "idle") {
          failed.current = false;
          setFlash("");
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
        if (e.phase !== "asking") setQuestion("");
        break;
      case "confirm":
        setAsk(e);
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
        if (boot?.config.voice.speak && !talks) aloud(e.text);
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
      case "heard":
        // Talk that is not for Breeze is none of its business.
        if (e.whose === "other") hear(null);
        else if (e.whose === "name") hear({ text: "Yes?", whose: "name" }, 10_000);
        else if (e.text) hear({ text: e.text, whose: e.whose }, e.done && e.whose === "mine" ? 1800 : 16_000);
        break;
      case "ears":
        setHearing(e);
        if (e.state !== "ready") {
          sense.current.level = 0;
          hear(null);
        }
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

  const [seen, setSeen] = useState(false);
  const [visit, setVisit] = useState(false);
  useApp("bar-shown", (on) => setSeen(on as boolean));
  useApp("bar-visit", () => {
    setVisit(true);
    setTyping(false);
  });
  useApp("bar-open", () => {
    setVisit(false);
    setTyping(true);
    setTimeout(() => input.current?.focus(), 30);
  });
  useEffect(() => {
    // A click takes the keyboard away and gives it back in a moment. Nothing
    // may move or vanish under the mouse until its button is up again.
    let left = 0;
    const blur = () => {
      clearTimeout(left);
      left = window.setTimeout(() => !document.hasFocus() && setTyping(false), 250);
    };
    addEventListener("blur", blur);
    return () => {
      clearTimeout(left);
      removeEventListener("blur", blur);
    };
  }, []);
  const quiet = !busy && !ask && !question && !error && !reply && !heard && !typing && !text;
  useEffect(() => {
    if (!visit || !quiet) return;
    const t = setTimeout(() => {
      setVisit(false);
      void invoke("bar_close");
    }, VISIT);
    return () => clearTimeout(t);
  }, [visit, quiet]);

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
    input.current?.blur();
    void invoke("say", { text: t });
  };
  // It follows what you type.
  useEffect(() => {
    if (busy || !text) return;
    sense.current.look = [Math.min(0.6, text.length / 60 - 0.3), 0.5];
    const rest = setTimeout(() => (sense.current.look = null), 1600);
    return () => clearTimeout(rest);
  }, [text, busy]);

  if (!boot) return null;
  const { config, cards } = boot;
  const picked = !!config.pick && !!cards[`${config.pick.endpoint}/${config.pick.model}`];
  const on = config.voice.listen;
  const mood: Mood = busy ? MOOD[phase] : flash || (heard ? (heard.whose === "mine" ? "listen" : "ask") : on ? "calm" : "sleep");
  const state = talks && live !== "ready" ? (live === "connecting" ? "Connecting" : "Resting. Just speak.") : hears(hearing);
  const calm = hearing?.state === "ready" || hearing?.state === "off" || !hearing;
  const line =
    heard?.text ??
    (typing && phase === "asking"
      ? "Answer here"
      : typing && busy
        ? "Change course"
        : busy
          ? ((phase === "working" || phase === "thinking") && title) || STATUS[phase]
          : typing && calm
            ? hearing?.state === "ready"
              ? "Type or just talk"
              : "Type here"
            : state);
  const listens = hearing?.state === "ready" && config.voice.ears === "local" && !config.voice.told && typing && !busy && picked;

  const card = !!(ask || question || error || reply);

  return (
    <div className="frame" ref={frame} data-dock={config.dock}>
      <div className={`top ${away ? "away" : ""} ${away && !back && !card ? "shut" : ""}`}>
        <button
          ref={mark}
          className="mark"
          aria-pressed={on}
          aria-label="Listen"
          title={on ? "Listening. Click to pause." : "Not listening. Click to listen."}
          onPointerDown={(e) => {
            sense.current.bump++;
            poke(e.nativeEvent, () => void invoke("mic", { on: !on }));
          }}
          onKeyDown={(e) => (e.key === "Enter" || e.key === " ") && void invoke("mic", { on: !on })}
        >
          <Face mood={mood} senses={sense} size={76} off={!seen || away} />
        </button>
        <div
          className={`pill ${ask ? "alert" : ""}`}
          data-phase={phase}
          data-typing={typing}
          onKeyDown={(e) => {
            if (e.key !== "Escape") return;
            if (busy) {
              setTyping(false);
              input.current?.blur();
            } else void invoke("bar_close");
          }}
        >
          {picked || busy ? (
            <form
              className="field"
              onSubmit={(e) => {
                e.preventDefault();
                send();
              }}
              // The window takes the keyboard only when you want to type.
              onPointerDown={() => {
                if (phase === "paused") void invoke("resume");
                else if (!typing || !document.hasFocus()) void invoke("bar_type");
              }}
            >
              <input ref={input} autoFocus value={text} maxLength={8000} aria-label="Tell Breeze what to do" onChange={(e) => setText(e.target.value)} />
              {text ? (
                <span className="room" aria-hidden="true">
                  {text}
                </span>
              ) : (
                <span className="says" data-whose={heard?.whose ?? (busy && !typing ? "work" : "")} role="status">
                  <bdi>{line}</bdi>
                </span>
              )}
            </form>
          ) : (
            <button className="setup" onClick={() => void invoke("open_settings", { tab: "models" })}>
              {config.endpoints.length ? "Pick a model" : "Add your API key"}
            </button>
          )}
          {busy ? (
            <button className="dot stop" aria-label="Stop" title="Stop (press Esc twice)" onClick={() => void invoke("stop")}>
              <Square size={9} fill="currentColor" strokeWidth={0} />
            </button>
          ) : (
            <button className="dot" aria-label="Settings" title="Settings" onClick={() => void invoke("open_settings", { tab: "" })}>
              <Settings2 size={14} />
            </button>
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
      {listens && (
        <div className="card">
          <p>Breeze now listens all the time, so you can just talk to it. The sound stays on this PC. Click its face to pause.</p>
          <div className="row">
            <button className="solid" onClick={() => void invoke("save_settings", { patch: { voice: { ...config.voice, told: true } } })}>
              Got it
            </button>
          </div>
        </div>
      )}
      {boot.problem && !busy && typing && !listens && (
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

/** A click on the face, or a drag: then the bar snaps to that side of the
 * screen. */
function poke(down: PointerEvent, click: () => void) {
  const target = down.currentTarget as HTMLElement | null;
  target?.setPointerCapture(down.pointerId);
  const up = (e: PointerEvent) => {
    removeEventListener("pointerup", up);
    const far = Math.abs(e.screenX - down.screenX);
    if (far < 8) click();
    if (far < 60) return;
    const at = e.screenX / screen.width;
    void invoke("bar_dock", { dock: at < 0.34 ? "left" : at > 0.66 ? "right" : "center" });
    setTimeout(() => dispatchEvent(new Event("resize")), 50);
  };
  addEventListener("pointerup", up);
}
