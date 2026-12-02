import { getCurrentWebview } from "@tauri-apps/api/webview";
import { open } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";
import {
  type FileInspection_Serialize,
  type ImportMode,
  type ImportProgress_Serialize,
  type ImportTelemetry,
  type SttModelChoice,
  commands,
  events,
} from "../bindings";
import { formatError } from "../lib/format";
import { LANGUAGES } from "../lib/packs";
import { useApp } from "../lib/state";
import type { SettingsSection } from "./SettingsPage";
import { Icon, Modal, ProgressBar } from "./ui";

export const MEDIA_EXTENSIONS = [
  "mp3",
  "m4a",
  "wav",
  "mp4",
  "webm",
  "mkv",
  "ogg",
  "oga",
  "opus",
  "flac",
  "aac",
  "mov",
  "wma",
];

/** Opens the Windows file picker for one audio or video file. */
export async function pickRecording(): Promise<string | null> {
  const picked = await open({
    multiple: false,
    directory: false,
    title: "Import a recording",
    filters: [{ name: "Audio and video", extensions: MEDIA_EXTENSIONS }],
  });
  return typeof picked === "string" ? picked : null;
}

/** Calls `onFile` when an audio/video file is dropped anywhere on the window. */
export function useFileDrop(onFile: (path: string) => void, onHover?: (hovering: boolean) => void) {
  useEffect(() => {
    const un = getCurrentWebview().onDragDropEvent((ev) => {
      const p = ev.payload;
      if (p.type === "enter" || p.type === "over") onHover?.(true);
      if (p.type === "leave") onHover?.(false);
      if (p.type === "drop") {
        onHover?.(false);
        const file = p.paths.find((f) => MEDIA_EXTENSIONS.includes(f.split(".").pop()?.toLowerCase() ?? ""));
        if (file) onFile(file);
      }
    });
    return () => {
      void un.then((f) => f());
    };
  }, [onFile, onHover]);
}

function minutes(s: number | null | undefined): string {
  if (!s) return "unknown length";
  const total = Math.round(s);
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const sec = total % 60;
  if (h > 0) return `${h} h ${m} min`;
  if (m > 0) return `${m} min ${sec} s`;
  return `${sec} s`;
}

const STAGE_LABEL: Record<string, string> = {
  decoding: "Reading the recording",
  detecting_speakers: "Finding who spoke",
  transcribing: "Writing the transcript",
  summarizing: "Writing meeting notes",
  completed: "Done",
  cancelled: "Cancelled",
  failed: "Could not finish",
};

export function ImportModal({
  path,
  onClose,
  onStarted,
  onOpenSettings,
}: {
  path: string;
  onClose: () => void;
  onStarted: () => void;
  onOpenSettings: (s: SettingsSection) => void;
}) {
  const { toast } = useApp();
  const [info, setInfo] = useState<FileInspection_Serialize | null>(null);
  const [mode, setMode] = useState<ImportMode>("meeting");
  const [model, setModel] = useState<SttModelChoice>("auto");
  const [language, setLanguage] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const [numSpeakersText, setNumSpeakersText] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    setInfo(null);
    void commands.inspectMediaFile(path).then((i) => {
      setInfo(i);
      setTitle(i.defaultTitle);
      if (!i.meetingPackInstalled) setMode("memo");
    });
  }, [path]);

  const parsedSpeakers = (() => {
    const n = Number.parseInt(numSpeakersText.trim(), 10);
    return Number.isFinite(n) && n > 0 && n <= 20 ? n : null;
  })();

  const needsExtra = (language && ["zh", "ja", "ko", "ar", "hi", "tr"].includes(language)) || model === "whisper";
  const start = async () => {
    setBusy(true);
    try {
      await commands.startFileImport({
        path,
        mode,
        model,
        language,
        title: title.trim() || null,
        numSpeakers: mode === "meeting" ? parsedSpeakers : null,
      });
      onStarted();
      onClose();
    } catch (e) {
      toast(formatError(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <Modal title="Import a recording" onClose={onClose}>
      {!info ? (
        <p className="muted">Checking the audio...</p>
      ) : (
        <div className="stack">
          <div>
            <div style={{ fontWeight: 600, wordBreak: "break-all" }}>{info.fileName}</div>
            <div className="small muted">{minutes(info.durationSeconds)}</div>
            {info.error ? (
              <div className="banner error" style={{ marginTop: 8 }}>
                {info.error}
              </div>
            ) : (
              info.report && (
                <div className={`health ${info.report.warnings.length ? "warn" : ""}`}>
                  <Icon name={info.report.warnings.length ? "help" : "check"} size={14} />
                  {info.report.warnings.length
                    ? info.report.warnings.join(" ")
                    : `Good audio quality. Sound in ${Math.round(info.report.speechPercent ?? 0)}% of the recording.`}
                </div>
              )
            )}
          </div>

          <div className="grid-2">
            <button
              type="button"
              className={`choice ${mode === "meeting" ? "on" : ""}`}
              onClick={() => setMode("meeting")}
            >
              <span className="radio" />
              <span>
                <strong>Recorded meeting</strong>
                <span className="small muted" style={{ display: "block", marginTop: 2 }}>
                  Detects who spoke and writes meeting notes.
                </span>
              </span>
            </button>
            <button
              type="button"
              className={`choice ${mode === "memo" ? "on" : ""}`}
              onClick={() => setMode("memo")}
            >
              <span className="radio" />
              <span>
                <strong>Single-speaker recording</strong>
                <span className="small muted" style={{ display: "block", marginTop: 2 }}>
                  Faster transcript for voice memos or lectures.
                </span>
              </span>
            </button>
          </div>
          {mode === "meeting" && !info.meetingPackInstalled && (
            <div className="banner">
              <Icon name="download" />
              <div style={{ flex: 1 }} className="small">
                Telling voices apart needs the Meeting Notes Pack (about 31 MB).
              </div>
              <button type="button" className="btn btn-sm" onClick={() => onOpenSettings("models")}>
                Download
              </button>
            </div>
          )}

          <div className="grid-2 form-row">
            <div>
              <label className="label" htmlFor="imp-title">
                Title
              </label>
              <input id="imp-title" className="input" value={title} onChange={(e) => setTitle(e.target.value)} />
            </div>
            <div>
              <label className="label" htmlFor="imp-lang">
                Language
              </label>
              <select
                id="imp-lang"
                className="select"
                value={language ?? ""}
                onChange={(e) => setLanguage(e.target.value || null)}
              >
                {LANGUAGES.map((l) => (
                  <option key={l.code ?? "auto"} value={l.code ?? ""}>
                    {l.code === null ? "Auto-detect" : l.label}
                  </option>
                ))}
              </select>
            </div>
          </div>
          <details className="advanced">
            <summary>Speech model &amp; speaker clustering</summary>
            {mode === "meeting" && (
              <div style={{ marginTop: 8 }}>
                <label className="label" htmlFor="imp-speakers">
                  Expected speakers (optional)
                </label>
                <input
                  id="imp-speakers"
                  type="number"
                  min={1}
                  max={20}
                  className="input"
                  placeholder="Auto-detect"
                  value={numSpeakersText}
                  onChange={(e) => setNumSpeakersText(e.target.value)}
                />
                <p className="hint">Leave blank for automatic clustering, or enter the exact count (e.g. 2 or 3).</p>
              </div>
            )}
            <div className="segmented" style={{ marginTop: 8 }}>
              {(["auto", "parakeet", "whisper"] as SttModelChoice[]).map((m) => (
                <button key={m} type="button" className={model === m ? "on" : ""} onClick={() => setModel(m)}>
                  {m === "auto" ? "Automatic" : m === "parakeet" ? "Parakeet (fast)" : "Whisper Turbo"}
                </button>
              ))}
            </div>
            <p className="hint">
              Automatic uses Parakeet for 25 European languages and Whisper Turbo for the others.
            </p>
          </details>
          {needsExtra && !info.extraLanguagesInstalled && (
            <p className="hint">This language needs the Extra Languages Pack (Settings &gt; Voice &amp; AI Models).</p>
          )}

          <div className="row" style={{ justifyContent: "flex-end" }}>
            <button type="button" className="btn btn-ghost" onClick={onClose}>
              Cancel
            </button>
            <button
              type="button"
              className="btn btn-primary"
              onClick={start}
              disabled={busy || !!info.error || (mode === "meeting" && !info.meetingPackInstalled)}
            >
              Start transcription
            </button>
          </div>
        </div>
      )}
    </Modal>
  );
}

/** Progress card for the running import, shown above the meeting list. */
export function ImportProgressCard({
  onOpenMeeting,
  onTelemetry,
}: {
  onOpenMeeting: (id: number) => void;
  onTelemetry?: (t: ImportTelemetry) => void;
}) {
  const { toast } = useApp();
  const [job, setJob] = useState<ImportProgress_Serialize | null>(null);

  useEffect(() => {
    void commands.getFileImport().then(setJob);
    const un = events.fileImportProgressEvent.listen((ev) => {
      const p = ev.payload;
      if (p.stage === "completed") {
        setJob(null);
        toast(`${p.fileName} is ready.`);
        if (p.meetingId !== null) onOpenMeeting(p.meetingId);
      } else if (p.stage === "cancelled") {
        setJob(null);
      } else if (p.stage === "failed") {
        setJob(null);
        toast(p.message ?? "The import failed.");
      } else {
        setJob(p);
      }
    });
    const unTel = events.fileImportTelemetryEvent.listen((ev) => {
      onTelemetry?.(ev.payload.telemetry);
    });
    return () => {
      void un.then((f) => f());
      void unTel.then((f) => f());
    };
  }, [onOpenMeeting, onTelemetry, toast]);

  if (!job) return null;
  const eta = job.etaSeconds && job.etaSeconds > 5 ? ` - about ${minutes(job.etaSeconds)} left` : "";
  return (
    <div className="card import-card">
      <div className="row-between">
        <div style={{ minWidth: 0 }}>
          <div style={{ fontWeight: 600, overflow: "hidden", textOverflow: "ellipsis", whiteSpace: "nowrap" }}>
            {job.fileName}
          </div>
          <div className="small muted">
            {STAGE_LABEL[job.stage] ?? job.stage}
            {eta}
          </div>
        </div>
        <button type="button" className="btn btn-sm" onClick={() => void commands.cancelFileImport(job.jobId)}>
          Cancel
        </button>
      </div>
      <div style={{ marginTop: 10 }}>
        <ProgressBar value={(job.percent ?? 0) / 100} />
      </div>
    </div>
  );
}
