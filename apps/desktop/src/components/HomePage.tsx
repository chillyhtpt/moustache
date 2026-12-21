import { downloadDir, join } from "@tauri-apps/api/path";
import { save } from "@tauri-apps/plugin-dialog";
import { useEffect, useMemo, useState } from "react";
import {
  type DiagnosticsReport_Serialize,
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
  const [diag, setDiag] = useState<DiagnosticsReport_Serialize | null>(null);
  const [diagBusy, setDiagBusy] = useState(false);
  const [crashDetailsOpen, setCrashDetailsOpen] = useState(false);
  const key = triggerLabel(settings.triggerKey);

  useEffect(() => {
    void commands.getHomeStats().then(setStats).catch(() => setStats(null));
    void commands.getRecoveryRecording().then(setRecovery).catch(() => setRecovery(null));
  }, [historyVersion]);

  useEffect(() => {
    void commands.getDiagnosticsReport(60).then(setDiag).catch(() => setDiag(null));
  }, []);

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

  const handleCopyCrashReport = async () => {
    if (!diag) return;
    const summary = [
      `Moustache ${diag.appVersion} (${diag.os})`,
      `Crash file: ${diag.latestCrashFile ?? "unclean exit"}`,
      diag.latestCrashSummary ?? "",
      "",
      ...diag.recentLogLines.slice(-25),
    ]
      .filter((l, i, arr) => i < 4 || l !== "" || arr[i - 1] !== "")
      .join("\n");
    try {
      await navigator.clipboard.writeText(summary);
      toast("Crash report copied to clipboard.");
    } catch (e) {
      toast(formatError(e));
    }
  };

  const handleExportDiagnostics = async () => {
    if (diagBusy) return;
    setDiagBusy(true);
    try {
      let defaultPath = `moustache-diagnostics-${new Date().toISOString().slice(0, 10)}.zip`;
      try {
        const downloads = await downloadDir();
        defaultPath = await join(downloads, defaultPath);
      } catch {
        // Fallback to relative filename when Downloads lookup fails.
      }
      const dest = await save({
        title: "Save diagnostic bundle",
        defaultPath,
        filters: [{ name: "ZIP Archive", extensions: ["zip"] }],
      });
      if (!dest) return;
      await commands.exportDiagnosticsZip(dest, false);
      toast("Diagnostic bundle saved.");
    } catch (e) {
      toast(formatError(e));
    } finally {
      setDiagBusy(false);
    }
  };

  const handleDismissCrash = async () => {
    try {
      await commands.dismissCrashReport();
    } catch {
      // Clear locally even if acknowledgement marker fails.
    }
    setCrashDetailsOpen(false);
    setDiag(null);
  };

  const shortCrashReason = useMemo(() => {
    const raw = diag?.latestCrashSummary ?? "";
    if (!raw.trim()) return "A crash log or minidump was saved automatically for troubleshooting.";
    const lines = raw.split(/\r?\n/).map((l) => l.trim()).filter(Boolean);
    const msg = lines.find((l) => l.startsWith("Message:"))?.replace(/^Message:\s*/, "");
    const exc = lines.find((l) => l.startsWith("ExceptionCode:") || l.startsWith("Exception code:"));
    const loc = lines.find((l) => l.startsWith("Location:"))?.replace(/^Location:\s*/, "");
    const firstUseful = lines.find(
      (l) =>
        !l.startsWith("Moustache ") &&
        !l.startsWith("Timestamp:") &&
        !l.startsWith("App:") &&
        !l.startsWith("OS:") &&
        !l.startsWith("Thread:") &&
        !l.startsWith("Backtrace:"),
    );
    const chosen = msg || exc || loc || firstUseful || "A crash log or minidump was saved automatically for troubleshooting.";
    return chosen.length > 140 ? `${chosen.slice(0, 140)}…` : chosen;
  }, [diag]);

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

      {diag?.hasUnacknowledgedCrash && (
        <div
          className="banner error"
          style={{ flexDirection: "column", alignItems: "stretch", gap: 10 }}
        >
          <div
            style={{
              display: "flex",
              alignItems: "center",
              justifyContent: "space-between",
              gap: 12,
              flexWrap: "wrap",
            }}
          >
            <div style={{ display: "flex", alignItems: "center", gap: 10, flex: "1 1 260px", minWidth: 0 }}>
              <Icon name="help" />
              <div style={{ minWidth: 0 }}>
                <strong>Moustache closed unexpectedly last time.</strong>
                <div
                  className="small muted"
                  style={{
                    overflow: "hidden",
                    textOverflow: "ellipsis",
                    whiteSpace: "nowrap",
                  }}
                >
                  {shortCrashReason}
                </div>
              </div>
            </div>
            <div className="row" style={{ gap: 8, flexWrap: "wrap", flexShrink: 0 }}>
              {diag.latestCrashSummary && (
                <button
                  type="button"
                  className="btn btn-sm btn-ghost"
                  aria-expanded={crashDetailsOpen}
                  onClick={() => setCrashDetailsOpen((v) => !v)}
                >
                  {crashDetailsOpen ? "Hide details" : "Show details"}
                </button>
              )}
              <button type="button" className="btn btn-sm" onClick={() => void handleCopyCrashReport()}>
                Copy Crash Report
              </button>
              <button
                type="button"
                className="btn btn-sm btn-primary"
                disabled={diagBusy}
                onClick={() => void handleExportDiagnostics()}
              >
                {diagBusy ? "Exporting…" : "Export Diagnostic Bundle"}
              </button>
              <button type="button" className="btn btn-sm btn-ghost" onClick={() => void handleDismissCrash()}>
                Dismiss
              </button>
            </div>
          </div>
          {crashDetailsOpen && diag.latestCrashSummary && (
            <pre
              className="small muted"
              style={{
                margin: 0,
                padding: "8px 10px",
                borderRadius: 6,
                background: "rgba(0, 0, 0, 0.25)",
                maxHeight: 180,
                overflow: "auto",
                whiteSpace: "pre-wrap",
                wordBreak: "break-word",
              }}
            >
              {diag.latestCrashSummary}
            </pre>
          )}
        </div>
      )}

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
              {groups[g].map((it) => {
                const timingTitle = `Audio: ${it.audioMs ?? 0} ms · STT: ${it.sttMs ?? 0} ms · AI: ${it.llmMs ?? 0} ms · Paste: ${it.pasteMs ?? 0} ms`;
                return (
                  <article key={it.id} className="feed-item" title={timingTitle}>
                    <div className="feed-time" title={timingTitle}>
                      {g === "Earlier" ? formatShortDate(it.createdAt) : formatClock(it.createdAt)}
                    </div>
                    <div>
                      <div className="feed-text">{it.finalText}</div>
                      {(it.appName || it.llmProvider || it.polishNote) && (
                        <div className="row" style={{ marginTop: 6, gap: 6 }}>
                          {it.appName && <span className="pill">{it.appName.replace(/\.exe$/i, "")}</span>}
                          {it.llmProvider && (
                            <span className="pill" title={timingTitle}>
                              AI polished
                            </span>
                          )}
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
                );
              })}
            </section>
          ),
        )
      )}
    </div>
  );
}
