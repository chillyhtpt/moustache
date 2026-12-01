import { useCallback, useEffect, useState } from "react";
import { type DictionaryEntry_Serialize, type LearnedCandidate, commands } from "../bindings";
import { formatError } from "../lib/format";
import { useApp } from "../lib/state";
import { Icon } from "./ui";

export function DictionaryPage() {
  const { toast } = useApp();
  const [entries, setEntries] = useState<DictionaryEntry_Serialize[]>([]);
  const [candidates, setCandidates] = useState<LearnedCandidate[]>([]);
  const [term, setTerm] = useState("");
  const [soundsLike, setSoundsLike] = useState("");

  const load = useCallback(async () => {
    try {
      const [d, c] = await Promise.all([commands.listDictionary(), commands.listLearnedCandidates()]);
      setEntries(d);
      setCandidates(c.filter((x) => !x.promoted));
    } catch (e) {
      toast(formatError(e));
    }
  }, [toast]);

  useEffect(() => {
    void load();
  }, [load]);

  const add = async () => {
    if (!term.trim()) return;
    try {
      setEntries(await commands.addDictionaryTerm(term.trim(), soundsLike.trim() || null, true));
      setTerm("");
      setSoundsLike("");
    } catch (e) {
      toast(formatError(e));
    }
  };

  return (
    <div className="page">
      <div className="page-head">
        <h1 className="page-title">Dictionary</h1>
        <p className="page-sub">Teach Moustache names, brands, and technical words so it always spells them right.</p>
      </div>

      <div className="card">
        <div className="grid-2 form-row">
          <div>
            <label className="label" htmlFor="dict-term">
              Word or phrase
            </label>
            <input
              id="dict-term"
              className="input"
              placeholder="For example: Supabase, Schiphol"
              value={term}
              onChange={(e) => setTerm(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && add()}
            />
          </div>
          <div>
            <label className="label" htmlFor="dict-sounds">
              Sounds like / misspelling <span className="muted">(optional)</span>
            </label>
            <input
              id="dict-sounds"
              className="input"
              placeholder="For example: super base"
              value={soundsLike}
              onChange={(e) => setSoundsLike(e.target.value)}
              onKeyDown={(e) => e.key === "Enter" && add()}
            />
          </div>
        </div>
        <div className="row" style={{ marginTop: 14, justifyContent: "flex-end" }}>
          <button type="button" className="btn btn-primary" onClick={add} disabled={!term.trim()}>
            <Icon name="plus" size={16} />
            Add word
          </button>
        </div>
      </div>

      {candidates.length > 0 && (
        <>
          <h2 className="section-title">Learned from your edits</h2>
          <div className="stack">
            {candidates.map((c) => (
              <div key={c.id} className="card row-between">
                <div>
                  <div style={{ fontWeight: 600 }}>
                    <span className="muted" style={{ textDecoration: "line-through" }}>
                      {c.oldText}
                    </span>{" "}
                    &rarr; {c.newText}
                  </div>
                  <div className="small muted">
                    You corrected this {c.occurrences === 1 ? "once" : `${c.occurrences} times`}
                    {c.contextApp ? ` in ${c.contextApp.replace(/\.exe$/i, "")}` : ""}. Approve it to always
                    write "{c.newText}".
                  </div>
                </div>
                <div className="row">
                  <button
                    type="button"
                    className="btn btn-primary btn-sm"
                    onClick={async () => {
                      try {
                        setCandidates(
                          (await commands.promoteLearnedCandidate(c.id, c.newText)).filter((x) => !x.promoted),
                        );
                        setEntries(await commands.listDictionary());
                      } catch (e) {
                        toast(formatError(e));
                      }
                    }}
                  >
                    Approve
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    onClick={async () => {
                      try {
                        setCandidates((await commands.rejectLearnedCandidate(c.id)).filter((x) => !x.promoted));
                      } catch (e) {
                        toast(formatError(e));
                      }
                    }}
                  >
                    Ignore
                  </button>
                </div>
              </div>
            ))}
          </div>
        </>
      )}

      <h2 className="section-title">Your words ({entries.length})</h2>
      {entries.length === 0 ? (
        <div className="empty">
          No words yet. Add names and terms that Moustache gets wrong, or approve suggestions after you fix a
          transcription.
        </div>
      ) : (
        <div className="card" style={{ padding: 6 }}>
          {entries.map((e, i) => (
            <div
              key={e.id}
              className="row-between"
              style={{
                padding: "10px 12px",
                borderTop: i === 0 ? "none" : "1px solid var(--border)",
              }}
            >
              <div>
                <span style={{ fontWeight: 600 }}>{e.term}</span>
                {e.misspelling && <span className="muted small"> &middot; sounds like "{e.misspelling}"</span>}
              </div>
              <button
                type="button"
                className="btn btn-ghost btn-sm"
                aria-label={`Remove ${e.term}`}
                onClick={async () => {
                  try {
                    setEntries(await commands.deleteDictionaryTerm(e.id, false));
                  } catch (err) {
                    toast(formatError(err));
                  }
                }}
              >
                <Icon name="trash" size={14} />
              </button>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
