import { downloadDir, join } from "@tauri-apps/api/path";
import { save } from "@tauri-apps/plugin-dialog";
import { useEffect, useMemo, useState } from "react";
import {
  type HistoryItem_Serialize,
  type HistoryStats,
  type RecoveryRecording,
  commands,
} from "../bindings";
import {
  type DayGroup,
  dayGroup,
  formatBytes,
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
import { CopyButton, Icon } from "./ui";

export function HomePage({
  onOpenSettings,
  onImport,
}: {
  onOpenSettings: (s: SettingsSection) => void;
  onImport: () => void;
}) {
  const { settings, coreReady, models, historyVersion, bumpHistory, toast, update } = useApp();
  const [stats, setStats] = useState<HistoryStats | null>(null);
  const [items, setItems] = useState<HistoryItem_Serialize[]>([]);
  const [query, setQuery] = useState("");
  const [recovery, setRecovery] = useState<RecoveryRecording | null>(null);
  const [recoverBusy, setRecoverBusy] = useState<"transcribe" | "export" | "discard" | null>(null);
  const key = triggerLabel(settings.triggerKey);

  useEffect(() => {
    void commands.getHomeStats().then(setStats).catch(() => setStats(null));
    void commands.getRecoveryRecording().then(setRecovery).catch(() => setRecovery(null));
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

  const remove = async (id: number | null) => {
    try {
      await commands.deleteHistoryItem(id);
      bumpHistory();
    } catch (e) {
      toast(formatError(e));
    }
  };

  const handleTranscribeRecovery = async () => {
    if (!recovery || recoverBusy) return;
    setRecoverBusy("transcribe");
    try {
      await commands.transcribeRecoveryRecording(recovery.pcmPath);
      setRecovery(null);
      bumpHistory();
      toast("Recovered recording transcribed and saved to History.");
    } catch (e) {
      toast(formatError(e));
    } finally {
      setRecoverBusy(null);
    }
  };

  const handleExportRecovery = async () => {
    if (!recovery || recoverBusy) return;
    setRecoverBusy("export");
    try {
      let defaultPath = "moustache-recovery.wav";
      try {
        const downloads = await downloadDir();
        defaultPath = await join(
          downloads,
          `moustache-recovery-${new Date().toISOString().slice(0, 10)}.wav`,
        );
      } catch {
        // Fallback to bare filename when Downloads directory lookup is unavailable.
      }
      const wavPath = await save({
        title: "Save recovered recording as WAV",
        defaultPath,
        filters: [{ name: "WAV Audio", extensions: ["wav"] }],
      });
      if (!wavPath) return;
      await commands.exportRecoveryWav(recovery.pcmPath, wavPath);
      toast("Recovered audio exported as WAV.");
    } catch (e) {
      toast(formatError(e));
    } finally {
      setRecoverBusy(null);
    }
  };

  const handleDiscardRecovery = async () => {
    if (!recovery || recoverBusy) return;
    setRecoverBusy("discard");
    try {
      await commands.discardRecoveryRecording(recovery.pcmPath);
      setRecovery(null);
      toast("Discarded unsaved recovery audio.");
    } catch (e) {
      toast(formatError(e));
    } finally {
      setRecoverBusy(null);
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

      {recovery && (
        <div className="banner" style={{ borderColor: "var(--accent, #2563eb)", gap: 12 }}>
          <Icon name="mic" />
          <div style={{ flex: 1 }}>
            <strong>
              Moustache recovered an unsaved {formatDuration((recovery.durationMs ?? 0) / 1000)} recording from your last session.
            </strong>
            <div className="small muted">
              {recovery.appName ? `App: ${recovery.appName.replace(/\.exe$/i, "")} · ` : ""}
              {formatBytes(recovery.sizeBytes)} audio saved on disk.
            </div>
          </div>
          <div className="row" style={{ gap: 8, flexShrink: 0 }}>
            <button
              type="button"
              className="btn btn-primary btn-sm"
              disabled={recoverBusy !== null}
              onClick={() => void handleTranscribeRecovery()}
            >
              {recoverBusy === "transcribe" ? "Transcribing…" : "Transcribe & Save"}
            </button>
            <button
              type="button"
              className="btn btn-sm"
              disabled={recoverBusy !== null}
              onClick={() => void handleExportRecovery()}
            >
              {recoverBusy === "export" ? "Saving…" : "Save Audio (.wav)"}
            </button>
            <button
              type="button"
              className="btn btn-sm btn-ghost"
              disabled={recoverBusy !== null}
              onClick={() => void handleDiscardRecovery()}
            >
              Discard
            </button>
          </div>
        </div>
      )}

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
      <button type="button" className="drop-zone" onClick={onImport}>
        <Icon name="upload" size={18} />
        <span>
          <strong>Import audio or video</strong>
          <span className="small muted" style={{ display: "block" }}>
            Get a transcript of a recording or a recorded meeting. Click, or drop a file anywhere.
          </span>
        </span>
      </button>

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
                    {(it.appName || it.llmProvider || it.polishNote) && (
                      <div className="row" style={{ marginTop: 6, gap: 6 }}>
                        {it.appName && <span className="pill">{it.appName.replace(/\.exe$/i, "")}</span>}
                        {it.llmProvider && <span className="pill">AI polished</span>}
                        {it.polishNote && (
                          <span className="pill pill-warn" title={`${it.polishNote}. Moustache pasted the text as heard.`}>
                            Not polished
                          </span>
                        )}
                      </div>
                    )}
                  </div>
                  <div className="feed-actions">
                    <CopyButton text={it.finalText} />
                    <button
                      type="button"
                      className="icon-btn reveal"
                      onClick={() => remove(it.id)}
                      aria-label="Delete"
                      title="Delete"
                    >
                      <Icon name="trash" size={16} />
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
