import { useEffect, useState } from "react";
import {
  type AppRule_Serialize,
  type LlmPreset,
  type MatchKind,
  type PolishStyle,
  type StyleProfile_Serialize,
  commands,
} from "../bindings";
import { formatError } from "../lib/format";
import { useApp } from "../lib/state";
import { Icon, Modal, Toggle } from "./ui";

const STYLES: { id: PolishStyle; label: string }[] = [
  { id: "natural", label: "Natural" },
  { id: "formal", label: "Formal" },
  { id: "casual", label: "Casual" },
  { id: "concise", label: "Concise" },
];

type Category = {
  key: keyof StyleProfile_Serialize;
  title: string;
  apps: string;
  before: string;
  after: Record<PolishStyle, string>;
};

const CATEGORIES: Category[] = [
  {
    key: "workChat",
    title: "Work Chat",
    apps: "Slack, Teams, Discord",
    before: "um hey so can you uh check the build before lunch",
    after: {
      natural: "Hey, can you check the build before lunch?",
      formal: "Hello, could you please check the build before lunch?",
      casual: "hey, can you check the build before lunch?",
      concise: "Can you check the build before lunch?",
    },
  },
  {
    key: "email",
    title: "Email",
    apps: "Outlook, Gmail",
    before: "hi anna thanks for the update i think we can uh move the meeting to thursday",
    after: {
      natural: "Hi Anna, thanks for the update. I think we can move the meeting to Thursday.",
      formal: "Hi Anna, thank you for the update. I believe we can move the meeting to Thursday.",
      casual: "Hi Anna, thanks for the update! I think we can move the meeting to Thursday.",
      concise: "Hi Anna, thanks. Let's move the meeting to Thursday.",
    },
  },
  {
    key: "notesDocs",
    title: "Notes & Docs",
    apps: "Word, Notion, OneNote",
    before: "so the main risk is uh the supplier delay which could you know push the launch",
    after: {
      natural: "The main risk is the supplier delay, which could push the launch.",
      formal: "The main risk is the supplier delay, which could postpone the launch.",
      casual: "Main risk: the supplier delay could push the launch.",
      concise: "Main risk: supplier delay may push the launch.",
    },
  },
  {
    key: "code",
    title: "Code & Terminal",
    apps: "VS Code, Terminal, Cursor",
    before: "rename the function get user to fetch user and uh update the tests",
    after: {
      natural: "Rename the function getUser to fetchUser and update the tests.",
      formal: "Rename the function getUser to fetchUser, then update the tests.",
      casual: "rename getUser to fetchUser and update the tests",
      concise: "Rename getUser to fetchUser; update tests.",
    },
  },
];

export function StylePage() {
  const { settings, saveSettings, toast } = useApp();
  const [rules, setRules] = useState<AppRule_Serialize[]>([]);
  const [editing, setEditing] = useState<AppRule_Serialize | null>(null);

  useEffect(() => {
    commands
      .listAppRules()
      .then(setRules)
      .catch((e) => toast(formatError(e)));
  }, [toast]);

  const setStyle = (key: keyof StyleProfile_Serialize, style: PolishStyle) =>
    saveSettings({ styles: { ...settings.styles, [key]: style } });

  const aiOff = settings.llm.preset === "off";

  return (
    <div className="page">
      <div className="page-head">
        <h1 className="page-title">Style</h1>
        <p className="page-sub">Choose how Moustache writes in each kind of app.</p>
      </div>

      {aiOff && (
        <div className="banner">
          <Icon name="spark" />
          <div style={{ flex: 1 }} className="small">
            AI Polish is off, so Moustache pastes your words exactly as heard. Turn it on in Settings to use styles.
          </div>
        </div>
      )}

      <div className="stack">
        {CATEGORIES.map((c) => {
          const current = settings.styles[c.key];
          return (
            <div key={c.key} className="card">
              <div className="row-between" style={{ flexWrap: "wrap" }}>
                <div>
                  <h3 className="card-title">{c.title}</h3>
                  <p className="card-sub">{c.apps}</p>
                </div>
                <div className="segmented" role="radiogroup" aria-label={`${c.title} style`}>
                  {STYLES.map((s) => (
                    <button
                      key={s.id}
                      type="button"
                      role="radio"
                      aria-checked={current === s.id}
                      className={current === s.id ? "on" : ""}
                      onClick={() => setStyle(c.key, s.id)}
                    >
                      {s.label}
                    </button>
                  ))}
                </div>
              </div>
              <div className="example">
                <span className="before">{c.before}</span>
                <span className="after">{c.after[current]}</span>
              </div>
            </div>
          );
        })}
        <div className="card row-between">
          <div>
            <h3 className="card-title">Everything else</h3>
            <p className="card-sub">Browsers, other apps and this window</p>
          </div>
          <div className="segmented" role="radiogroup" aria-label="Default style">
            {STYLES.map((s) => (
              <button
                key={s.id}
                type="button"
                role="radio"
                aria-checked={settings.styles.other === s.id}
                className={settings.styles.other === s.id ? "on" : ""}
                onClick={() => setStyle("other", s.id)}
              >
                {s.label}
              </button>
            ))}
          </div>
        </div>
      </div>
      <p className="hint">Examples show the kind of change each style makes. Real results depend on what you say.</p>

      <div className="row-between" style={{ marginTop: 28 }}>
        <h2 className="section-title" style={{ margin: 0 }}>
          Custom app rules
        </h2>
        <button type="button" className="btn btn-sm" onClick={() => setEditing(newRule())}>
          <Icon name="plus" size={14} />
          Add Custom App Rule
        </button>
      </div>
      <p className="small muted" style={{ marginTop: 6 }}>
        A custom rule wins over the categories above, for one app or website.
      </p>
      {rules.length > 0 && (
        <div className="card" style={{ padding: 6, marginTop: 10 }}>
          {rules.map((r, i) => (
            <div
              key={r.id}
              className="row-between"
              style={{ padding: "10px 12px", borderTop: i === 0 ? "none" : "1px solid var(--border)" }}
            >
              <div>
                <span style={{ fontWeight: 600 }}>{r.pattern}</span>
                <span className="small muted">
                  {" "}
                  &middot; {STYLES.find((s) => s.id === r.tone)?.label ?? "Natural"}
                  {r.cleanupLevel === "none" ? " · no AI" : ""}
                  {r.autoEnter ? " · presses Enter" : ""}
                  {r.enabled ? "" : " · paused"}
                </span>
              </div>
              <div className="row" style={{ gap: 4 }}>
                <button type="button" className="btn btn-ghost btn-sm" onClick={() => setEditing(r)}>
                  Edit
                </button>
                <button
                  type="button"
                  className="btn btn-ghost btn-sm"
                  aria-label={`Delete rule ${r.pattern}`}
                  onClick={async () => {
                    try {
                      setRules(await commands.deleteAppRule(r.id));
                    } catch (e) {
                      toast(formatError(e));
                    }
                  }}
                >
                  <Icon name="trash" size={14} />
                </button>
              </div>
            </div>
          ))}
        </div>
      )}

      {editing && (
        <RuleModal
          rule={editing}
          onClose={() => setEditing(null)}
          onSave={async (rule) => {
            try {
              setRules(await commands.upsertAppRule(rule));
              setEditing(null);
            } catch (e) {
              toast(formatError(e));
            }
          }}
        />
      )}
    </div>
  );
}

function newRule(): AppRule_Serialize {
  return {
    id: `rule-${Date.now().toString(36)}`,
    matchKind: "app_name",
    pattern: "",
    tone: "natural",
    cleanupLevel: "balanced",
    customPrompt: "",
    llmPresetOverride: null,
    llmModelOverride: null,
    vocabularyBoost: [],
    autoEnter: false,
    enabled: true,
    priority: 100,
  };
}

const MATCH_KINDS: { id: MatchKind; label: string; placeholder: string }[] = [
  { id: "app_name", label: "App name", placeholder: "For example: Slack" },
  { id: "bundle_or_exe", label: "Program file", placeholder: "For example: slack.exe" },
  { id: "domain", label: "Website", placeholder: "For example: mail.google.com" },
];

function RuleModal({
  rule,
  onClose,
  onSave,
}: {
  rule: AppRule_Serialize;
  onClose: () => void;
  onSave: (r: AppRule_Serialize) => void;
}) {
  const [r, setR] = useState(rule);
  const kind = MATCH_KINDS.find((k) => k.id === r.matchKind) ?? MATCH_KINDS[0];
  const aiChoice: "default" | "none" | LlmPreset =
    r.cleanupLevel === "none" ? "none" : (r.llmPresetOverride ?? "default");

  return (
    <Modal title={rule.pattern ? "Edit app rule" : "Add custom app rule"} onClose={onClose}>
      <div className="stack">
        <div>
          <span className="label">Apply to</span>
          <div className="segmented">
            {MATCH_KINDS.map((k) => (
              <button
                key={k.id}
                type="button"
                className={r.matchKind === k.id ? "on" : ""}
                onClick={() => setR({ ...r, matchKind: k.id })}
              >
                {k.label}
              </button>
            ))}
          </div>
          <input
            className="input"
            style={{ marginTop: 8 }}
            placeholder={kind.placeholder}
            value={r.pattern}
            onChange={(e) => setR({ ...r, pattern: e.target.value })}
          />
        </div>
        <div>
          <span className="label">Style</span>
          <div className="segmented">
            {STYLES.map((s) => (
              <button
                key={s.id}
                type="button"
                className={r.tone === s.id ? "on" : ""}
                onClick={() => setR({ ...r, tone: s.id })}
              >
                {s.label}
              </button>
            ))}
          </div>
        </div>
        <div>
          <label className="label" htmlFor="rule-ai">
            AI Polish for this app
          </label>
          <select
            id="rule-ai"
            className="select"
            value={aiChoice}
            onChange={(e) => {
              const v = e.target.value;
              if (v === "none") setR({ ...r, cleanupLevel: "none", llmPresetOverride: null });
              else if (v === "default") setR({ ...r, cleanupLevel: "balanced", llmPresetOverride: null });
              else setR({ ...r, cleanupLevel: "balanced", llmPresetOverride: v as LlmPreset });
            }}
          >
            <option value="default">Same as Settings</option>
            <option value="none">Off: paste exactly what I said</option>
            <option value="local">Built-In Local AI</option>
            <option value="open_router">OpenRouter</option>
            <option value="ollama">Ollama</option>
          </select>
        </div>
        <div>
          <label className="label" htmlFor="rule-prompt">
            Extra instructions <span className="muted">(optional)</span>
          </label>
          <textarea
            id="rule-prompt"
            className="textarea"
            style={{ minHeight: 70 }}
            placeholder="For example: Use British spelling. Write numbers as digits."
            value={r.customPrompt}
            onChange={(e) => setR({ ...r, customPrompt: e.target.value })}
          />
        </div>
        <div className="row-between">
          <div>
            <div style={{ fontWeight: 600 }}>Press Enter after pasting</div>
            <div className="small muted">Sends chat messages right away.</div>
          </div>
          <Toggle on={r.autoEnter} onChange={(v) => setR({ ...r, autoEnter: v })} label="Press Enter after pasting" />
        </div>
        <div className="row-between">
          <div style={{ fontWeight: 600 }}>Rule is active</div>
          <Toggle on={r.enabled} onChange={(v) => setR({ ...r, enabled: v })} label="Rule is active" />
        </div>
        <div className="row" style={{ justifyContent: "flex-end", marginTop: 6 }}>
          <button type="button" className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!r.pattern.trim()}
            onClick={() => onSave({ ...r, pattern: r.pattern.trim() })}
          >
            Save rule
          </button>
        </div>
      </div>
    </Modal>
  );
}
