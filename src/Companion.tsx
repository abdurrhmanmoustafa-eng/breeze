import { emit } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";
import { Arrow } from "./Arrow";
import { Face, type Mood, senses } from "./Face";
import { type Ev, type Phase, useApp, useEvents } from "./lib";

type P = { x: number; y: number };
type Pulse = P & { n: number; kind: string };

const MOOD: Partial<Record<Phase, Mood>> = { thinking: "think", working: "work", paused: "hold" };
const CLICKS = ["click", "double", "right", "press"];
/** After the last step it stays this long before it goes home. */
const LINGER = 750;
const HOMEWARD = 460;
/** From the cursor's tip to the middle of the face. */
const BESIDE = { x: 46, y: 44 };
const still = matchMedia("(prefers-reduced-motion: reduce)").matches;

const clamp = (v: number, a: number, b: number) => Math.min(b, Math.max(a, v));
/** Off quickly, in slowly, like a hand. */
const ease = (k: number) => 1 - (1 - k) ** 3 * (1 + 3 * k);

/** Breeze's own cursor with the face at its side. While a task runs they are
 * out on the screen: they come from the bar, go to every spot Breeze works
 * at, show what can't be pointed at in words, and return to the bar. */
export function Companion({ px, py, mine, phase }: { px: (x: number) => number; py: (y: number) => number; mine: boolean; phase: Phase }) {
  const [out, setOut] = useState(false);
  const [face, setFace] = useState(false);
  const [leaving, setLeaving] = useState(false);
  const [act, setAct] = useState({ act: "", n: 0 });
  const [label, setLabel] = useState("");
  const [pulses, setPulses] = useState<Pulse[]>([]);
  const arrow = useRef<HTMLDivElement>(null);
  const pal = useRef<HTMLDivElement>(null);
  const note = useRef<HTMLDivElement>(null);
  const sense = useRef(senses());
  const timers = useRef<Record<string, number>>({});
  const count = useRef(0);
  const s = useRef({
    out: false,
    face: false,
    /** The face goes to the cursor or to its place in the bar. */
    goal: "cursor" as "cursor" | "home",
    home: null as P | null,
    tip: { x: 0, y: 0 },
    from: { x: 0, y: 0 },
    to: { x: 0, y: 0 },
    since: 0,
    ms: 0,
    straight: false,
    at: { x: 0, y: 0 },
    v: { x: 0, y: 0 },
    /** What to do once the bar has said where the face starts. */
    start: null as (() => void) | null,
  }).current;

  const later = (name: string, ms: number, f: () => void) => {
    clearTimeout(timers.current[name]);
    timers.current[name] = window.setTimeout(f, ms);
  };
  const stopTimer = (name: string) => clearTimeout(timers.current[name]);

  const go = (to: P, ms: number, straight = false) => {
    s.from = { ...s.tip };
    s.to = to;
    s.since = performance.now();
    s.ms = still ? 0 : ms;
    s.straight = straight;
  };
  /** Out of the bar, or out of nothing when the bar is closed. */
  const appear = (to: P) => {
    const from = s.home ?? to;
    if (!s.out) {
      s.tip = { ...from };
      s.to = { ...from };
      s.ms = 0;
    }
    if (!s.face) {
      s.at = { ...from };
      s.v = { x: 0, y: 0 };
    }
    s.out = s.face = true;
    s.goal = "cursor";
    setOut(true);
    setFace(true);
    setLeaving(false);
  };
  const away = () => {
    s.out = s.face = false;
    setOut(false);
    setFace(false);
    setLeaving(false);
    setLabel("");
    words.current = "";
    setPulses([]);
  };

  useApp("home", (p) => {
    const at = p as [number, number] | null;
    s.home = at && { x: px(at[0]), y: py(at[1]) };
    const start = s.start;
    s.start = null;
    start?.();
    if (s.out && s.goal === "home" && leaving && s.home) go(s.home, HOMEWARD);
  });

  useEvents((e: Ev) => {
    if (e.kind === "cursor") {
      stopTimer("leave");
      const to = { x: px(e.x), y: py(e.y) };
      const began = performance.now();
      const click = CLICKS.includes(e.act);
      const move = () => {
        s.start = null;
        stopTimer("start");
        appear(to);
        go(to, Math.max(0, e.ms - (performance.now() - began)), e.act === "drag");
        const n = ++count.current;
        // What it does there shows when it is there.
        later("act", s.ms, () => {
          setAct({ act: e.act, n });
          setLabel(e.label);
          if (click) {
            sense.current.bump++;
            setPulses((all) => [...all.slice(-3), { ...to, n, kind: e.act }]);
          }
        });
        if (e.ms > 0) setLabel(e.label);
        later("label", s.ms + 1700, () => setLabel(""));
      };
      // The face leaves from where the bar says it is.
      if (s.face) move();
      else {
        s.start = move;
        later("start", 90, move);
      }
    }
    if (e.kind === "cursor_hide" && s.out)
      later("leave", LINGER, () => {
        s.goal = "home";
        setLabel("");
        setLeaving(true);
        if (s.home) {
          go(s.home, HOMEWARD);
          // Whatever happens, it doesn't stay behind.
          later("leave", 1600, away);
        } else later("leave", 260, away);
      });
    if (e.kind === "phase" && s.out) {
      if (MOOD[e.phase]) {
        // Back from a question.
        if (s.goal === "home" && !leaving) appear(s.tip);
      } else if (e.phase !== "idle") s.goal = "home";
    }
  });

  useEffect(() => {
    if (!out) return;
    let raf = 0;
    let last = performance.now();
    const frame = (now: number) => {
      const dt = Math.min(0.05, Math.max(0, (now - last) / 1000));
      last = now;
      const k = s.ms > 0 ? clamp((now - s.since) / s.ms, 0, 1) : 1;
      const e = s.straight ? k : ease(k);
      const [dx, dy] = [s.to.x - s.from.x, s.to.y - s.from.y];
      // A slight curve, as a hand would draw it.
      const bow = s.straight ? 0 : Math.sin(Math.PI * e) * 0.07 * (dx < 0 ? -1 : 1);
      s.tip = { x: s.from.x + dx * e + dy * bow, y: s.from.y + dy * e - dx * bow };

      const side = { x: s.tip.x > innerWidth - 100 ? -1 : 1, y: s.tip.y > innerHeight - 100 ? -1 : 1 };
      const goal = s.goal === "home" ? (s.home ?? s.at) : { x: s.tip.x + BESIDE.x * side.x, y: s.tip.y + BESIDE.y * side.y };
      if (still) s.at = { ...goal };
      else {
        const steps = Math.ceil(dt / 0.009);
        for (let i = 0; i < steps; i++) {
          const h = dt / steps;
          for (const c of ["x", "y"] as const) {
            s.v[c] += ((goal[c] - s.at[c]) * 150 - s.v[c] * 21) * h;
            s.at[c] += s.v[c] * h;
          }
        }
      }
      const fast = Math.hypot(s.v.x, s.v.y);
      const go = clamp(fast / 700, 0, 1);
      // In flight it looks ahead; at rest it watches its cursor.
      const rest = { x: -0.55 * side.x, y: -0.6 * side.y };
      const ahead = fast > 1 ? { x: s.v.x / fast, y: s.v.y / fast } : rest;
      sense.current.go = go;
      sense.current.look = [rest.x + (ahead.x - rest.x) * go, rest.y + (ahead.y - rest.y) * go];

      if (arrow.current) arrow.current.style.transform = `translate(${s.tip.x}px, ${s.tip.y}px)`;
      if (pal.current) pal.current.style.transform = `translate(${s.at.x}px, ${s.at.y}px)`;
      if (note.current) {
        note.current.style.transform = `translate(${s.at.x + 32 * side.x}px, ${s.at.y}px)`;
        note.current.dataset.side = side.x < 0 ? "left" : "right";
      }
      if (s.face && s.goal === "home" && s.home && Math.hypot(s.at.x - s.home.x, s.at.y - s.home.y) < 7 && fast < 160) {
        s.face = false;
        setFace(false);
        void emit("landed");
        if (leavingNow.current) away();
      }
      raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);
    return () => cancelAnimationFrame(raf);
  }, [out]);
  const leavingNow = useRef(false);
  leavingNow.current = leaving;
  useEffect(() => () => Object.values(timers.current).forEach(clearTimeout), []);

  // The words stay while they fade.
  const words = useRef("");
  if (label) words.current = label;

  if (!out) return null;
  const down = act.act === "drag" || act.act === "press";
  return (
    <>
      {pulses.map((p) => (
        <i key={p.n} className="pulse" data-kind={p.kind} style={{ left: p.x, top: p.y }} onAnimationEnd={(e) => e.animationName === "pulse-end" && setPulses((all) => all.filter((x) => x.n !== p.n))}>
          <i />
          <i />
        </i>
      ))}
      <div ref={arrow} className={`ghost ${phase === "paused" || phase === "asking" || phase === "confirming" ? "still" : ""} ${leaving ? "leaving" : ""}`}>
        <svg width="46" height="46" viewBox="0 0 36 36">
          <g key={act.n} className={down ? "held" : CLICKS.includes(act.act) ? "tap" : ""}>
            <Arrow />
          </g>
        </svg>
      </div>
      {face && (
        <div ref={pal} className="pal" data-home={leaving || !MOOD[phase]}>
          <Face mood={MOOD[phase] ?? (leaving || phase === "idle" ? "glad" : "calm")} senses={sense} size={58} off={!mine} />
        </div>
      )}
      <div ref={note} className="doing" data-on={!!label && face && !leaving}>
        <span>{words.current}</span>
      </div>
    </>
  );
}
