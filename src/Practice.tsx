import { Check } from "lucide-react";
import { useEffect, useState } from "react";
import { invoke } from "./lib";

/** A small form for the speed test. Nothing typed here goes anywhere. */
export function Practice() {
  const [name, setName] = useState("");
  const [on, setOn] = useState<Record<string, boolean>>({});
  const [done, setDone] = useState(false);
  const [note, setNote] = useState("");
  const right = name.trim().toLowerCase() === "ada" && on.Blue && !on.Green && !on.Yellow;
  useEffect(() => {
    if (done) void invoke("practice_done");
  }, [done]);
  return (
    <main className="practice">
      <h1>Practice form</h1>
      <p>Breeze fills this in to see how fast your model is. Leave the mouse alone for a moment.</p>
      <form
        onSubmit={(e) => {
          e.preventDefault();
          setNote(right ? "" : "Not quite: the name is Ada and only Blue is ticked.");
          setDone(right);
        }}
      >
        <label>
          <b>Name</b>
          <input value={name} onChange={(e) => setName(e.target.value)} autoComplete="off" spellCheck={false} />
        </label>
        <fieldset>
          <legend>Colours</legend>
          {["Green", "Blue", "Yellow"].map((c) => (
            <label key={c} className="tick">
              <input type="checkbox" checked={!!on[c]} onChange={(e) => setOn({ ...on, [c]: e.target.checked })} />
              {c}
            </label>
          ))}
        </fieldset>
        {done ? (
          <p className="finished">
            <Check size={18} /> All done
          </p>
        ) : (
          <button className="solid">Finish</button>
        )}
        {note && <p className="bad">{note}</p>}
      </form>
    </main>
  );
}
