import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { type PermissionGrant, type PermissionOverview, commands, events } from "../bindings";
import { formatBytes, formatDuration } from "../lib/format";

type IconName =
  | "home"
  | "book"
  | "snippet"
  | "style"
  | "settings"
  | "help"
  | "copy"
  | "trash"
  | "search"
  | "check"
  | "download"
  | "mic"
  | "mic-off"
  | "spark"
  | "key"
  | "refresh"
  | "folder"
  | "plus"
  | "x"
  | "arrow-up"
  | "people"
  | "stop"
  | "pencil"
  | "upload";

const PATHS: Record<IconName, string> = {
  home: "M3 10.5 12 3l9 7.5V20a1 1 0 0 1-1 1h-5v-6H9v6H4a1 1 0 0 1-1-1z",
  book: "M4 4.5A2.5 2.5 0 0 1 6.5 2H20v17H6.5A2.5 2.5 0 0 0 4 21.5zM4 21.5A2.5 2.5 0 0 1 6.5 19H20v3H6.5",
  snippet: "M8 6h13M8 12h13M8 18h7M3.5 6h.01M3.5 12h.01M3.5 18h.01",
  style: "M12 3a9 9 0 1 0 0 18c1 0 1.5-.8 1.5-1.5 0-1.2-1-1.5-1-2.5 0-.8.7-1.5 1.5-1.5H16a5 5 0 0 0 5-5c0-4.1-4-7.5-9-7.5zM7.5 12h.01M10 7.5h.01M15 7.5h.01",
  settings:
    "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6zM19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z",
  help: "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20zM9.1 9a3 3 0 0 1 5.8 1c0 2-3 3-3 3M12 17h.01",
  copy: "M9 9h11v11H9zM5 15H4V4h11v1",
  trash: "M3 6h18M8 6V4h8v2M19 6l-1 14H6L5 6",
  search: "M11 19a8 8 0 1 0 0-16 8 8 0 0 0 0 16zM21 21l-4.3-4.3",
  check: "M20 6 9 17l-5-5",
  download: "M12 3v12M7 10l5 5 5-5M5 21h14",
  mic: "M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3zM19 10v2a7 7 0 0 1-14 0v-2M12 19v3",
  "mic-off": "M3 3l18 18M9 9v3a3 3 0 0 0 5.1 2.1M15 10V5a3 3 0 0 0-5.7-1.3M19 10v2a7 7 0 0 1-.9 3.4M5 10v2a7 7 0 0 0 11.5 5.4M12 19v3",
  spark: "M12 3l1.9 5.8L20 11l-6.1 2.2L12 19l-1.9-5.8L4 11l6.1-2.2z",
  key: "M2 18v3h3l9.3-9.3a5 5 0 1 0-3-3zM16.5 7.5h.01",
  refresh: "M21 12a9 9 0 1 1-2.6-6.4L21 8M21 3v5h-5",
  folder: "M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z",
  plus: "M12 5v14M5 12h14",
  x: "M18 6 6 18M6 6l12 12",
  "arrow-up": "M12 19V5M5 12l7-7 7 7",
  people:
    "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M9 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8zM22 21v-2a4 4 0 0 0-3-3.9M16 3.1a4 4 0 0 1 0 7.8",
  stop: "M7 7h10v10H7z",
  pencil: "M4 20h4L19 9l-4-4L4 16zM14 6l4 4",
  upload: "M12 15V3M7 8l5-5 5 5M5 21h14",
};

/** Icon-only copy button with a short checkmark confirmation. */
export function CopyButton({ text, label = "Copy" }: { text: string; label?: string }) {
  const [done, setDone] = useState(false);
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setDone(true);
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setDone(false), 1500);
    } catch {
      setDone(false);
    }
  };
  return (
    <button
      type="button"
      className={`icon-btn ${done ? "done" : ""}`}
      onClick={copy}
      aria-label={done ? "Copied" : label}
      title={done ? "Copied" : label}
    >
      <Icon name={done ? "check" : "copy"} size={16} />
    </button>
  );
}

export function Icon({ name, size = 18 }: { name: IconName; size?: number }) {
  return (
    <svg
      width={size}
      height={size}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={PATHS[name]} />
    </svg>
  );
}

export function Toggle({
  on,
  onChange,
  label,
}: {
  on: boolean;
  onChange: (next: boolean) => void;
  label: string;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={on}
      aria-label={label}
      className={`toggle ${on ? "on" : ""}`}
      onClick={() => onChange(!on)}
    />
  );
}

export function Modal({
  title,
  onClose,
  children,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
}) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => e.key === "Escape" && onClose();
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="modal-backdrop" onMouseDown={onClose}>
      <div className="modal" role="dialog" aria-label={title} onMouseDown={(e) => e.stopPropagation()}>
        <div className="row-between" style={{ marginBottom: 16 }}>
          <h2 className="card-title" style={{ fontSize: 18 }}>
            {title}
          </h2>
          <button type="button" className="btn btn-ghost btn-sm" onClick={onClose} aria-label="Close">
            <Icon name="x" size={16} />
          </button>
        </div>
        {children}
      </div>
    </div>
  );
}

export function ProgressBar({ value }: { value: number }) {
  return (
    <div className="progress" role="progressbar" aria-valuenow={Math.round(value * 100)}>
      <div style={{ width: `${Math.min(100, Math.max(0, value * 100))}%` }} />
    </div>
  );
}

export type PackProgress = {
  downloaded: number;
  total: number;
  bytesPerSecond: number;
};

export function DownloadLine({ progress }: { progress: PackProgress }) {
  const remaining = progress.total - progress.downloaded;
  const eta = progress.bytesPerSecond > 0 ? remaining / progress.bytesPerSecond : 0;
  return (
    <div className="stack" style={{ gap: 6 }}>
      <ProgressBar value={progress.total ? progress.downloaded / progress.total : 0} />
      <div className="row-between small muted">
        <span>
          {formatBytes(progress.downloaded)} of {formatBytes(progress.total)}
        </span>
        <span>
          {progress.bytesPerSecond > 0
            ? `${formatBytes(progress.bytesPerSecond)}/s, about ${formatDuration(eta)} left`
            : "Starting..."}
        </span>
      </div>
    </div>
  );
}

const BARS = 28;

/** Live microphone level meter. Starts a short mic test while mounted. */
export function MicMeter({
  deviceId,
  onHeard,
}: {
  deviceId: string | null;
  onHeard?: () => void;
}) {
  const [levels, setLevels] = useState<number[]>(() => Array(BARS).fill(0));
  const [heard, setHeard] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const heardRef = useRef(false);
  const onHeardRef = useRef(onHeard);
  onHeardRef.current = onHeard;

  useEffect(() => {
    let alive = true;
    const unlisten = events.micLevelEvent.listen((ev) => {
      if (!alive) return;
      const level = Math.min(1, Math.max(0, ev.payload ?? 0));
      setLevels((prev) => [...prev.slice(1), level]);
      if (level > 0.12 && !heardRef.current) {
        heardRef.current = true;
        setHeard(true);
        onHeardRef.current?.();
      }
    });
    commands
      .startMicTest(deviceId)
      .then(() => setError(null))
      .catch((e) => setError(String(e)));
    return () => {
      alive = false;
      void unlisten.then((u) => u());
      void commands.stopMicTest();
    };
  }, [deviceId]);

  return (
    <div className="stack" style={{ gap: 8 }}>
      <div className={`meter ${heard ? "ok" : "live"}`} aria-label="Microphone level">
        {levels.map((l, i) => (
          // biome-ignore lint: index keys are stable for a fixed-size meter
          <span key={i} style={{ height: `${Math.max(8, l * 100)}%` }} />
        ))}
      </div>
      {error ? (
        <span className="small" style={{ color: "var(--danger)" }}>
          Moustache cannot open this microphone. Pick another one or check system privacy settings.
        </span>
      ) : (
        <span className="small" style={{ color: heard ? "var(--success)" : "var(--text-2)" }}>
          {heard ? "Moustache can hear you." : "Say a few words so Moustache can hear you."}
        </span>
      )}
    </div>
  );
}

const MAC_PERMISSION_ROWS: {
  area: "microphone" | "accessibility" | "input_monitoring" | "system_audio_capture";
  field: keyof Pick<PermissionOverview, "microphone" | "accessibility" | "inputMonitoring" | "systemAudioCapture">;
  title: string;
  sub: string;
}[] = [
  {
    area: "microphone",
    field: "microphone",
    title: "Microphone",
    sub: "Needed to record dictation and meetings.",
  },
  {
    area: "input_monitoring",
    field: "inputMonitoring",
    title: "Input Monitoring",
    sub: "Needed to listen for your Caps Lock key without typing uppercase.",
  },
  {
    area: "accessibility",
    field: "accessibility",
    title: "Accessibility",
    sub: "Needed to paste text into any app and learn your corrections.",
  },
  {
    area: "system_audio_capture",
    field: "systemAudioCapture",
    title: "System Audio Capture",
    sub: "Needed to record remote participants in online call notes.",
  },
];

function grantLabel(g: PermissionGrant): { text: string; ok: boolean } {
  if (g === "granted") return { text: "Allowed", ok: true };
  if (g === "notRequired") return { text: "Not needed", ok: true };
  return { text: "Needed", ok: false };
}

export function MacPermissionsCard() {
  const [perms, setPerms] = useState<PermissionOverview | null>(null);
  const [checking, setChecking] = useState(false);

  const refresh = useCallback(async () => {
    setChecking(true);
    try {
      setPerms(await commands.getPermissions());
    } catch {
      setPerms(null);
    } finally {
      setChecking(false);
    }
  }, []);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  if (!perms || perms.hostOs !== "macOs") {
    return null;
  }

  return (
    <div className="card stack">
      <div className="row-between">
        <div>
          <h3 className="card-title">macOS permissions</h3>
          <p className="card-sub">Allow these in System Settings so Moustache works across every app.</p>
        </div>
        <button type="button" className="btn btn-sm btn-ghost" onClick={refresh} disabled={checking}>
          <Icon name="refresh" size={14} />
          {checking ? "Checking…" : "Refresh"}
        </button>
      </div>
      {MAC_PERMISSION_ROWS.map((row) => {
        const { text, ok } = grantLabel(perms[row.field]);
        return (
          <div key={row.area} className="row-between" style={{ paddingTop: 6 }}>
            <div>
              <div style={{ fontWeight: 500 }}>{row.title}</div>
              <div className="small muted">{row.sub}</div>
            </div>
            <div className="row" style={{ gap: 8 }}>
              <span className={`pill ${ok ? "pill-success" : "pill-warn"}`}>{text}</span>
              {!ok && (
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() => void commands.openPermissionSettings(row.area)}
                >
                  Open Settings
                </button>
              )}
            </div>
          </div>
        );
      })}
    </div>
  );
}
