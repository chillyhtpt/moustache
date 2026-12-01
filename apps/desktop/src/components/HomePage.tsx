import { useEffect, useMemo, useState } from "react";
import { type HistoryItem_Serialize, type HistoryStats, commands } from "../bindings";
import {
  type DayGroup,
  dayGroup,
  formatClock,
  formatDuration,
  formatError,
  formatNumber,
  formatShortDate,
  greeting,
} from "../lib/format";
import { triggerLabel } from "../lib/packs";
import { useApp } from "../lib/state";
import type { SettingsSection } from "./SettingsPage";
import { Icon } from "./ui";

export function HomePage({ onOpenSettings }: { onOpenSettings: (s: SettingsSection) => void }) {
  const { settings, coreReady, models, historyVersion, bumpHistory, toast, update } = useApp();
  const [stats, setStats] = useState<HistoryStats | null>(null);
  const [items, setItems] = useState<HistoryItem_Serialize[]>([]);
  const [query, setQuery] = useState("");
  const key = triggerLabel(settings.triggerKey);

  useEffect(() => {
    void commands.getHomeStats().then(setStats).catch(() => setStats(null));
  }, [historyVersion]);

  useEffect(() => {
    const t = window.setTimeout(() => {
      commands
        .searchHistory(query, 120)
        .then(setItems)
        .catch(() => setItems([]));
    }, 120);
    return () => window.clearTimeout(t);
  }, [query, historyVersion]);

  const groups = useMemo(() => {
    const out: Record<DayGroup, HistoryItem_Serialize[]> = { Today: [], Yesterday: [], Earlier: [] };
    for (const it of items) out[dayGroup(it.createdAt)].push(it);
    return out;
  }, [items]);

  const copy = async (text: string) => {
    try {
      await navigator.clipboard.writeText(text);
      toast("Copied to clipboard.");
    } catch (e) {
      toast(formatError(e));
    }
  };
  const remove = async (id: number | null) => {
    try {
      await commands.deleteHistoryItem(id);
      bumpHistory();
    } catch (e) {
      toast(formatError(e));
    }
  };

  return (
    <div className="page">
      <div className="page-head row-between" style={{ alignItems: "flex-end" }}>
        <div>
          <h1 className="page-title">{greeting()}</h1>
          <p className="page-sub">Speak in any app. Moustache types it for you.</p>
        </div>
        <span className="pill pill-accent">
          <Icon name="key" size={14} />
          Hold {key} to talk. Double-tap for hands-free.
        </span>
      </div>

      {update && (
        <div className="banner">
          <Icon name="arrow-up" />
          <div style={{ flex: 1 }}>
            <strong>Moustache {update.version} is ready.</strong>
            <div className="small muted">Your models and history stay on this computer.</div>
          </div>
          <button type="button" className="btn btn-primary btn-sm" onClick={() => onOpenSettings("updates")}>
            View update
          </button>
        </div>
      )}

      {models.length > 0 && !coreReady && (
        <div className="banner error">
          <Icon name="download" />
          <div style={{ flex: 1 }}>
            <strong>The Core Voice Pack is not installed.</strong>
            <div className="small muted">Moustache needs it to turn speech into text on this computer.</div>
          </div>
          <button type="button" className="btn btn-primary btn-sm" onClick={() => onOpenSettings("models")}>
            Install
          </button>
        </div>
      )}

      <div className="grid-3">
        <div className="card stat">
          <div className="stat-value">{formatNumber(stats?.wordsToday)}</div>
          <div className="stat-label">Words today</div>
        </div>
        <div className="card stat">
          <div className="stat-value">{formatNumber(stats?.wordsTotal)}</div>
          <div className="stat-label">Words all-time</div>
        </div>
        <div className="card stat">
          <div className="stat-value">{formatDuration(stats?.secondsSaved ?? 0)}</div>
          <div className="stat-label">Time saved vs. typing</div>
        </div>
      </div>

      <h2 className="section-title">Try it right here</h2>
      <div className="card">
        <textarea
          className="textarea"
          placeholder={`Click here, hold ${key}, say a sentence, then let go.`}
          aria-label="Dictation test area"
        />
        <p className="hint">This box is only for testing. Nothing here is saved.</p>
      </div>

      <div className="row-between" style={{ marginTop: 28 }}>
        <h2 className="section-title" style={{ margin: 0 }}>
          Recent transcriptions
        </h2>
        <div style={{ position: "relative", width: 260 }}>
          <span style={{ position: "absolute", left: 10, top: 10, color: "var(--text-3)" }}>
            <Icon name="search" size={16} />
          </span>
          <input
            type="search"
            className="input"
            style={{ paddingLeft: 34 }}
            placeholder="Search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
      </div>

      {items.length === 0 ? (
        <div className="empty" style={{ marginTop: 14 }}>
          {query ? (
            "No transcriptions match your search."
          ) : (
            <>
              <div style={{ fontWeight: 600, color: "var(--text)", marginBottom: 4 }}>Nothing here yet</div>
              Hold <kbd>{key}</kbd> in any app and start talking. Your words will show up here.
            </>
          )}
        </div>
      ) : (
        (["Today", "Yesterday", "Earlier"] as DayGroup[]).map((g) =>
          groups[g].length === 0 ? null : (
            <section key={g}>
              <div className="feed-group">{g}</div>
              {groups[g].map((it) => (
                <article key={it.id} className="feed-item">
                  <div className="feed-time">
                    {g === "Earlier" ? formatShortDate(it.createdAt) : formatClock(it.createdAt)}
                  </div>
                  <div>
                    <div className="feed-text">{it.finalText}</div>
                    {it.appName && (
                      <div className="row" style={{ marginTop: 6, gap: 6 }}>
                        <span className="pill">{it.appName.replace(/\.exe$/i, "")}</span>
                        {it.llmProvider && <span className="pill">AI polished</span>}
                      </div>
                    )}
                  </div>
                  <div className="feed-actions">
                    <button
                      type="button"
                      className="btn btn-sm"
                      onClick={() => copy(it.finalText)}
                      aria-label="Copy"
                    >
                      <Icon name="copy" size={14} />
                      Copy
                    </button>
                    <button
                      type="button"
                      className="btn btn-sm btn-ghost"
                      onClick={() => remove(it.id)}
                      aria-label="Delete"
                    >
                      <Icon name="trash" size={14} />
                    </button>
                  </div>
                </article>
              ))}
            </section>
          ),
        )
      )}
    </div>
  );
}
