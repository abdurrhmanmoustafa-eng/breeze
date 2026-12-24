import { Check, X } from "lucide-react";
import { type CSSProperties, useEffect, useMemo, useRef, useState } from "react";
import { Companion } from "./Companion";
import { color, type Ev, invoke, type Phase, type Shape, type Task, useApp, useBoot, useEvents } from "./lib";

type Drawing = { id: string; s: Shape };
type Box = [number, number, number, number];

const INK = "var(--draw)";

/** One see-through window per monitor: Breeze's cursor, drawings, captions
 * and checklist. The engine speaks in desktop pixels; `at` turns them into
 * this window's. */
export function Overlay({ label }: { label: string }) {
  const [boot] = useBoot();
  const [drawings, setDrawings] = useState<Drawing[]>([]);
  const [caption, setCaption] = useState<{ text: string; n: number } | null>(null);
  const [look, setLook] = useState<{ size: number; color: string | null }>({ size: 1, color: null });
  const [tasks, setTasks] = useState<Task[]>([]);
  const [phase, setPhase] = useState<Phase>("idle");
  const [mine, setMine] = useState(label === "overlay-1");
  const [hover, setHover] = useState<string | null>(null);
  const count = useRef(0);
  const solid = useRef(false);

  const [ox, oy, sw, sh] = boot?.screen ?? [0, 0, 1, 1];
  const k = devicePixelRatio;
  const px = (x: number) => (x - ox) / k;
  const py = (y: number) => (y - oy) / k;
  const here = (x: number, y: number) => x >= ox && y >= oy && x < ox + sw && y < oy + sh;

  useEvents((e: Ev) => {
    switch (e.kind) {
      case "phase":
        setPhase(e.phase);
        break;
      case "cursor":
        setMine(here(e.x, e.y));
        break;
      case "draw":
        setDrawings((d) => [...d.filter((x) => x.id !== e.id), { id: e.id, s: e.shape }]);
        break;
      case "erase":
        setDrawings((d) => d.filter((x) => x.id !== e.id));
        break;
      case "clear":
        setDrawings([]);
        setCaption(null);
        break;
      case "say":
        setCaption({ text: e.text, n: ++count.current });
        break;
      case "question":
        setCaption({ text: e.text, n: ++count.current });
        break;
      case "style":
        setLook((l) => ({ size: e.size ?? l.size, color: e.color ?? l.color }));
        // Asked for with the caption still up, or just gone: show the change.
        setCaption((c) => c && { ...c, n: c.n });
        break;
      case "tasks":
        setTasks(e.items);
        break;
    }
  });

  // Captions stay as long as they take to read, twice.
  useEffect(() => {
    if (!caption) return;
    const t = setTimeout(() => setCaption(null), Math.min(30000, 4500 + caption.text.length * 75));
    return () => clearTimeout(t);
  }, [caption, look]);
  useEffect(() => {
    if (phase !== "idle" || !tasks.length) return;
    const t = setTimeout(() => setTasks([]), 6000);
    return () => clearTimeout(t);
  }, [phase, tasks.length]);

  useEffect(() => void invoke("overlay_drawings", { on: drawings.length > 0 }), [drawings.length > 0]);

  // The window lets every click through, except on a close button.
  const grab = (on: boolean) => {
    if (solid.current === on) return;
    solid.current = on;
    void invoke("overlay_solid", { on });
  };
  const boxes = useMemo(() => drawings.map((d) => ({ id: d.id, box: bounds(d.s).map((v, i) => (v - (i % 2 ? oy : ox)) / k) as Box })), [drawings, ox, oy, k]);
  useApp("pointer", (p) => {
    const [x, y] = [px((p as number[])[0]!), py((p as number[])[1]!)];
    const on = (id: string | null) => boxes.find((b) => b.id === id);
    const near = (b: Box, by: number) => x > b[0] - by && y > b[1] - by && x < b[2] + by && y < b[3] + by;
    const button = (b: Box) => Math.hypot(x - close(b)[0], y - close(b)[1]) < 15;
    // Stay with the current one while the pointer travels to its button.
    const now = on(hover);
    const next = now && (near(now.box, 10) || Math.hypot(x - close(now.box)[0], y - close(now.box)[1]) < 34) ? now : [...boxes].reverse().find((b) => near(b.box, 6));
    setHover(next?.id ?? null);
    grab(!!next && button(next.box));
  });
  const dismiss = (id: string) => {
    setDrawings((d) => d.filter((x) => x.id !== id));
    setHover(null);
    grab(false);
    void invoke("dismiss", { id });
  };

  if (!boot) return null;
  const hovered = boxes.find((b) => b.id === hover);
  return (
    <div className="overlay">
      <svg className="ink" width="100%" height="100%">
        <g transform={`scale(${1 / k}) translate(${-ox} ${-oy})`}>
          {drawings.map((d) => (
            <Ink key={d.id} s={d.s} k={k} />
          ))}
        </g>
      </svg>
      {drawings.map((d) => (
        <Tag key={d.id} s={d.s} px={px} py={py} />
      ))}
      {hovered && (
        <button className="dismiss" aria-label="Remove this drawing" style={{ left: close(hovered.box)[0], top: close(hovered.box)[1] }} onClick={() => dismiss(hovered.id)}>
          <X size={13} strokeWidth={2.6} />
        </button>
      )}
      <Companion px={px} py={py} mine={mine} phase={phase} />
      {tasks.length > 0 && mine && (
        <ol className="tasks">
          {tasks.map((t) => (
            <li key={t.id} data-state={t.state}>
              <i>{t.state === "done" && <Check size={12} strokeWidth={3} />}</i>
              {t.text}
            </li>
          ))}
        </ol>
      )}
      {caption && mine && <Caption key={caption.n} text={caption.text} look={look} />}
    </div>
  );
}

function Caption({ text, look }: { text: string; look: { size: number; color: string | null } }) {
  const long = text.length > 220;
  const shown = text.length > 900 ? `${text.slice(0, 880)}… (all of it is in the bar)` : text;
  const style = { "--size": look.size, "--tint": color(look.color) } as CSSProperties;
  let i = 0;
  return (
    <div className={`caption ${long ? "long" : ""}`} style={style} aria-live="polite">
      <p>
        {shown.split("\n").map((line, n) => (
          <span key={n} className="line">
            {line.split(/(\s+)/).map((w, j) => (
              <span key={j} style={{ animationDelay: `${Math.min(i++ * 14, 700)}ms` }}>
                {w}
              </span>
            ))}
          </span>
        ))}
      </p>
    </div>
  );
}

const PAD = 4;
export function bounds(s: Shape): Box {
  const { x = 0, y = 0 } = s;
  if (s.pts?.length) {
    const xs = s.pts.map((p) => p[0]);
    const ys = s.pts.map((p) => p[1]);
    return [Math.min(...xs) - PAD, Math.min(...ys) - PAD, Math.max(...xs) + PAD, Math.max(...ys) + PAD];
  }
  if (s.x1 !== undefined) return [Math.min(s.x1, s.x2!) - PAD, Math.min(s.y1!, s.y2!) - PAD, Math.max(s.x1, s.x2!) + PAD, Math.max(s.y1!, s.y2!) + PAD];
  if (s.r !== undefined) return [x - s.r, y - s.r, x + s.r, y + s.r];
  if (s.w !== undefined) return [x, y, x + s.w, y + (s.h ?? 0)];
  const len = Math.min(320, 40 + (s.text ?? s.label ?? "").length * 8) * devicePixelRatio;
  if (s.shape === "point") return [x - 22, y - 22, x + 22, y + 22];
  if (s.shape === "step") return [x - 16, y - 16, x + 16, y + 16];
  return [x, y, x + len, y + 34 * devicePixelRatio];
}
/** The close button sits on the drawing's top right corner. */
const close = (b: Box): [number, number] => [Math.min(innerWidth - 14, Math.max(14, b[2] + 4)), Math.min(innerHeight - 14, Math.max(14, b[1] - 4))];

function smooth(p: [number, number][]) {
  if (p.length < 3) return `M${p.map((q) => q.join(" ")).join("L")}`;
  let d = `M${p[0]!.join(" ")}`;
  for (let i = 0; i < p.length - 1; i++) {
    const a = p[Math.max(0, i - 1)]!;
    const b = p[i]!;
    const c = p[i + 1]!;
    const e = p[Math.min(p.length - 1, i + 2)]!;
    d += `C${b[0] + (c[0] - a[0]) / 6} ${b[1] + (c[1] - a[1]) / 6} ${c[0] - (e[0] - b[0]) / 6} ${c[1] - (e[1] - b[1]) / 6} ${c[0]} ${c[1]}`;
  }
  return d;
}

function Ink({ s, k }: { s: Shape; k: number }) {
  const c = color(s.color) ?? INK;
  const { x = 0, y = 0, w = 0, h = 0, r = 0 } = s;
  const wide = (s.width ?? (s.shape === "marker" ? 16 : 3.5)) * k;
  let d = "";
  switch (s.shape) {
    case "box": {
      const q = Math.min(10 * k, w / 3, h / 3);
      d = `M${x + q} ${y}H${x + w - q}Q${x + w} ${y} ${x + w} ${y + q}V${y + h - q}Q${x + w} ${y + h} ${x + w - q} ${y + h}H${x + q}Q${x} ${y + h} ${x} ${y + h - q}V${y + q}Q${x} ${y} ${x + q} ${y}`;
      break;
    }
    case "circle":
    case "ellipse": {
      const [rx, ry] = s.shape === "circle" ? [r, r] : [w / 2, h / 2];
      const [cx, cy] = s.shape === "circle" ? [x, y] : [x + rx, y + ry];
      d = `M${cx - rx} ${cy}a${rx} ${ry} 0 1 1 ${2 * rx} 0a${rx} ${ry} 0 1 1 ${-2 * rx} 0`;
      break;
    }
    case "line":
      d = `M${s.x1} ${s.y1}L${s.x2} ${s.y2}`;
      break;
    case "arrow": {
      const [ax, ay, bx, by] = [s.x1!, s.y1!, s.x2!, s.y2!];
      const len = Math.hypot(bx - ax, by - ay) || 1;
      const bend = Math.min(len * 0.18, 60 * k);
      const [mx, my] = [(ax + bx) / 2 - ((by - ay) / len) * bend, (ay + by) / 2 + ((bx - ax) / len) * bend];
      const t = Math.atan2(by - my, bx - mx);
      const tip = Math.min(18 * k, len / 2);
      const leg = (a: number) => `${bx - tip * Math.cos(t + a)} ${by - tip * Math.sin(t + a)}`;
      d = `M${ax} ${ay}Q${mx} ${my} ${bx} ${by}M${leg(0.5)}L${bx} ${by}L${leg(-0.5)}`;
      break;
    }
    case "stroke":
    case "marker":
      d = smooth(s.pts ?? []);
      break;
    case "point":
      return (
        <g className="spot" style={{ transformOrigin: `${x}px ${y}px` }}>
          <circle cx={x} cy={y} r={22 * k} fill={c} opacity="0.18" />
          <circle cx={x} cy={y} r={13 * k} fill="none" stroke="var(--case)" strokeWidth={6 * k} />
          <circle cx={x} cy={y} r={13 * k} fill="none" stroke={c} strokeWidth={3 * k} />
        </g>
      );
  }
  if (!d) return null;
  if (s.shape === "marker") return <path className="stroke" pathLength={1} d={d} stroke={c} strokeWidth={wide} opacity="0.45" />;
  return (
    <>
      {/* A pale edge keeps the line readable on any background. */}
      <path className="stroke edge" pathLength={1} d={d} strokeWidth={wide + 3 * k} />
      <path className="stroke" pathLength={1} d={d} stroke={c} strokeWidth={wide} />
    </>
  );
}

/** Words and badges are HTML, so they wrap and use the system font. */
function Tag({ s, px, py }: { s: Shape; px: (v: number) => number; py: (v: number) => number }) {
  const words = s.text ?? s.label;
  const c = color(s.color) ?? INK;
  const b = bounds(s);
  const style = { "--ink": c } as CSSProperties;
  if (s.shape === "step")
    return (
      <div className="step" style={{ ...style, left: px(s.x!), top: py(s.y!) }}>
        <b>{s.n}</b>
        {words && <span>{words}</span>}
      </div>
    );
  if (!words) return null;
  if (s.shape === "text")
    return (
      <div className="words" style={{ ...style, left: px(s.x!), top: py(s.y!), fontSize: s.width ? 12 + s.width * 3 : 28 }}>
        {words}
      </div>
    );
  const own = s.shape === "label" || s.shape === "card";
  const left = own ? px(s.x!) : s.shape === "arrow" ? px(s.x1!) : px(b[0]);
  // Above the shape when there is room, below when not.
  const top = own ? py(s.y!) : s.shape === "arrow" ? py(s.y1!) : py(b[1]) - 34;
  const place: CSSProperties = own
    ? { left, top }
    : s.shape === "arrow"
      ? { left, top, transform: `translate(-50%, ${s.y1! < s.y2! ? "-115%" : "15%"})` }
      : s.shape === "point"
        ? { left: px(s.x!) + 24, top: py(s.y!) - 14 }
        : { left: Math.max(6, left), top: top < 4 ? py(b[3]) + 8 : top };
  return (
    <div className={s.shape === "card" ? "note" : "tag"} style={{ ...style, ...place }}>
      {words}
    </div>
  );
}
