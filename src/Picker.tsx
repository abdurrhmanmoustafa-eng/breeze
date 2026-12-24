import { AudioLines, Check, Eye, MousePointer2, Plus, Search, Settings2, Zap } from "lucide-react";
import { useMemo, useState } from "react";
import { type Boot, invoke } from "./lib";

const LEVELS = [
  ["quick", "Quick"],
  ["balanced", "Balanced"],
  ["thorough", "Thorough"],
] as const;

/** The model list in the bar: every model of every endpoint, one click to switch. */
export function Picker({ boot, close }: { boot: Boot; close: () => void }) {
  const { endpoints, pick, thinking, voice } = boot.config;
  const [q, setQ] = useState("");
  const total = endpoints.reduce((n, e) => n + e.models.length, 0);
  const groups = useMemo(() => {
    const words = q.toLowerCase().split(/\s+/).filter(Boolean);
    return endpoints
      .map((e) => {
        const rows = e.models
          .map((m) => ({ m, card: boot.cards[`${e.id}/${m.id}`] }))
          .filter(({ card }) => !card?.live)
          .filter(({ m, card }) => words.every((w) => `${m.id} ${card?.label} ${e.name}`.toLowerCase().includes(w)));
        rows.sort((a, b) => Number(!!a.card?.blocked) - Number(!!b.card?.blocked));
        return { e, rows };
      })
      .filter((g) => g.rows.length || !words.length);
  }, [endpoints, boot.cards, q]);
  const voices = endpoints.flatMap((e) => e.models.map((m) => ({ e, m, card: boot.cards[`${e.id}/${m.id}`] })).filter((x) => x.card?.live));
  const talks = voice.ears === "live";
  return (
    <div className="picker" role="dialog" aria-label="Choose a model">
      {total > 7 && (
        <label className="find">
          <Search size={15} />
          <input autoFocus placeholder={`Search ${total} models`} value={q} onChange={(e) => setQ(e.target.value)} />
        </label>
      )}
      <div className="models" role="listbox">
        {groups.map(({ e, rows }) => (
          <section key={e.id}>
            <h3>{e.name}</h3>
            {rows.length === 0 && <p className="none">No models yet. Refresh them in Settings.</p>}
            {rows.map(({ m, card }) => {
              const on = pick?.endpoint === e.id && pick.model === m.id;
              return (
                <button
                  key={m.id}
                  role="option"
                  aria-selected={on}
                  className="model"
                  disabled={!!card?.blocked}
                  title={card?.blocked ?? m.id}
                  onClick={() => {
                    void invoke("pick", { endpoint: e.id, model: m.id });
                    close();
                  }}
                >
                  <span className="name">{card?.label ?? m.id}</span>
                  {card?.trait_ === "quick" && <Badge icon={Zap} text="Fast" />}
                  {!card?.blocked && card?.vision && <Badge icon={Eye} text="Sees the screen" />}
                  {card?.hands && <Badge icon={MousePointer2} text="Clicks accurately in Breeze's test" />}
                  {card?.blocked ? (
                    <small>can't use the screen</small>
                  ) : card?.vision == null ? (
                    <small>not tested</small>
                  ) : (
                    m.first_action != null && <small>{m.first_action.toFixed(1)} s</small>
                  )}
                  {on && <Check size={16} className="tick" />}
                </button>
              );
            })}
          </section>
        ))}
        {groups.length === 0 && <p className="none">No model matches “{q}”.</p>}
      </div>
      {voices.length > 0 && !q && (
        <div className="voices" role="radiogroup" aria-label="Voice">
          <h3>Voice</h3>
          <button role="radio" aria-checked={!talks} className="model" onClick={() => talks && void invoke("use_voice", { endpoint: null, model: "" })}>
            <span className="name">Listens only</span>
            {!talks && <Check size={16} className="tick" />}
          </button>
          {voices.map(({ e, m, card }) => {
            const on = talks && voice.live_endpoint === e.id && voice.live_model === m.id;
            return (
              <button key={`${e.id}/${m.id}`} role="radio" aria-checked={on} className="model" title={m.id} onClick={() => !on && void invoke("use_voice", { endpoint: e.id, model: m.id })}>
                <span className="name">{card.label}</span>
                <Badge icon={AudioLines} text="Talks with you live" />
                {endpoints.length > 1 && <small>{e.name}</small>}
                {on && <Check size={16} className="tick" />}
              </button>
            );
          })}
        </div>
      )}
      <footer>
        <div className="seg" role="radiogroup" aria-label="How long it thinks">
          {LEVELS.map(([id, name]) => (
            <button key={id} role="radio" aria-checked={thinking === id} onClick={() => void invoke("save_settings", { patch: { thinking: id } })}>
              {name}
            </button>
          ))}
        </div>
        <button className="link" onClick={() => void invoke("open_settings", { tab: "models" })}>
          {endpoints.length ? <Settings2 size={14} /> : <Plus size={14} />}
          {endpoints.length ? "Manage" : "Add endpoint"}
        </button>
      </footer>
    </div>
  );
}

function Badge({ icon: Icon, text }: { icon: typeof Zap; text: string }) {
  return (
    <span className="badge" title={text}>
      <Icon size={13} aria-label={text} />
    </span>
  );
}
