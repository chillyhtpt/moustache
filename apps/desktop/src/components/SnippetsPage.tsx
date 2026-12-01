import { useEffect, useRef, useState } from "react";
import { type SnippetEntry, commands } from "../bindings";
import { formatError } from "../lib/format";
import { useApp } from "../lib/state";
import { Icon } from "./ui";

const VARIABLES = [
  { token: "{{date}}", label: "Insert Date" },
  { token: "{{time}}", label: "Insert Time" },
  { token: "{{clipboard}}", label: "Insert Clipboard" },
];

export function SnippetsPage() {
  const { toast } = useApp();
  const [snippets, setSnippets] = useState<SnippetEntry[]>([]);
  const [trigger, setTrigger] = useState("");
  const [text, setText] = useState("");
  const textRef = useRef<HTMLTextAreaElement>(null);

  useEffect(() => {
    commands
      .listSnippets()
      .then(setSnippets)
      .catch((e) => toast(formatError(e)));
  }, [toast]);

  const insertToken = (token: string) => {
    const el = textRef.current;
    if (!el) {
      setText((t) => t + token);
      return;
    }
    const start = el.selectionStart ?? text.length;
    const end = el.selectionEnd ?? text.length;
    const next = text.slice(0, start) + token + text.slice(end);
    setText(next);
    requestAnimationFrame(() => {
      el.focus();
      el.setSelectionRange(start + token.length, start + token.length);
    });
  };

  const save = async () => {
    if (!trigger.trim() || !text.trim()) return;
    try {
      setSnippets(await commands.upsertSnippet(trigger.trim(), text));
      setTrigger("");
      setText("");
    } catch (e) {
      toast(formatError(e));
    }
  };

  return (
    <div className="page">
      <div className="page-head">
        <h1 className="page-title">Snippets</h1>
        <p className="page-sub">Say a short trigger phrase to automatically insert a longer block of text.</p>
      </div>

      <div className="card stack">
        <div>
          <label className="label" htmlFor="snip-trigger">
            Trigger phrase
          </label>
          <input
            id="snip-trigger"
            className="input"
            placeholder="For example: my address"
            value={trigger}
            onChange={(e) => setTrigger(e.target.value)}
          />
        </div>
        <div>
          <label className="label" htmlFor="snip-text">
            Inserted text
          </label>
          <textarea
            id="snip-text"
            ref={textRef}
            className="textarea"
            placeholder="The text Moustache types when you say the trigger phrase."
            value={text}
            onChange={(e) => setText(e.target.value)}
          />
          <div className="row" style={{ marginTop: 8, gap: 6, flexWrap: "wrap" }}>
            {VARIABLES.map((v) => (
              <button key={v.token} type="button" className="pill" style={{ cursor: "pointer" }} onClick={() => insertToken(v.token)}>
                <Icon name="plus" size={12} />
                {v.label}
              </button>
            ))}
          </div>
        </div>
        <div className="row" style={{ justifyContent: "flex-end" }}>
          <button type="button" className="btn btn-primary" onClick={save} disabled={!trigger.trim() || !text.trim()}>
            Save snippet
          </button>
        </div>
      </div>

      <h2 className="section-title">Your snippets ({snippets.length})</h2>
      {snippets.length === 0 ? (
        <div className="empty">
          No snippets yet. Try one for your email signature, your address, or a meeting link.
        </div>
      ) : (
        <div className="stack">
          {snippets.map((s) => (
            <div key={s.id} className="card">
              <div className="row-between">
                <span className="pill pill-accent">Say "{s.trigger}"</span>
                <div className="row" style={{ gap: 4 }}>
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    onClick={() => {
                      setTrigger(s.trigger);
                      setText(s.expansion);
                      window.scrollTo({ top: 0, behavior: "smooth" });
                    }}
                  >
                    Edit
                  </button>
                  <button
                    type="button"
                    className="btn btn-ghost btn-sm"
                    aria-label={`Delete snippet ${s.trigger}`}
                    onClick={async () => {
                      try {
                        setSnippets(await commands.deleteSnippet(s.id));
                      } catch (e) {
                        toast(formatError(e));
                      }
                    }}
                  >
                    <Icon name="trash" size={14} />
                  </button>
                </div>
              </div>
              <div className="feed-text" style={{ marginTop: 10, color: "var(--text-2)" }}>
                {s.expansion}
              </div>
            </div>
          ))}
        </div>
      )}
    </div>
  );
}
