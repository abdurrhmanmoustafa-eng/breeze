import { invoke as raw } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { useEffect, useRef, useState } from "react";

/** `claude_code`: the user's own Claude Code on this PC, not an address. */
export type Api = "auto" | "chat" | "responses" | "anthropic" | "claude_code";
export type Model = {
  id: string;
  name: string | null;
  manual: boolean;
  api: Api | null;
  vision: boolean | null;
  space: "pixels" | "grid" | null;
  no_effort: boolean;
  limit: string | null;
  click_error: number | null;
  first_action: number | null;
  price: Price | null;
};
/** Dollars per million tokens. */
export type Price = { input: number; output: number; cached: number | null };
export type Endpoint = {
  id: string;
  name: string;
  preset: string;
  base_url: string;
  api: Api;
  headers: [string, string][];
  models: Model[];
  allow_http: boolean;
  /** Claude Code: the API key set on this PC, not the plan. */
  use_key: boolean;
};
export type Voice = {
  listen: boolean;
  /** The user has read that it listens all the time. */
  told: boolean;
  /** Only what is said with its name. */
  name_only: boolean;
  ears: "local" | "windows" | "endpoint" | "live";
  endpoint: string | null;
  model: string;
  language: string;
  speak: boolean;
  live_endpoint: string | null;
  live_model: string;
  live_voice: string;
};
export type Config = {
  endpoints: Endpoint[];
  pick: { endpoint: string; model: string } | null;
  thinking: "quick" | "balanced" | "thorough";
  pace: "deliberate" | "balanced" | "fast";
  shortcut: string;
  instructions: string;
  remember: boolean;
  memory: string[];
  voice: Voice;
  keep_pointer: boolean;
  resume: boolean;
  visible_in_capture: boolean;
  theme: "auto" | "light" | "dark";
  dock: "left" | "center" | "right";
  max_turns: number;
  limit: number;
  limit_per: "day" | "month";
  auto_update: boolean;
  color: string;
  private: string[];
};
export type Cost = { today: number; month: number; unpriced: boolean; limit: number; per: "day" | "month"; over: boolean };
export type Used = { requests: number; input: number; cached: number; output: number; active: number; paused: number; dollars: number; unpriced: boolean };
export type Card = { label: string; blocked: string | null; vision: boolean | null; trait_: string; live: boolean; hands: boolean; price: Price | null };
export type Speed = { ok: boolean; message: string; quick: number | null; first: number | null; total: number | null; steps: number };
/** Name, colour, and the colour it turns when it needs an answer. */
export type Hue = [name: string, own: string, ask: string];
export type Boot = {
  colors: Hue[];
  config: Config;
  keys: string[];
  cards: Record<string, Card>;
  problem: string | null;
  version: string;
  screen: [number, number, number, number];
  hearing: Hearing;
  cost: Cost;
};
/** `fetching`: the speech model is on its way, `part` of 1 is here. */
export type Hearing = { state: "off" | "fetching" | "loading" | "ready" | "silent" | "nomic" | "problem"; part: number; note: string };
/** Where a new version of Breeze is. */
export type Update =
  | { state: "unknown" | "looking" | "current" }
  | { state: "fetching"; version: string; part: number }
  | { state: "ready" | "found"; version: string }
  | { state: "problem"; message: string };
export type Report = { ok: boolean; message: string; seconds: number };
export type Phase = "idle" | "thinking" | "working" | "paused" | "confirming" | "asking";
export type Task = { id: number; text: string; state: "todo" | "now" | "done" };
export type Shape = {
  shape: string;
  x?: number;
  y?: number;
  w?: number;
  h?: number;
  r?: number;
  x1?: number;
  y1?: number;
  x2?: number;
  y2?: number;
  n?: number;
  width?: number;
  pts?: [number, number][];
  label?: string;
  text?: string;
  color?: string;
};
export type Ev =
  | { kind: "phase"; phase: Phase; label: string }
  | { kind: "say"; text: string }
  | { kind: "cursor"; x: number; y: number; act: string; ms: number; label: string }
  | { kind: "cursor_hide" }
  | { kind: "draw"; id: string; shape: Shape; keep: boolean }
  | { kind: "erase"; id: string }
  | { kind: "clear" }
  | { kind: "style"; size: number | null; color: string | null }
  | { kind: "tasks"; items: Task[] }
  | { kind: "confirm"; id: number; text: string; why: string }
  | { kind: "confirm_end"; id: number }
  | { kind: "question"; text: string }
  | { kind: "activity"; line: string; ok: boolean; note: string }
  | { kind: "error"; message: string; fix: "" | "settings" | "mic" | "speech" | "voice" | "costs" }
  | { kind: "heard"; text: string; done: boolean; whose: "mine" | "name" | "maybe" | "other" }
  | ({ kind: "ears" } & Hearing)
  | { kind: "ended"; how: string }
  | { kind: "cost"; cost: Cost }
  | { kind: "settings" };

export const invoke = <T = void>(cmd: string, args?: Record<string, unknown>) => raw<T>(cmd, args);

/** Hear every engine event. The handler may change between renders. */
export function useEvents(f: (e: Ev) => void) {
  const ref = useRef(f);
  ref.current = f;
  useEffect(() => {
    const off = listen<Ev>("breeze", (e) => ref.current(e.payload));
    return () => void off.then((f) => f());
  }, []);
}

export function useApp(name: string, f: (payload: unknown) => void) {
  const ref = useRef(f);
  ref.current = f;
  useEffect(() => {
    const off = listen(name, (e) => ref.current(e.payload));
    return () => void off.then((f) => f());
  }, [name]);
}

/** Dress this window in Breeze's colour. The styles derive the rest from it;
 * the first colour is the original look, written out in full. */
export function paint([name, own, ask]: Hue) {
  const root = document.documentElement;
  if (name === "breeze") delete root.dataset.color;
  else root.dataset.color = name;
  root.style.setProperty("--hue", own);
  root.style.setProperty("--ask", ask);
}

export function useUpdate(): Update {
  const [u, set] = useState<Update>({ state: "unknown" });
  useEffect(() => void invoke<Update>("update").then((x) => x && set(x)), []);
  useApp("update", (x) => set(x as Update));
  return u;
}

/** Settings and model cards, read again whenever they change. */
export function useBoot(): [Boot | null, () => void] {
  const [boot, set] = useState<Boot | null>(null);
  const read = () => void invoke<Boot>("boot").then(set);
  useEffect(read, []);
  useEvents((e) => e.kind === "settings" && read());
  const hue = boot?.colors.find((c) => c[0] === boot.config.color) ?? boot?.colors[0];
  useEffect(() => hue && paint(hue), [hue?.[0]]);
  const theme = boot?.config.theme;
  useEffect(() => {
    if (theme && theme !== "auto") document.documentElement.dataset.theme = theme;
    else delete document.documentElement.dataset.theme;
  }, [theme]);
  return [boot, read];
}

export const COLORS: Record<string, string> = {
  red: "#ff5a4d",
  orange: "#ff9330",
  yellow: "#ffd23f",
  green: "#46c768",
  mint: "#5fe0b7",
  teal: "#1fb5a6",
  cyan: "#38cdf0",
  blue: "#3f8cff",
  indigo: "#6c6cff",
  purple: "#a86bff",
  pink: "#ff6fae",
  brown: "#b07b4f",
  gray: "#9aa5a2",
  white: "#ffffff",
  black: "#101514",
};
export const color = (c?: string | null) => (c ? (COLORS[c] ?? c) : undefined);

/** How its hearing is, in a few words. */
export const hears = (h?: Hearing) => {
  switch (h?.state) {
    case "ready":
      return "Listening";
    case "fetching":
      return `Getting ready to listen, ${Math.round(h.part * 100)}%`;
    case "loading":
      return "Getting ready to listen";
    case "silent":
      return "No sound from the microphone";
    case "nomic":
      return "No microphone";
    case "problem":
      return "Can't listen";
    default:
      return "Not listening";
  }
};

/** Small sums keep their cents, tiny ones say so. */
export const money = (n: number) => (n === 0 ? "$0" : n < 0.01 ? "under 1¢" : `$${n.toFixed(2)}`);
