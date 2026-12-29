import { ArrowLeft, AudioLines, Brain, Check, Coins, EyeOff, Gauge, Info, KeyRound, Palette, Plus, RefreshCw, Search, SlidersHorizontal, Trash2, X } from "lucide-react";
import { type CSSProperties, type ReactNode, useEffect, useRef, useState } from "react";
import { Arrow } from "./Arrow";
import { Face, senses } from "./Face";
import { type Api, type Boot, type Config, type Cost, type Endpoint, hears, invoke, money, type Price, type Report, type Speed, type Update, type Used, useApp, useBoot, useEvents, useUpdate } from "./lib";

const TABS = [
  ["models", "Models", KeyRound],
  ["voice", "Voice", AudioLines],
  ["behaviour", "Behaviour", SlidersHorizontal],
  ["look", "Look", Palette],
  ["costs", "Costs", Coins],
  ["privacy", "Privacy", EyeOff],
  ["memory", "Memory", Brain],
  ["about", "About", Info],
] as const;
type Tab = (typeof TABS)[number][0];

const PRESETS: { id: string; name: string; url: string; api: Api; hint?: string }[] = [
  { id: "custom", name: "Custom", url: "", api: "auto", hint: "Any address that speaks the OpenAI or Anthropic format. One key can serve many models." },
  { id: "claude_code", name: "Claude subscription", url: "", api: "claude_code" },
  { id: "openai", name: "OpenAI", url: "https://api.openai.com/v1", api: "auto" },
  { id: "anthropic", name: "Anthropic", url: "https://api.anthropic.com/v1", api: "anthropic" },
  { id: "gemini", name: "Google Gemini", url: "https://generativelanguage.googleapis.com/v1beta/openai", api: "chat" },
  { id: "openrouter", name: "OpenRouter", url: "https://openrouter.ai/api/v1", api: "chat" },
  { id: "xai", name: "xAI", url: "https://api.x.ai/v1", api: "chat" },
  { id: "groq", name: "Groq", url: "https://api.groq.com/openai/v1", api: "chat" },
  { id: "mistral", name: "Mistral", url: "https://api.mistral.ai/v1", api: "chat" },
  { id: "ollama", name: "Ollama", url: "http://localhost:11434/v1", api: "chat", hint: "Runs on this PC. No key needed." },
  { id: "lmstudio", name: "LM Studio", url: "http://localhost:1234/v1", api: "chat", hint: "Runs on this PC. No key needed." },
];

export function Settings() {
  const [boot] = useBoot();
  const start = location.hash.slice(1) as Tab;
  const [tab, setTab] = useState<Tab>(TABS.some((t) => t[0] === start) ? start : "models");
  useApp("tab", (t) => TABS.some((x) => x[0] === t) && setTab(t as Tab));
  const [problem, setProblem] = useState("");
  const update = useUpdate();
  const waiting = update.state === "ready" || update.state === "found";
  const sense = useRef(senses());
  // The face in the corner watches your pointer.
  useEffect(() => {
    const move = (e: PointerEvent) => (sense.current.look = [Math.min(1, (e.clientX - 34) / 420), Math.min(1, (e.clientY - 34) / 420)]);
    const leave = () => (sense.current.look = null);
    addEventListener("pointermove", move);
    document.addEventListener("pointerleave", leave);
    return () => {
      removeEventListener("pointermove", move);
      document.removeEventListener("pointerleave", leave);
    };
  }, []);
  if (!boot) return null;
  const save = (patch: Partial<Config>) =>
    invoke("save_settings", { patch }).then(
      () => setProblem(""),
      (e) => setProblem(String(e)),
    );
  const page = { boot, save };
  return (
    <div className="settings">
      <nav>
        <header>
          <Face mood="calm" senses={sense} size={38} />
          <b>Breeze</b>
        </header>
        {TABS.map(([id, name, Icon]) => (
          <button key={id} aria-current={tab === id} onClick={() => setTab(id)}>
            <Icon size={17} /> {name}
            {id === "about" && waiting && <i className="dot" role="img" aria-label="A new version is waiting" />}
          </button>
        ))}
      </nav>
      <main key={tab}>
        {problem && (
          <p className="problem" role="alert">
            {problem}
            <button className="icon" aria-label="Close" onClick={() => setProblem("")}>
              <X size={15} />
            </button>
          </p>
        )}
        {tab === "models" && <Models boot={boot} />}
        {tab === "voice" && <VoicePage {...page} />}
        {tab === "behaviour" && <Behaviour {...page} />}
        {tab === "look" && <Look {...page} />}
        {tab === "costs" && <Costs {...page} />}
        {tab === "privacy" && <Privacy {...page} />}
        {tab === "memory" && <Memory {...page} />}
        {tab === "about" && <About {...page} update={update} />}
      </main>
    </div>
  );
}

type Page = { boot: Boot; save: (patch: Partial<Config>) => Promise<void> };

function Row({ name, help, tall, children }: { name: string; help?: string; tall?: boolean; children: ReactNode }) {
  return (
    <div className={tall ? "setting tall" : "setting"}>
      <div>
        <b>{name}</b>
        {help && <small>{help}</small>}
      </div>
      {children}
    </div>
  );
}

function Switch({ name, on, set }: { name: string; on: boolean; set: (on: boolean) => void }) {
  return (
    <button className="switch" role="switch" aria-checked={on} aria-label={name} onClick={() => set(!on)}>
      <i />
    </button>
  );
}

function Choice<T extends string>({ name, value, options, set }: { name: string; value: T; options: readonly (readonly [T, string])[]; set: (v: T) => void }) {
  return (
    <div className="seg" role="radiogroup" aria-label={name}>
      {options.map(([id, text]) => (
        <button key={id} type="button" role="radio" aria-checked={value === id} onClick={() => set(id)}>
          {text}
        </button>
      ))}
    </div>
  );
}

// ------------------------------------------------------------------- models

function Models({ boot }: { boot: Boot }) {
  const { endpoints } = boot.config;
  const [edit, setEdit] = useState<Endpoint | "new" | null>(null);
  if (edit || endpoints.length === 0) return <EndpointForm boot={boot} old={edit === "new" || !edit ? null : edit} back={endpoints.length ? () => setEdit(null) : null} />;
  return (
    <>
      <div className="head">
        <h1>Models</h1>
        <button className="solid" onClick={() => setEdit("new")}>
          <Plus size={16} /> Add endpoint
        </button>
      </div>
      <p className="lead">The checked model does the work. You can switch at any time.</p>
      {endpoints.map((e) => (
        <EndpointCard key={e.id} boot={boot} e={e} edit={() => setEdit(e)} />
      ))}
      {boot.config.pick && <SpeedTest boot={boot} />}
    </>
  );
}

function EndpointCard({ boot, e, edit }: { boot: Boot; e: Endpoint; edit: () => void }) {
  const [busy, setBusy] = useState(false);
  const [note, setNote] = useState("");
  const [q, setQ] = useState("");
  const [name, setName] = useState("");
  const [tests, setTests] = useState<Record<string, Report | "busy">>({});
  const { pick } = boot.config;
  const refresh = () => {
    setBusy(true);
    setNote("");
    invoke<number>("fetch_models", { id: e.id })
      .then((n) => setNote(n ? "" : "The endpoint listed no models. Add them by name below."))
      .catch((err) => setNote(`${err} You can still add models by name below.`))
      .finally(() => setBusy(false));
  };
  const test = (model: string) => {
    setTests((t) => ({ ...t, [model]: "busy" }));
    invoke<Report>("test_model", { endpoint: e.id, model })
      .catch((err) => ({ ok: false, message: String(err), seconds: 0 }))
      .then((r) => setTests((t) => ({ ...t, [model]: r })));
  };
  const rows = e.models
    .map((m) => ({ m, card: boot.cards[`${e.id}/${m.id}`] }))
    .filter(({ m, card }) => `${m.id} ${card?.label}`.toLowerCase().includes(q.toLowerCase()))
    // Those that can work first, then voices, then the rest.
    .sort((a, b) => Number(!!a.card?.blocked) - Number(!!b.card?.blocked) || Number(!!b.card?.live) - Number(!!a.card?.live));
  const voice = boot.config.voice;
  return (
    <section className="endpoint">
      <header>
        <div>
          <h2>{e.name}</h2>
          <small>
            {e.api === "claude_code" ? `Your own Claude Code on this PC${e.use_key ? " · with the API key set on it" : ""}` : `${e.base_url} · ${boot.keys.includes(e.id) ? "key saved" : "no key"}`}
          </small>
        </div>
        <button className="plain" onClick={refresh} disabled={busy}>
          <RefreshCw size={14} className={busy ? "spin" : ""} /> {busy ? "Reading" : "Refresh models"}
        </button>
        <button className="plain" onClick={edit}>
          Edit
        </button>
      </header>
      {note && <p className="hint">{note}</p>}
      {e.models.length > 10 && (
        <label className="find">
          <Search size={15} />
          <input placeholder={`Search ${e.models.length} models`} value={q} onChange={(x) => setQ(x.target.value)} />
        </label>
      )}
      <ul className="rows">
        {rows.map(({ m, card }) => {
          const on = pick?.endpoint === e.id && pick.model === m.id;
          const t = tests[m.id];
          return (
            <li key={m.id} data-off={!!card?.blocked}>
              <button className="choose" role="radio" aria-checked={on} disabled={!!card?.blocked} onClick={() => void invoke("pick", { endpoint: e.id, model: m.id })}>
                <i>{on && <Check size={13} strokeWidth={3} />}</i>
                <span>
                  <b>{card?.label ?? m.id}</b>
                  <small>
                    {card?.blocked ??
                      [m.id, m.click_error != null && `clicks within ${Math.max(1, Math.ceil(m.click_error))} pixels`, m.first_action != null && `starts after ${m.first_action.toFixed(1)} s`]
                        .filter(Boolean)
                        .join(" · ")}
                  </small>
                </span>
              </button>
              {!card?.blocked && (
                <button className="plain" disabled={t === "busy"} onClick={() => test(m.id)}>
                  {t === "busy" ? "Testing" : "Test"}
                </button>
              )}
              {card?.live && (
                <button
                  className="plain"
                  disabled={voice.ears === "live" && voice.live_endpoint === e.id && voice.live_model === m.id}
                  onClick={() => void invoke("use_voice", { endpoint: e.id, model: m.id })}
                >
                  {voice.ears === "live" && voice.live_endpoint === e.id && voice.live_model === m.id ? "Is the voice" : "Use as voice"}
                </button>
              )}
              {m.manual && (
                <button className="icon" aria-label={`Remove ${m.id}`} onClick={() => void invoke("remove_model", { endpoint: e.id, model: m.id })}>
                  <Trash2 size={15} />
                </button>
              )}
              {t && t !== "busy" && (
                <p className={t.ok ? "good" : "bad"}>
                  {t.message} {t.seconds > 0 && `(${t.seconds.toFixed(1)} s)`}
                </p>
              )}
            </li>
          );
        })}
      </ul>
      <form
        className="addmodel"
        onSubmit={(x) => {
          x.preventDefault();
          void invoke("add_model", { endpoint: e.id, model: name }).then(() => setName(""), (err) => setNote(String(err)));
        }}
      >
        <input placeholder={`Add a model by name, such as ${e.api === "claude_code" ? "claude-sonnet-4-6" : "gpt-6.3-astra"}`} value={name} onChange={(x) => setName(x.target.value)} />
        <button className="plain" disabled={!name.trim()}>
          Add
        </button>
      </form>
    </section>
  );
}

const hostOf = (url: string) => {
  try {
    return new URL(url.trim()).host;
  } catch {
    return "";
  }
};

function EndpointForm({ boot, old, back }: { boot: Boot; old: Endpoint | null; back: (() => void) | null }) {
  const blank: Endpoint = { id: "", name: "My endpoint", preset: "custom", base_url: "", api: "auto", headers: [], models: [], allow_http: false, use_key: false };
  const [e, setE] = useState<Endpoint>(old ?? blank);
  const [key, setKey] = useState("");
  const [busy, setBusy] = useState("");
  const [problem, setProblem] = useState("");
  const [more, setMore] = useState(!!old && (old.headers.length > 0 || old.api !== "auto"));
  const [sure, setSure] = useState(false);
  const has = !!old && boot.keys.includes(old.id);
  const program = e.api === "claude_code";
  const [login, setLogin] = useState<Login | null>(null);
  const set = (p: Partial<Endpoint>) => setE((x) => ({ ...x, ...p }));
  const preset = PRESETS.find((p) => p.id === e.preset);
  const exposed = /^http:\/\/(?!localhost|127\.|\[::1\])/i.test(e.base_url.trim());
  const save = async () => {
    setProblem("");
    setBusy("Saving");
    try {
      const id = await invoke<string>("save_endpoint", { endpoint: program && login ? { ...e, use_key: login.how === "key" } : e, key: key || null });
      setKey("");
      setBusy("Reading the model list");
      // The endpoint is saved either way; models can be added by name.
      await invoke("fetch_models", { id }).catch(() => {});
      back?.();
    } catch (err) {
      setProblem(String(err));
    } finally {
      setBusy("");
    }
  };
  return (
    <form
      className="form"
      onSubmit={(x) => {
        x.preventDefault();
        void save();
      }}
    >
      {back && (
        <button type="button" className="link" onClick={back}>
          <ArrowLeft size={15} /> All models
        </button>
      )}
      <h1>{old ? `Edit ${old.name}` : boot.config.endpoints.length ? "Add an endpoint" : "Connect your model"}</h1>
      {!old && (
        <>
          <p className="lead">Breeze uses your own API key or your Claude subscription. Pick a service, or use a custom address.</p>
          <div className="presets" role="radiogroup" aria-label="Service">
            {PRESETS.map((p) => (
              <button
                type="button"
                key={p.id}
                role="radio"
                aria-checked={e.preset === p.id}
                onClick={() => set({ preset: p.id, base_url: p.url, api: p.api, name: p.id === "custom" ? "My endpoint" : p.name })}
              >
                {p.name}
              </button>
            ))}
          </div>
          {preset?.hint && <p className="hint">{preset.hint}</p>}
        </>
      )}
      {program && <ClaudeCode useKey={e.use_key} choose={(use_key) => set({ use_key })} found={setLogin} />}
      {!program && (
        <>
          <label>
            <b>Address</b>
            <input required spellCheck={false} placeholder="https://your-endpoint.example/v1" value={e.base_url} onChange={(x) => set({ base_url: x.target.value })} />
          </label>
          {exposed && (
            <label className="check warn">
              <input type="checkbox" checked={e.allow_http} onChange={(x) => set({ allow_http: x.target.checked })} />
              This address is not encrypted. Your key and pictures of your screen could be read on the way. Use it anyway.
            </label>
          )}
          <label>
            <b>API key</b>
            <input type="password" autoComplete="off" spellCheck={false} placeholder={has ? "Saved. Type a new key to replace it." : "Paste your key"} value={key} onChange={(x) => setKey(x.target.value)} />
            <small>Kept in Windows Credential Manager. Breeze sends it only to the address above.</small>
          </label>
        </>
      )}
      <label>
        <b>Name</b>
        <input required maxLength={40} value={e.name} onChange={(x) => set({ name: x.target.value })} />
      </label>
      {!program && (
        <button type="button" className="link" aria-expanded={more} onClick={() => setMore(!more)}>
          {more ? "Fewer options" : "More options"}
        </button>
      )}
      {more && !program && (
        <>
          <div className="group">
            <b>Format</b>
            <Choice
              name="Format"
              value={e.api}
              set={(api) => set({ api })}
              options={[
                ["auto", "Find out"],
                ["chat", "OpenAI chat"],
                ["responses", "OpenAI responses"],
                ["anthropic", "Anthropic"],
              ]}
            />
            <small>“Find out” tries the likely format for each model and remembers what worked.</small>
          </div>
          <div className="group">
            <b>Extra headers</b>
            {e.headers.map(([k, v], i) => (
              <div className="pair" key={i}>
                <input aria-label="Header name" placeholder="Name" value={k} onChange={(x) => set({ headers: e.headers.map((h, j) => (j === i ? [x.target.value, h[1]] : h)) })} />
                <input aria-label="Header value" placeholder="Value" value={v} onChange={(x) => set({ headers: e.headers.map((h, j) => (j === i ? [h[0], x.target.value] : h)) })} />
                <button type="button" className="icon" aria-label="Remove header" onClick={() => set({ headers: e.headers.filter((_, j) => j !== i) })}>
                  <X size={15} />
                </button>
              </div>
            ))}
            <button type="button" className="link" onClick={() => set({ headers: [...e.headers, ["", ""]] })}>
              <Plus size={14} /> Add header
            </button>
            <small>Headers are saved as plain text. Put secrets in the key field.</small>
          </div>
        </>
      )}
      {problem && (
        <p className="problem" role="alert">
          {problem}
        </p>
      )}
      {!old && (
        <p className="who">
          While it works on a request, Breeze sends pictures of your screen and your words to <b>{program ? (login?.address ? `${login.address}, through your Claude Code` : "Claude, through your Claude Code") : hostOf(e.base_url) || "this address"}</b>. You can keep apps out of the pictures under Privacy.
        </p>
      )}
      <div className="row">
        <button className="solid" disabled={!!busy || (program && !old && !login)}>
          {busy || (old ? "Save" : "Connect")}
        </button>
        {old && (
          <button
            type="button"
            className={sure ? "danger" : "plain"}
            onBlur={() => setSure(false)}
            onClick={() => (sure ? void invoke("delete_endpoint", { id: old.id }).then(() => back?.()) : setSure(true))}
          >
            {sure ? "Remove it and its key" : "Remove"}
          </button>
        )}
      </div>
    </form>
  );
}

type Login = ({ how: "plan" | "cloud"; name: string } | { how: "key" }) & { address: string | null; both: boolean };

/** Finds the user's own Claude Code and says what is missing. */
function ClaudeCode({ useKey, choose, found }: { useKey: boolean; choose: (key: boolean) => void; found: (l: Login | null) => void }) {
  const [state, setState] = useState<Login | { problem: string } | null>(null);
  const look = () => {
    let gone = false;
    setState((s) => (s && "both" in s && s.both ? s : null));
    found(null);
    invoke<Login>("claude_code", { useKey }).then(
      (login) => {
        if (gone) return;
        setState(login);
        found(login);
      },
      (err) => !gone && setState({ problem: String(err) }),
    );
    return () => {
      gone = true;
    };
  };
  useEffect(look, [useKey]);
  return (
    <div className="group">
      <p className="hint">Breeze starts the Claude Code program on this PC for each step, with your own sign-in. It never sees your login. With a Claude plan, every step counts toward your plan's usage limits.</p>
      {!state && <p className="found">Looking for Claude Code on this PC</p>}
      {state && "how" in state && (
        <p className="found good">
          <Check size={16} strokeWidth={3} /> Claude Code is ready
          {state.how === "plan" && `, signed in with your ${state.name ? `${state.name[0]!.toUpperCase()}${state.name.slice(1)} plan` : "Claude plan"}`}
          {state.how === "cloud" && `, signed in through ${state.name}`}.
        </p>
      )}
      {state && "how" in state && state.both && (
        <div className="group">
          <b>Sign-in</b>
          <Choice
            name="Sign-in"
            value={useKey ? "key" : "plan"}
            set={(v) => choose(v === "key")}
            options={[
              ["plan", "My Claude plan"],
              ["key", "The API key on this PC"],
            ]}
          />
          <small>This PC also has an API key or an address set for Claude Code. By itself Claude Code would use that and not your plan.</small>
        </div>
      )}
      {state && "how" in state && state.how === "key" && <p className="hint">Steps are billed to the API key that is set for Claude Code on this PC.</p>}
      {state && "how" in state && state.address && (
        <p className="hint">
          Your words and pictures of your screen go to <b>{state.address}</b>, the address set for Claude Code on this PC, and not to Anthropic.
        </p>
      )}
      {state && "how" in state && state.how === "cloud" && <p className="hint">Steps are billed there.</p>}
      {state && "problem" in state && (
        <>
          <p className="problem">{state.problem}</p>
          <button type="button" className="plain" onClick={() => void look()}>
            <RefreshCw size={14} /> Check again
          </button>
        </>
      )}
    </div>
  );
}

// --------------------------------------------------------------- speed test

const AIMS = { quick: 0.15, first: 1.5 };

function SpeedTest({ boot }: { boot: Boot }) {
  const [state, setState] = useState<Speed | "busy" | null>(null);
  const { pick } = boot.config;
  const key = pick ? `${pick.endpoint}/${pick.model}` : "";
  useEffect(() => setState(null), [key]);
  const run = () => {
    setState("busy");
    invoke<Speed>("speed_test")
      .catch((e) => ({ ok: false, message: String(e), quick: null, first: null, total: null, steps: 0 }))
      .then(setState);
  };
  const r = state !== "busy" ? state : null;
  return (
    <section className="endpoint speed">
      <header>
        <div>
          <h2>Speed test</h2>
          <small>Breeze opens a practice form and lets {boot.cards[key]?.label ?? "your model"} fill it in. It costs about as much as one small task.</small>
        </div>
        <button className="solid" disabled={state === "busy"} onClick={run}>
          <Gauge size={15} /> {state === "busy" ? "Running" : r ? "Run again" : "Run"}
        </button>
      </header>
      {state === "busy" && <p className="hint">Leave the mouse and keyboard alone until it is done.</p>}
      {r && (
        <>
          <dl>
            <Time name="Simple commands" help="such as “open Paint”, without a model" value={r.quick} aim={AIMS.quick} />
            <Time name="First action" help="from your words to the first move" value={r.first} aim={AIMS.first} />
            <Time name="Whole form" help={r.steps ? `${r.steps} steps` : ""} value={r.total} />
          </dl>
          <p className={r.ok ? "good" : "bad"}>{r.message}</p>
        </>
      )}
    </section>
  );
}

function Time({ name, help, value, aim }: { name: string; help: string; value: number | null; aim?: number }) {
  const text = value == null ? "–" : value < 0.995 ? `${Math.round(value * 1000)} ms` : `${value.toFixed(1)} s`;
  return (
    <div>
      <dt>{name}</dt>
      <dd data-good={value != null && aim != null ? value <= aim : undefined}>{text}</dd>
      <small>
        {help}
        {aim != null && `${help && "; "}aim: under ${aim < 1 ? `${aim * 1000} ms` : `${aim} s`}`}
      </small>
    </div>
  );
}

// -------------------------------------------------------------------- voice

const EARS = {
  local: "Free and offline, in English. The sound never leaves this PC.",
  windows: "Microsoft's online service does the work, while the bar is open.",
  endpoint: "Sends each sentence to your endpoint, while the bar is open.",
  live: "A voice model talks with you while the bar is open, and you can interrupt it. The model you picked still does the work.",
};
const VOICES = {
  gpt: ["marin", "gleam", "meridian", "halo", "vesper", "quartz", "ripple", "willow", "stone", "cinder", "delta"],
  gemini: ["Zephyr", "Kore", "Puck", "Charon", "Fenrir", "Leda", "Orus", "Aoede"],
};

function VoicePage({ boot, save }: Page) {
  const v = boot.config.voice;
  const set = (p: Partial<typeof v>) => void save({ voice: { ...v, ...p } });
  const [langs, setLangs] = useState<[string, string][]>([]);
  useEffect(() => void invoke<[string, string][]>("languages").then(setLangs), []);
  const found = boot.config.endpoints.flatMap((e) => e.models.filter((m) => boot.cards[`${e.id}/${m.id}`]?.live).map((m) => ({ e, m })));
  const gemini = /gemini/i.test(v.live_model);
  const known = found.some((x) => x.e.id === v.live_endpoint && x.m.id === v.live_model);
  return (
    <>
      <h1>Voice</h1>
      <p className="lead">Just talk. Breeze reacts to what is meant for it and forgets the rest. Say its name first when you want to be sure. “Stop” always stops it.</p>
      <Row name="Listen" help="You can also click Breeze's face to pause and go on.">
        <Switch name="Listen" on={v.listen} set={(on) => void invoke("mic", { on })} />
      </Row>
      {v.ears !== "live" && (
        <>
          <Heard boot={boot} />
          <Row
            tall
            name="React"
            help={
              v.name_only
                ? "Only sentences with “Breeze” in them count, and answers to its questions."
                : "Its name always works. Without it, a sentence that sounds like a request goes as text to a small model on your endpoint, or to the one you picked, to ask if you meant Breeze. Other talk is dropped on this PC."
            }
          >
            <Choice
              name="React"
              value={v.name_only ? "name" : "meant"}
              set={(x) => set({ name_only: x === "name" })}
              options={[
                ["meant", "When I mean it"],
                ["name", "Only to its name"],
              ]}
            />
          </Row>
        </>
      )}
      <Row tall name="Who hears you" help={EARS[v.ears]}>
        <Choice
          name="Who hears you"
          value={v.ears}
          set={(ears) => set(ears === "live" && !v.live_model && found[0] ? { ears, live_endpoint: found[0].e.id, live_model: found[0].m.id } : { ears })}
          options={[
            ["local", "This PC"],
            ["windows", "Windows"],
            ["endpoint", "My endpoint"],
            ["live", "Live voice"],
          ]}
        />
      </Row>
      {v.ears === "local" && <p className="hint">The speech model is NVIDIA's Parakeet, 99 MB. Breeze fetches it once from the sherpa-onnx project on GitHub.</p>}
      {v.ears === "windows" && (
        <Row name="Online speech recognition" help="Windows needs this switched on before any app can use its dictation.">
          <button className="plain" onClick={() => void invoke("windows_settings", { page: "speech" })}>
            Open Windows settings
          </button>
        </Row>
      )}
      {v.ears === "endpoint" && (
        <>
          <Row name="Endpoint" help="It must offer /audio/transcriptions.">
            <EndpointSelect boot={boot} value={v.endpoint} set={(endpoint) => set({ endpoint })} />
          </Row>
          <Row name="Speech model">
            <Text name="Speech model" value={v.model} set={(model) => set({ model })} />
          </Row>
        </>
      )}
      {v.ears === "live" && (
        <>
          {found.length > 0 && (
            <Row name="Voice model" help={gemini ? "Your voice goes to Google's Gemini Live." : "GPT-Live connects straight from this PC to your endpoint."}>
              <select
                aria-label="Voice model"
                value={known ? `${v.live_endpoint}/${v.live_model}` : ""}
                onChange={(x) => {
                  const i = x.target.value.indexOf("/");
                  if (i > 0) set({ live_endpoint: x.target.value.slice(0, i), live_model: x.target.value.slice(i + 1), live_voice: "" });
                }}
              >
                <option value="">{v.live_model && !known ? v.live_model : "Choose"}</option>
                {found.map(({ e, m }) => (
                  <option key={`${e.id}/${m.id}`} value={`${e.id}/${m.id}`}>
                    {boot.cards[`${e.id}/${m.id}`].label} ({e.name})
                  </option>
                ))}
              </select>
            </Row>
          )}
          {!known && (
            <>
              <p className="hint">
                {found.length ? "Or name one yourself." : "None of your endpoints lists a live voice model."} Breeze works with GPT-Live, such as gpt-live-1.2, and Gemini Live, such as gemini-live-1.
              </p>
              <Row name="Endpoint">
                <EndpointSelect boot={boot} value={v.live_endpoint} set={(live_endpoint) => set({ live_endpoint })} />
              </Row>
              <Row name="Model name">
                <Text name="Live voice model" value={v.live_model} set={(live_model) => set({ live_model, live_voice: "" })} />
              </Row>
            </>
          )}
          <Row name="Voice" help="A change reconnects the conversation.">
            <select aria-label="Voice" value={v.live_voice} onChange={(x) => set({ live_voice: x.target.value })}>
              <option value="">The model's own</option>
              {(gemini ? VOICES.gemini : VOICES.gpt).map((n) => (
                <option key={n} value={n}>
                  {n[0].toUpperCase() + n.slice(1)}
                </option>
              ))}
            </select>
          </Row>
          <p className="hint">
            {gemini
              ? "Gemini Live charges by the minute of sound: about half a cent for listening and two cents for talking. Silence is not sent."
              : "GPT-Live costs about 5 cents a minute while you talk and 2 cents while it rests, on top of the model that does the work. Pause listening or close the bar to stop paying."}
          </p>
        </>
      )}
      {(v.ears === "windows" || v.ears === "endpoint") && (
        <Row name="Language">
          <select aria-label="Language" value={v.language} onChange={(e) => set({ language: e.target.value })}>
            <option value="">Same as Windows</option>
            {langs.map(([id, name]) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
          </select>
        </Row>
      )}
      {v.ears !== "live" && (
        <Row name="Read replies aloud" help="Uses a voice from Windows. Replies always appear as text.">
          <Switch name="Read replies aloud" on={v.speak} set={(speak) => set({ speak })} />
        </Row>
      )}
    </>
  );
}

const WHOSE = { mine: "For Breeze", name: "Its name", maybe: "Asking your model", other: "Not for Breeze" };

/** What it heard last and whom it took it for, while this page is open. */
function Heard({ boot }: { boot: Boot }) {
  const [h, setH] = useState(boot.hearing);
  const [last, setLast] = useState<{ text: string; whose: keyof typeof WHOSE } | null>(null);
  useEffect(() => setH(boot.hearing), [boot.hearing]);
  useEvents((e) => {
    if (e.kind === "ears") setH(e);
    if (e.kind === "heard" && (e.text || e.whose === "name")) setLast({ text: e.text || "Breeze", whose: e.whose });
  });
  const good = h.state === "ready";
  return (
    <div className="listener" data-state={h.state} role="status">
      <b>{hears(h)}</b>
      <span>{good ? (last ? `“${last.text}”` : "Say something to try it. It shows up here and is not kept.") : h.note}</span>
      {good && last && <small data-whose={last.whose}>{WHOSE[last.whose]}</small>}
      {(h.state === "silent" || h.state === "nomic") && (
        <button className="plain" onClick={() => void invoke("windows_settings", { page: "mic" })}>
          Open Windows settings
        </button>
      )}
    </div>
  );
}

function EndpointSelect({ boot, value, set }: { boot: Boot; value: string | null; set: (id: string | null) => void }) {
  return (
    <select aria-label="Endpoint" value={value ?? ""} onChange={(e) => set(e.target.value || null)}>
      <option value="">Choose</option>
      {boot.config.endpoints
        .filter((e) => e.api !== "claude_code")
        .map((e) => (
          <option key={e.id} value={e.id}>
            {e.name}
          </option>
        ))}
    </select>
  );
}

function Text({ name, value, set }: { name: string; value: string; set: (v: string) => void }) {
  const [t, setT] = useState(value);
  useEffect(() => setT(value), [value]);
  return <input aria-label={name} spellCheck={false} value={t} onChange={(e) => setT(e.target.value)} onBlur={() => t.trim() && t !== value && set(t.trim())} />;
}

// ---------------------------------------------------------------- behaviour

const KEYNAMES: Record<string, string> = { " ": "Space", ArrowUp: "Up", ArrowDown: "Down", ArrowLeft: "Left", ArrowRight: "Right" };

function Shortcut({ value, set }: { value: string; set: (v: string) => Promise<void> }) {
  const [on, setOn] = useState(false);
  const [held, setHeld] = useState("");
  const ref = useRef<HTMLButtonElement>(null);
  return (
    <button
      ref={ref}
      className={`keys ${on ? "on" : ""}`}
      onClick={() => setOn(true)}
      onBlur={() => setOn(false)}
      onKeyDown={(e) => {
        if (!on) return;
        e.preventDefault();
        if (e.key === "Escape" && !e.ctrlKey && !e.altKey) return setOn(false);
        const mods = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean) as string[];
        if (["Control", "Alt", "Shift", "Meta"].includes(e.key)) return setHeld(mods.join("+"));
        const key = KEYNAMES[e.key] ?? (e.code.startsWith("Key") ? e.code.slice(3) : e.code.startsWith("Digit") ? e.code.slice(5) : e.key);
        const lone = /^F\d+$/.test(key);
        if (!lone && !mods.some((m) => m !== "Shift")) return setHeld("Add Ctrl, Alt or Win");
        setOn(false);
        setHeld("");
        void set([...mods, key].join("+"));
      }}
    >
      {on ? held || "Press the keys" : value}
    </button>
  );
}

function Behaviour({ boot, save }: Page) {
  const c = boot.config;
  const [own, setOwn] = useState(c.instructions);
  const [auto, setAuto] = useState(false);
  const [fault, setFault] = useState("");
  useEffect(() => void invoke<boolean>("autostart").then(setAuto), []);
  return (
    <>
      <h1>Behaviour</h1>
      {boot.problem && <p className="problem">{boot.problem}</p>}
      <Row name="Shortcut" help="Opens Breeze from anywhere. Press it again to put it away.">
        <Shortcut value={c.shortcut} set={(shortcut) => save({ shortcut })} />
      </Row>
      <Row name="Start with Windows" help="Waits next to the clock, so the shortcut always works.">
        <Switch
          name="Start with Windows"
          on={auto}
          set={(on) => {
            setFault("");
            invoke("set_autostart", { on }).then(
              () => setAuto(on),
              (e) => setFault(String(e)),
            );
          }}
        />
      </Row>
      {fault && <p className="problem">{fault}</p>}
      <Row name="Thinking" help="Quick reacts fastest. Thorough is for tricky tasks and costs more.">
        <Choice
          name="Thinking"
          value={c.thinking}
          set={(thinking) => void save({ thinking })}
          options={[
            ["quick", "Quick"],
            ["balanced", "Balanced"],
            ["thorough", "Thorough"],
          ]}
        />
      </Row>
      <Row name="Mouse speed" help="How fast its cursor moves between steps.">
        <Choice
          name="Mouse speed"
          value={c.pace}
          set={(pace) => void save({ pace })}
          options={[
            ["deliberate", "Deliberate"],
            ["balanced", "Balanced"],
            ["fast", "Fast"],
          ]}
        />
      </Row>
      <div className="setting tall">
        <div>
          <b>Your instructions</b>
          <small>Things Breeze should always keep in mind, such as the browser or tone you prefer.</small>
        </div>
        <textarea rows={4} maxLength={4000} aria-label="Your instructions" value={own} onChange={(e) => setOwn(e.target.value)} onBlur={() => own !== c.instructions && void save({ instructions: own })} />
      </div>
      <Row name="Carry on after you use the mouse" help="Breeze lets go the moment you move or type. With this on, it goes on by itself when you stop.">
        <Switch name="Carry on after you use the mouse" on={c.resume} set={(resume) => void save({ resume })} />
      </Row>
      <Row name="Put your pointer back" help="After each click your mouse pointer returns to where you left it.">
        <Switch name="Put your pointer back" on={c.keep_pointer} set={(keep_pointer) => void save({ keep_pointer })} />
      </Row>
    </>
  );
}

// --------------------------------------------------------------------- look

const HUES: Record<string, string> = { breeze: "Sea glass, the original", amber: "Amber", gray: "Grey" };

function Look({ boot, save }: Page) {
  const c = boot.config;
  const own = boot.colors.some((x) => x[0] === c.color) ? c.color : "breeze";
  const sense = useRef(senses());
  return (
    <>
      <h1>Look</h1>
      <div className="sample" aria-hidden="true">
        <Face mood="calm" senses={sense} size={84} />
        <svg width="46" height="46" viewBox="0 0 29 29">
          <Arrow />
        </svg>
      </div>
      <Row name="Colour" help="For Breeze, its cursor, its drawings and these pages.">
        <div className="swatches" role="radiogroup" aria-label="Colour">
          {boot.colors.map(([name, hex]) => {
            const label = HUES[name] ?? title(name);
            return (
              <button
                key={name}
                role="radio"
                aria-checked={own === name}
                aria-label={label}
                title={label}
                style={{ "--own": hex } as CSSProperties}
                onClick={() => {
                  sense.current.bump++;
                  void save({ color: name });
                }}
              >
                <i />
              </button>
            );
          })}
        </div>
      </Row>
      <Row name="Place of the bar" help="You can also drag its face sideways.">
        <Choice
          name="Place of the bar"
          value={c.dock}
          set={(dock) => void save({ dock })}
          options={[
            ["left", "Left"],
            ["center", "Middle"],
            ["right", "Right"],
          ]}
        />
      </Row>
      <Row name="Light or dark">
        <Choice
          name="Light or dark"
          value={c.theme}
          set={(theme) => void save({ theme })}
          options={[
            ["auto", "Like Windows"],
            ["light", "Light"],
            ["dark", "Dark"],
          ]}
        />
      </Row>
    </>
  );
}

// -------------------------------------------------------------------- costs

type CostLine = { endpoint: string; model: string; label: string; used: Used; plan: boolean };

function Costs({ boot, save }: Page) {
  const c = boot.config;
  const [data, setData] = useState<{ cost: Cost; models: CostLine[] } | null>(null);
  const [sure, setSure] = useState(false);
  const [edit, setEdit] = useState(false);
  const read = () => void invoke<{ cost: Cost; models: CostLine[] }>("costs").then(setData);
  useEffect(read, [boot]);
  useEvents((e) => e.kind === "cost" && read());
  if (!data) return null;
  const { cost, models } = data;
  const spent = cost.per === "day" ? cost.today : cost.month;
  const usable = c.endpoints.filter((e) => e.api !== "claude_code").flatMap((e) => e.models.filter((m) => !boot.cards[`${e.id}/${m.id}`]?.blocked).map((m) => ({ e, m })));
  return (
    <>
      <h1>Costs</h1>
      <p className="lead">An estimate from the tokens your endpoint reports and each model's list price. Your provider's bill is what counts.</p>
      <div className="sums">
        <div>
          <small>Today</small>
          <b>{money(cost.today)}</b>
        </div>
        <div>
          <small>This month</small>
          <b>{money(cost.month)}</b>
        </div>
      </div>
      <Row name="Spending limit" help="Breeze stops and tells you when it is reached. Leave it empty for no limit.">
        <div className="limit">
          <Amount name="Spending limit in dollars" value={c.limit} set={(limit) => void save({ limit })} />
          <Choice
            name="Limit counts"
            value={c.limit_per}
            set={(limit_per) => void save({ limit_per })}
            options={[
              ["day", "A day"],
              ["month", "A month"],
            ]}
          />
        </div>
      </Row>
      {cost.limit > 0 && (
        <div className={`gauge ${cost.over ? "over" : ""}`} role="meter" aria-label="Spent of the limit" aria-valuemin={0} aria-valuemax={cost.limit} aria-valuenow={Math.min(spent, cost.limit)}>
          <i style={{ width: `${Math.min(100, (spent / cost.limit) * 100)}%` }} />
          <small>
            {money(spent)} of {money(cost.limit)}
          </small>
        </div>
      )}
      <h2>This month by model</h2>
      {models.length === 0 ? (
        <p className="empty">Nothing used yet.</p>
      ) : (
        <ul className="rows used">
          {models.map((l) => (
            <li key={`${l.endpoint}/${l.model}`}>
              <span>
                <b>{l.label}</b>
                <small>
                  {l.used.active + l.used.paused > 0
                    ? `${Math.ceil(l.used.active / 60)} min talking, ${Math.floor(l.used.paused / 60)} min resting`
                    : `${l.used.requests} ${l.used.requests === 1 ? "step" : "steps"} · ${count(l.used.input)} tokens in, ${count(l.used.output)} out`}
                </small>
              </span>
              <em>{l.plan ? "in your plan" : l.used.unpriced && l.used.dollars === 0 ? "price unknown" : money(l.used.dollars)}</em>
            </li>
          ))}
        </ul>
      )}
      <div className="row">
        <button className="plain" aria-expanded={edit} onClick={() => setEdit(!edit)}>
          {edit ? "Close prices" : "Change prices"}
        </button>
        {models.length > 0 && (
          <button
            className={sure ? "danger" : "plain"}
            onBlur={() => setSure(false)}
            onClick={() => (sure ? void invoke("reset_costs").then(() => setSure(false)) : setSure(true))}
          >
            {sure ? "Clear all numbers" : "Start from zero"}
          </button>
        )}
      </div>
      {edit && (
        <>
          <p className="hint">Dollars for a million tokens. Known models come with their list price; if your endpoint charges something else, type it here. Empty both fields to go back.</p>
          <ul className="rows prices">
            {usable.map(({ e, m }) => {
              const now = boot.cards[`${e.id}/${m.id}`]?.price;
              return <PriceRow key={`${e.id}/${m.id}`} label={boot.cards[`${e.id}/${m.id}`]?.label ?? m.id} own={!!m.price} price={now} set={(price) => void invoke("set_price", { endpoint: e.id, model: m.id, price })} />;
            })}
          </ul>
        </>
      )}
    </>
  );
}

const count = (n: number) => (n < 1000 ? String(n) : n < 1e6 ? `${Math.round(n / 1000)}k` : `${(n / 1e6).toFixed(1)}M`);
const num = (t: string) => {
  const n = Number(t.replace(",", ".").replace("$", "").trim());
  return t.trim() !== "" && Number.isFinite(n) && n >= 0 ? n : null;
};

function Amount({ name, value, set }: { name: string; value: number; set: (n: number) => void }) {
  const [t, setT] = useState(value ? String(value) : "");
  useEffect(() => setT(value ? String(value) : ""), [value]);
  const done = () => {
    const n = t.trim() === "" ? 0 : num(t);
    if (n === null) setT(value ? String(value) : "");
    else if (n !== value) set(n);
  };
  return (
    <span className="amount">
      $
      <input aria-label={name} inputMode="decimal" placeholder="none" value={t} onChange={(e) => setT(e.target.value)} onBlur={done} onKeyDown={(e) => e.key === "Enter" && done()} />
    </span>
  );
}

function PriceRow({ label, own, price, set }: { label: string; own: boolean; price: Price | null; set: (p: Price | null) => void }) {
  const show = (n?: number) => (n == null ? "" : String(n));
  const [a, setA] = useState(show(price?.input));
  const [b, setB] = useState(show(price?.output));
  useEffect(() => {
    setA(show(price?.input));
    setB(show(price?.output));
  }, [price?.input, price?.output]);
  const done = (a: string, b: string) => {
    const [i, o] = [num(a), num(b)];
    if (i === null && o === null) return own ? set(null) : undefined;
    if (i !== null && o !== null && (i !== price?.input || o !== price?.output)) set({ input: i, output: o, cached: null });
  };
  return (
    <li>
      <span>
        <b>{label}</b>
        <small>{own ? "your price" : price ? "list price" : "no price known"}</small>
      </span>
      <label>
        in <input aria-label={`${label}: dollars per million tokens in`} inputMode="decimal" value={a} onChange={(e) => setA(e.target.value)} onBlur={() => done(a, b)} />
      </label>
      <label>
        out <input aria-label={`${label}: dollars per million tokens out`} inputMode="decimal" value={b} onChange={(e) => setB(e.target.value)} onBlur={() => done(a, b)} />
      </label>
    </li>
  );
}

// ------------------------------------------------------------------ privacy

function Privacy({ boot, save }: Page) {
  const list = boot.config.private;
  const [open, setOpen] = useState<string[]>([]);
  const [name, setName] = useState("");
  useEffect(() => void invoke<string[]>("open_apps").then(setOpen), []);
  const add = (n: string) => {
    const a = n.trim().toLowerCase().replace(/\.exe$/, "");
    if (a && !list.includes(a)) void save({ private: [...list, a].sort() });
    setName("");
  };
  const offer = open.filter((a) => !list.includes(a));
  return (
    <>
      <h1>Privacy</h1>
      <h2>Private apps</h2>
      <p className="lead">Breeze blacks these out before a picture leaves this PC, doesn't read their controls or titles, and never clicks or types in them. Password managers are always private.</p>
      {list.length > 0 && (
        <ul className="rows facts">
          {list.map((a) => (
            <li key={a}>
              <span>{title(a)}</span>
              <button className="icon" aria-label={`Allow ${a} again`} title="Allow again" onClick={() => void save({ private: list.filter((x) => x !== a) })}>
                <Trash2 size={15} />
              </button>
            </li>
          ))}
        </ul>
      )}
      {offer.length > 0 && (
        <>
          <b className="above">Open now</b>
          <div className="chips">
            {offer.map((a) => (
              <button key={a} onClick={() => add(a)}>
                <Plus size={13} /> {title(a)}
              </button>
            ))}
          </div>
        </>
      )}
      <form
        className="addmodel"
        onSubmit={(e) => {
          e.preventDefault();
          add(name);
        }}
      >
        <input placeholder="Or type a program's name, such as outlook" value={name} onChange={(e) => setName(e.target.value)} />
        <button className="plain" disabled={!name.trim()}>
          Add
        </button>
      </form>
      <h2>Recordings</h2>
      <Row name="Show Breeze in recordings" help="For making videos of it. Breeze then sees its own drawings too, and works a little slower.">
        <Switch name="Show Breeze in recordings" on={boot.config.visible_in_capture} set={(visible_in_capture) => void save({ visible_in_capture })} />
      </Row>
    </>
  );
}

const title = (a: string) => a[0].toUpperCase() + a.slice(1).replace(/\.root$/, "");

// ------------------------------------------------------------------- memory

function Memory({ boot, save }: Page) {
  const { memory, remember } = boot.config;
  const [sure, setSure] = useState(false);
  return (
    <>
      <h1>Memory</h1>
      <Row name="Remember what I tell it" help="Say “remember that…” to add something. It is kept on this PC and sent to your model with each request.">
        <Switch name="Remember what I tell it" on={remember} set={(remember) => void save({ remember })} />
      </Row>
      {memory.length === 0 ? (
        <p className="empty">Nothing remembered yet.</p>
      ) : (
        <>
          <ul className="rows facts">
            {memory.map((m, i) => (
              <li key={m}>
                <span>{m}</span>
                <button className="icon" aria-label={`Forget: ${m}`} onClick={() => void save({ memory: memory.filter((_, j) => j !== i) })}>
                  <Trash2 size={15} />
                </button>
              </li>
            ))}
          </ul>
          <button className={sure ? "danger" : "plain"} onBlur={() => setSure(false)} onClick={() => (sure ? void save({ memory: [] }) : setSure(true))}>
            {sure ? "Forget all of it" : "Forget everything"}
          </button>
        </>
      )}
    </>
  );
}

function About({ boot, save, update }: Page & { update: Update }) {
  const [problem, setProblem] = useState("");
  const now = () => void invoke("update_now").catch((e) => setProblem(String(e)));
  const busy = update.state === "looking" || update.state === "fetching";
  return (
    <>
      <h1>About Breeze</h1>
      <div className="version">
        <div>
          <b>Version {boot.version}</b>
          <small role="status">
            {update.state === "looking" && "Looking for a new version"}
            {update.state === "current" && "This is the newest version."}
            {update.state === "fetching" && `Fetching ${update.version}, ${Math.round(update.part * 100)}%`}
            {update.state === "ready" && `${update.version} is here. Breeze restarts to put it in place.`}
            {update.state === "found" && `${update.version} is out. This copy was not installed, so it can't update itself. Get the installer from GitHub.`}
            {update.state === "problem" && update.message}
          </small>
        </div>
        {update.state === "ready" ? (
          <button className="solid" onClick={now}>
            Restart and update
          </button>
        ) : update.state === "found" ? (
          <button className="solid" onClick={() => void invoke("update_page")}>
            Open GitHub
          </button>
        ) : (
          <button className="plain" disabled={busy} onClick={() => void invoke("update_look")}>
            <RefreshCw size={14} className={busy ? "spin" : ""} /> Look for updates
          </button>
        )}
      </div>
      {problem && (
        <p className="problem" role="alert">
          {problem}
        </p>
      )}
      <Row name="Update by itself" help="Breeze looks on GitHub when it starts and every 6 hours. It puts a new version in place while you are away from the PC.">
        <Switch name="Update by itself" on={boot.config.auto_update} set={(auto_update) => void save({ auto_update })} />
      </Row>
      <h2>What leaves this PC</h2>
      <p>
        While it works on a request, Breeze sends pictures of your screen, the names of the controls in the front window and your words to the endpoint you picked, and nowhere else. Between requests it
        looks at nothing.
      </p>
      <p>To find new versions Breeze asks GitHub, which sees your internet address like any website you visit. Nothing about you, your screen or your requests goes there.</p>
      <p>Password managers and the apps you list under Privacy are blacked out before a picture is sent. Anything else you can see, the model can see.</p>
      <p>
        Your voice is only heard while the microphone in the bar is on. With Windows speech it goes to Microsoft, with live voice to the endpoint of that voice model. The voice model hears you and gets
        Breeze's answers, but never a picture of your screen.
      </p>
      <h2>What it won't do alone</h2>
      <p>Breeze asks before it sends, posts, buys, deletes or installs something, and never types passwords or card numbers. It can still make mistakes, so keep an eye on important work.</p>
      <h2>Thanks</h2>
      <p>The hands, eyes and command language build on Freefall by the Freefall contributors, used under the MIT license. Breeze is an independent project, not affiliated with OpenAI, Anthropic or any model provider.</p>
    </>
  );
}
