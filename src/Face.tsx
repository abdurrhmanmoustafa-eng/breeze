import { type RefObject, useEffect, useRef } from "react";

export type Mood = "calm" | "listen" | "think" | "work" | "hold" | "wait" | "ask" | "glad" | "sorry" | "sleep";

/** What it reacts to between renders, read on every frame. */
export type Senses = {
  /** Loudness of the voice it hears, 0 to 1. */
  level: number;
  /** Where to look: right and down are positive, up to 1. Null: at ease. */
  look: [number, number] | null;
  /** Count up to make it jump: a click landed, or someone poked it. */
  bump: number;
  /** How fast it is flying, 0 to 1. */
  go: number;
};
export const senses = (): Senses => ({ level: 0, look: null, bump: 0, go: 0 });

type Pose = {
  tilt: number;
  x: number;
  y: number;
  /** Above 0 flat, below 0 tall. */
  squash: number;
  /** 1 faces right, -1 left. */
  turn: number;
  ex: number;
  ey: number;
  open: number;
  smile: number;
  wind: number;
};
const BODY = { w: 46, h: 32 };
const EASE: Record<keyof Pose, [stiff: number, damp: number]> = {
  tilt: [130, 15],
  x: [170, 18],
  y: [260, 15],
  squash: [330, 14],
  turn: [150, 20],
  ex: [240, 26],
  ey: [240, 26],
  open: [300, 28],
  smile: [260, 30],
  wind: [60, 15],
};
const KEYS = Object.keys(EASE) as (keyof Pose)[];
const clamp = (v: number, a: number, b: number) => Math.min(b, Math.max(a, v));
const mix = (a: number, b: number, k: number) => a + (b - a) * k;

/** The pose it is heading for: `t` seconds into this mood. */
function aim(mood: Mood, t: number, s: Senses): Pose {
  const [lx, ly] = s.look ?? [0, 0];
  const turn = s.look ? clamp(lx * 1.5, -1, 1) : 1;
  const p: Pose = { tilt: -15 * turn, x: 0, y: 0, squash: 0, turn, ex: lx * 1.8, ey: ly * 2.4, open: 1, smile: 0, wind: 0 };
  const wave = (speed: number) => Math.sin(t * speed);
  switch (mood) {
    case "calm":
      // Now and then it looks the other way.
      if (!s.look && t % 11 > 8.6 && t % 11 < 10.2) p.turn = -0.75;
      p.tilt = -15 * p.turn + wave(1.2) * 1.6;
      p.y = wave(1.7) * 0.9;
      break;
    case "listen":
      p.tilt = -15 * turn + wave(2.1) * 3;
      p.y = wave(2.6) * 0.8 - s.level * 3;
      p.open = 1.12;
      break;
    case "think":
      // It looks up and ponders, on the spot.
      p.turn = s.go > 0.15 ? turn : 0.45;
      p.tilt = -8 * p.turn + wave(1.3) * 1.5 - s.go * 6 * turn;
      p.ex = mix(0.6, p.ex, s.go);
      p.ey = mix(-3, p.ey, s.go);
      p.open = 0.9;
      p.y = wave(1.7) * 1.1;
      p.wind = s.go;
      break;
    case "work":
      // Wind and lean only while it flies.
      p.tilt = -9 * turn + ly * 14 * turn * s.go;
      p.y = wave(2) * 0.7;
      p.squash = 0.07 * s.go;
      p.wind = s.go;
      break;
    case "hold":
      p.tilt = -5 * turn;
      p.y = 2;
      p.squash = 0.07;
      p.ey = 1.2;
      p.open = 0.3;
      break;
    case "wait":
      // Little hops, so it is noticed.
      p.turn = 0.25;
      p.tilt = -6 + wave(3) * 3;
      p.y = t % 1.8 < 0.32 ? -7 : 0;
      p.squash = t % 1.8 < 0.32 ? -0.1 : 0;
      p.open = 1.3;
      break;
    case "ask":
      p.turn = 0.5;
      p.tilt = -25 + wave(1.4) * 2;
      p.ey = -1.4;
      p.open = 1.15;
      break;
    case "glad":
      p.smile = 1;
      p.tilt = -15 * turn + wave(9) * 7;
      p.y = Math.abs(wave(9)) * -5;
      break;
    case "sorry":
      p.turn = 0.4;
      p.tilt = 9;
      p.x = t < 0.5 ? Math.sin(t * 42) * 3 : 0;
      p.y = 2;
      p.ey = 3.4;
      p.open = 0.5;
      p.squash = 0.05;
      break;
    case "sleep":
      p.tilt = -3 + wave(1.1) * 1.2;
      p.y = 2;
      p.squash = 0.05 + wave(1.1) * 0.035;
      p.ey = 2;
      p.open = 0;
      break;
  }
  // A voice stretches it, whatever it is doing.
  p.squash -= s.level * 0.17;
  p.open *= 1 + s.level * 0.18;
  return p;
}

/** Breeze's face: a drop of sea glass with two eyes. It leans into the wind
 * while it flies, watches its own cursor, stretches with your voice, hops
 * when it needs you and naps when nothing is going on. */
export function Face({ mood, senses: input, size = 34, off = false }: { mood: Mood; senses?: RefObject<Senses>; size?: number; off?: boolean }) {
  const body = useRef<SVGGElement>(null);
  const eyes = useRef<(SVGPathElement | null)[]>([]);
  const wind = useRef<(SVGPathElement | null)[]>([]);
  const now = useRef<{ p: Pose; v: Pose; bump: number; blink: number } | null>(null);

  useEffect(() => {
    const none = senses();
    const sense = () => input?.current ?? none;
    const still = matchMedia("(prefers-reduced-motion: reduce)").matches;
    const zero = () => Object.fromEntries(KEYS.map((k) => [k, 0])) as Pose;
    const s = (now.current ??= { p: aim(mood, 0, sense()), v: zero(), bump: sense().bump, blink: 1.5 });
    let blinking = -1;

    const draw = (p: Pose, t: number, lid: number) => {
      body.current?.setAttribute("transform", `translate(${(32 + p.x).toFixed(2)} ${(33 + p.y).toFixed(2)}) rotate(${p.tilt.toFixed(2)}) scale(${(1 + p.squash * 0.8).toFixed(3)} ${(1 - p.squash).toFixed(3)})`);
      const h = 2.6 * Math.max(0, p.open);
      const shut = clamp(1 - p.open / 0.3, 0, 1);
      eyes.current.forEach((e, i) => {
        if (!e) return;
        const x = p.turn * 7.2 + p.ex + (i ? 1 : -1) * 6.2 * (1 - 0.08 * Math.abs(p.turn));
        const k = p.smile;
        // An open eye is upright; a smile is an arc; a closed eye is a line.
        const dot = (a: [number, number], b: [number, number], c: [number, number]) => `${mix(mix(a[0], c[0], shut), b[0], k).toFixed(2)} ${mix(mix(a[1], c[1], shut), b[1], k).toFixed(2)}`;
        e.setAttribute("d", `M${dot([0, -h], [-3.2, 1.8], [-3, 0])}Q${dot([0, 0], [0, -5.4], [0, 2.4])} ${dot([0, h], [3.2, 1.8], [3, 0])}`);
        e.setAttribute("stroke-width", mix(mix(5.4, 2.4, shut), 3, k).toFixed(2));
        e.setAttribute("transform", `translate(${x.toFixed(2)} ${(-4 + p.ey).toFixed(2)}) scale(1 ${mix(lid, 1, Math.max(k, shut)).toFixed(2)})`);
      });
      wind.current.forEach((w, i) => {
        if (!w) return;
        const side = p.turn < 0 ? 1 : -1;
        const len = [9, 13, 8][i]! * p.wind;
        const [x, y] = [side * [23, 26, 22][i]!, [-9, 0, 9][i]!];
        let d = "";
        for (let u = 0; u <= 1.001; u += 0.125) d += `${d ? "L" : "M"}${(x + side * len * u).toFixed(2)} ${(y + Math.sin(u * 5 - t * 13 + i * 1.7) * 1.7 * u).toFixed(2)}`;
        w.setAttribute("d", d);
        w.style.opacity = `${clamp(p.wind, 0, 1)}`;
      });
    };

    if (still) {
      now.current = null;
      draw(aim(mood, mood === "sorry" ? 1 : 0.42, sense()), 0.42, 1);
      return;
    }
    // Out of sight: no need to move.
    if (off) return;
    let raf = 0;
    let last = performance.now();
    let t = 0;
    const frame = (time: number) => {
      const dt = Math.min(0.05, (time - last) / 1000);
      last = time;
      t += dt;
      const input = sense();
      if (input.bump !== s.bump) {
        s.bump = input.bump;
        s.v.squash += 4.2;
        s.v.y += 26;
      }
      const to = aim(mood, t, input);
      // Small steps keep the springs steady on a slow frame.
      const steps = Math.ceil(dt / 0.009);
      for (let n = 0; n < steps; n++) {
        const h = dt / steps;
        for (const k of KEYS) {
          const [stiff, damp] = EASE[k];
          s.v[k] += ((to[k] - s.p[k]) * stiff - s.v[k] * damp) * h;
          s.p[k] += s.v[k] * h;
        }
      }
      s.p.squash = clamp(s.p.squash, -0.32, 0.36);
      s.blink -= dt;
      if (s.blink < 0 && blinking < 0) blinking = 0;
      let lid = 1;
      if (blinking >= 0) {
        blinking += dt;
        lid = blinking < 0.06 ? 1 - blinking / 0.066 : clamp((blinking - 0.06) / 0.1, 0.1, 1);
        if (blinking > 0.16) {
          blinking = -1;
          // Sometimes twice in a row.
          s.blink = Math.random() < 0.2 ? 0.12 : 2 + Math.random() * 3.5;
        }
      }
      draw(s.p, t, lid);
      raf = requestAnimationFrame(frame);
    };
    raf = requestAnimationFrame(frame);
    return () => cancelAnimationFrame(raf);
  }, [mood, input, off]);

  return (
    <svg className="face" data-mood={mood} width={size} height={size} viewBox="0 0 64 64" aria-hidden="true">
      <g ref={body}>
        {[0, 1, 2].map((i) => (
          <path key={i} className="gust" ref={(el) => void (wind.current[i] = el)} />
        ))}
        <rect className="skin" x={-BODY.w / 2} y={-BODY.h / 2} width={BODY.w} height={BODY.h} rx={BODY.h / 2} />
        {[0, 1].map((i) => (
          <path key={i} className="eye" ref={(el) => void (eyes.current[i] = el)} />
        ))}
      </g>
    </svg>
  );
}
