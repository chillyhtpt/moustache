import { downloadDir, join } from "@tauri-apps/api/path";
import { open, save } from "@tauri-apps/plugin-dialog";
import { useEffect, useState } from "react";
import {
  type CrashReportPreview_Serialize,
  type CrashReportSaved_Serialize,
  type DiagnosticsReport_Serialize,
  type HudEdge,
  type LlmConfig_Serialize,
  type LlmPreset,
  type ModelId,
  type PolishTestResult,
  type SpeakerProfile,
  type SpeakerSample,
  commands,
  events,
} from "../bindings";
import { formatBytes, formatClock, formatError, formatShortDate } from "../lib/format";
import {
  CORE_VOICE_PACK,
  EXTRA_LANGUAGES_PACK,
  MEETING_PACK,
  LANGUAGES,
  LOCAL_AI_TIERS,
  TRIGGER_KEYS,
  packStatus,
  tierModelId,
  triggerLabel,
} from "../lib/packs";
import { useApp } from "../lib/state";
import { MEDIA_EXTENSIONS } from "./ImportRecording";
import { VoiceEnrollModal } from "./VoiceEnrollModal";
import { CopyButton, DownloadLine, Icon, MacPermissionsCard, MicMeter, Modal, ProgressBar, Toggle } from "./ui";

export type SettingsSection = "general" | "microphone" | "voices" | "models" | "polish" | "integrations" | "updates";

const SECTIONS: { id: SettingsSection; label: string }[] = [
  { id: "general", label: "General & Shortcuts" },
  { id: "microphone", label: "Microphone" },
  { id: "voices", label: "Voices" },
  { id: "models", label: "Voice & AI Models" },
  { id: "polish", label: "AI Polish" },
  { id: "integrations", label: "Integrations (CLI & MCP)" },
  { id: "updates", label: "Updates & Diagnostics" },
];

export function SettingsPage({
  section,
  onSection,
  onRunWizard,
}: {
  section: SettingsSection;
  onSection: (s: SettingsSection) => void;
  onRunWizard: () => void;
}) {
  return (
    <div className="page" style={{ maxWidth: 1000 }}>
      <div className="page-head">
        <h1 className="page-title">Settings</h1>
      </div>
      <div className="settings-layout">
        <nav className="settings-nav" aria-label="Settings sections">
          {SECTIONS.map((s) => (
            <button
              key={s.id}
              type="button"
              className={`nav-item ${section === s.id ? "active" : ""}`}
              onClick={() => onSection(s.id)}
            >
              {s.label}
            </button>
          ))}
          <button type="button" className="nav-item" onClick={onRunWizard}>
            Run Setup Wizard
          </button>
        </nav>
        <div className="settings-content">
          {section === "general" && <GeneralSection />}
          {section === "microphone" && <MicrophoneSection />}
          {section === "voices" && <VoicesSection onOpenModels={() => onSection("models")} />}
          {section === "models" && <ModelsSection onOpenPolish={() => onSection("polish")} />}
          {section === "polish" && <PolishSection />}
          {section === "integrations" && <IntegrationsSection />}
          {section === "updates" && <UpdatesSection />}
        </div>
      </div>
    </div>
  );
}

function SettingRow({ title, sub, children }: { title: string; sub?: string; children: React.ReactNode }) {
  return (
    <div className="settings-row">
      <div className="settings-row-info">
        <div style={{ fontWeight: 600 }}>{title}</div>
        {sub && <div className="small muted settings-row-sub">{sub}</div>}
      </div>
      <div className="settings-row-control">{children}</div>
    </div>
  );
}

/* Integrations (CLI & MCP) */

const MCP_COMMAND = "claude mcp add --scope user moustache -- moustache-cli mcp";
const TRANSCRIBE_EXAMPLE = 'moustache-cli transcribe "C:\\Recordings\\team call.m4a" --format md --out notes.md';

function CommandLine({ text }: { text: string }) {
  return (
    <div className="command-line">
      <code>{text}</code>
      <CopyButton text={text} label="Copy command" />
    </div>
  );
}

function IntegrationsSection() {
  const { info, toast } = useApp();
  const [connecting, setConnecting] = useState(false);
  const [connectNote, setConnectNote] = useState<string | null>(null);
  const mcpCmd =
    info?.cliPath && !info.isWindows
      ? `claude mcp add --scope user moustache -- "${info.cliPath}" mcp`
      : MCP_COMMAND;
  const exampleCmd = info?.isWindows
    ? TRANSCRIBE_EXAMPLE
    : 'moustache-cli transcribe ~/Recordings/team-call.m4a --format md --out notes.md';

  const handleConnect = async () => {
    setConnecting(true);
    setConnectNote(null);
    try {
      const msg = await commands.connectClaudeCode();
      setConnectNote(msg);
      toast("Connected Moustache to Claude Code.");
    } catch (e) {
      setConnectNote(formatError(e));
    } finally {
      setConnecting(false);
    }
  };

  return (
    <div className="stack">
      <div className="card settings-card">
        <h3 className="card-title">Use Moustache from coding agents</h3>
        <p className="card-sub">
          moustache-cli transcribes recordings, checks audio quality and searches your meetings and dictations. It runs
          offline on this computer, with the same models and history as this app.
        </p>
        <div className="row" style={{ marginTop: 10, gap: 6, flexWrap: "wrap" }}>
          {info?.cliPath ? (
            <span
              className="pill pill-success settings-path"
              style={{ whiteSpace: "normal", maxWidth: "100%" }}
            >
              Installed: {info.cliPath}
            </span>
          ) : (
            <span className="pill" style={{ whiteSpace: "normal", maxWidth: "100%" }}>
              Installed with the Moustache installer (on your PATH as moustache-cli)
            </span>
          )}
        </div>
      </div>
      <div className="card settings-card">
        <div className="row-between" style={{ flexWrap: "wrap", gap: 12 }}>
          <div style={{ flex: "1 1 240px", minWidth: 0 }}>
            <h3 className="card-title">Claude Code (MCP)</h3>
            <p className="card-sub">Connect once for all projects (`--scope user`) or copy the command below.</p>
          </div>
          <button type="button" className="btn btn-primary btn-sm" disabled={connecting} onClick={() => void handleConnect()}>
            {connecting ? "Connecting…" : "Connect to Claude Code"}
          </button>
        </div>
        {connectNote && <p className="hint" style={{ marginTop: 8 }}>{connectNote}</p>}
        <div style={{ marginTop: 10 }}>
          <CommandLine text={mcpCmd} />
        </div>
        <p className="hint">
          Tools: inspect_audio, transcribe_file, search_transcripts, list_meetings, get_meeting, get_status,
          get_diagnostics. Other MCP clients start the same command: moustache-cli mcp.
        </p>
      </div>
      <div className="card settings-card">
        <h3 className="card-title">Terminal and scripts</h3>
        <CommandLine text={exampleCmd} />
        <p className="hint">
          Formats: md, json, srt, txt. Add --mode memo for one speaker, --no-save to keep it out of Meetings. Progress goes
          to stderr; only the result goes to stdout. Open a new terminal after installing so PATH is up to date.
        </p>
      </div>
    </div>
  );
}

/* General & Shortcuts */

function GeneralSection() {
  const { settings, saveSettings, info, refreshInfo, toast } = useApp();
  const [retryingHook, setRetryingHook] = useState(false);
  const key = triggerLabel(settings.triggerKey);
  const g = settings.gestures;
  const p = settings.paste;
  const hud = settings.hud;
  const hook = info?.hookHealth;

  const retryHook = async () => {
    setRetryingHook(true);
    try {
      await commands.restartKeyboardHook();
      await refreshInfo();
    } catch (e) {
      toast(formatError(e));
    } finally {
      setRetryingHook(false);
    }
  };

  return (
    <div className="stack">
      {info?.wisprFlowDetected && (
        <div className="banner">
          <Icon name="help" />
          <div style={{ flex: 1, minWidth: 0 }}>
            <strong>Wispr Flow is also installed on this PC.</strong>
            <div className="small muted">
              Both apps can compete for the Caps Lock key if active at the same time. Quit Wispr Flow or choose a different
              trigger key in Settings if Caps Lock behaves unexpectedly.
            </div>
          </div>
        </div>
      )}
      <div className="card settings-card">
        <h3 className="card-title">Your dictation key</h3>
        <p className="card-sub">One key does everything.</p>
        <div className="grid-2" style={{ marginTop: 14 }}>
          <div className="check done" style={{ borderColor: "var(--border)" }}>
            <Icon name="mic" />
            <div>
              <div style={{ fontWeight: 600 }}>
                Hold <kbd>{key}</kbd>
              </div>
              <div className="small muted">Talk while you hold it. Let go to paste.</div>
            </div>
          </div>
          <div className="check done" style={{ borderColor: "var(--border)" }}>
            <Icon name="spark" />
            <div>
              <div style={{ fontWeight: 600 }}>
                Double-tap <kbd>{key}</kbd>
              </div>
              <div className="small muted">Hands-free. Pause or tap once to finish.</div>
            </div>
          </div>
        </div>
        <div style={{ marginTop: 16 }}>
          <label className="label" htmlFor="trigger-key">
            Prefer a different key?
          </label>
          <select
            id="trigger-key"
            className="select"
            value={settings.triggerKey}
            onChange={(e) => saveSettings({ triggerKey: e.target.value as typeof settings.triggerKey })}
          >
            {TRIGGER_KEYS.map((k) => (
              <option key={k.key} value={k.key}>
                {k.label}
              </option>
            ))}
          </select>
          <p className="hint">{TRIGGER_KEYS.find((k) => k.key === settings.triggerKey)?.note}</p>
        </div>
        <div className="divider" />
        <SettingRow title="Press Esc to cancel" sub="Stops a recording without pasting anything.">
          <span className="pill">Always on</span>
        </SettingRow>
        <SettingRow
          title="Always show compact floating bar"
          sub="A small bar at the bottom of the screen. Click it to start or stop. It hides during full-screen apps."
        >
          <Toggle
            on={settings.alwaysShowBar}
            onChange={(v) => saveSettings({ alwaysShowBar: v })}
            label="Always show compact floating bar"
          />
        </SettingRow>
        <SettingRow
          title="Always paste into the app where I started talking"
          sub="Restores focus to the window that was active at key-down before pasting."
        >
          <Toggle
            on={p.pasteIntoOriginalApp}
            onChange={(v) => saveSettings({ paste: { ...p, pasteIntoOriginalApp: v } })}
            label="Always paste into original app"
          />
        </SettingRow>
        <SettingRow
          title="Remove filler words"
          sub='Removes "um" and "uh" instantly, also when AI Polish is off.'
        >
          <Toggle
            on={settings.removeFillers}
            onChange={(v) => saveSettings({ removeFillers: v })}
            label="Remove filler words"
          />
        </SettingRow>
        {settings.triggerKey === "caps_lock" && (
          <SettingRow
            title="Quick single tap types capitals"
            sub="A short single tap still switches Caps Lock on or off."
          >
            <Toggle
              on={g.singleTapPolicy === "toggleNativeCapsLock"}
              onChange={(v) =>
                saveSettings({ gestures: { ...g, singleTapPolicy: v ? "toggleNativeCapsLock" : "ignore" } })
              }
              label="Single tap toggles Caps Lock"
            />
          </SettingRow>
        )}
        {hook && (
          <SettingRow
            title="Global key listener"
            sub={
              hook.active
                ? hook.reinstallCount > 0
                  ? `Active (recovered ${hook.reinstallCount} time${hook.reinstallCount === 1 ? "" : "s"} after sleep or lock)`
                  : "Active — Caps Lock is intercepted before the OS sees it."
                : (hook.error ?? "Not active — press Retry or restart Moustache.")
            }
          >
            <div className="row" style={{ gap: 8 }}>
              <span className={`pill ${hook.active ? "pill-success" : "pill-warn"}`}>
                {hook.active ? "Active" : "Inactive"}
              </span>
              {!hook.active && (
                <button type="button" className="btn btn-sm" onClick={retryHook} disabled={retryingHook}>
                  {retryingHook ? "Retrying…" : "Retry"}
                </button>
              )}
            </div>
          </SettingRow>
        )}
      </div>

      <MacPermissionsCard />

      <details className="advanced">
        <summary>Advanced</summary>
        <div className="advanced-body stack">
          <NumberSetting
            title="Hold time before recording starts"
            unit="ms"
            value={g.holdThresholdMs}
            min={120}
            max={800}
            onChange={(v) => saveSettings({ gestures: { ...g, holdThresholdMs: v } })}
          />
          <NumberSetting
            title="Double-tap window"
            unit="ms"
            value={g.doubleTapWindowMs}
            min={150}
            max={800}
            onChange={(v) => saveSettings({ gestures: { ...g, doubleTapWindowMs: v } })}
          />
          <SettingRow title="Restore my clipboard after pasting">
            <Toggle
              on={p.restoreClipboard}
              onChange={(v) => saveSettings({ paste: { ...p, restoreClipboard: v } })}
              label="Restore clipboard"
            />
          </SettingRow>
          <NumberSetting
            title="Clipboard restore delay"
            unit="ms"
            value={p.restoreDelayMs}
            min={100}
            max={2000}
            onChange={(v) => saveSettings({ paste: { ...p, restoreDelayMs: v } })}
          />
          <div>
            <span className="label">Recording pill position</span>
            <div className="row" style={{ flexWrap: "wrap" }}>
              <div className="segmented">
                {(["bottom", "left", "right"] as HudEdge[]).map((edge) => (
                  <button
                    key={edge}
                    type="button"
                    className={hud.edge === edge ? "on" : ""}
                    onClick={() => saveSettings({ hud: { ...hud, edge } })}
                  >
                    {edge[0].toUpperCase() + edge.slice(1)}
                  </button>
                ))}
              </div>
              <input
                type="range"
                min={0}
                max={1}
                step={0.01}
                value={hud.anchor ?? 0.5}
                onChange={(e) => saveSettings({ hud: { ...hud, anchor: Number(e.target.value) } })}
                style={{ flex: 1, minWidth: 160, accentColor: "var(--accent)" }}
                aria-label="Pill offset"
              />
            </div>
          </div>
        </div>
      </details>
    </div>
  );
}

function NumberSetting({
  title,
  unit,
  value,
  min,
  max,
  onChange,
}: {
  title: string;
  unit: string;
  value: number;
  min: number;
  max: number;
  onChange: (v: number) => void;
}) {
  const [draft, setDraft] = useState(String(value));
  useEffect(() => setDraft(String(value)), [value]);
  return (
    <SettingRow title={title}>
      <div className="row" style={{ gap: 6 }}>
        <input
          className="input"
          style={{ width: 96, textAlign: "right" }}
          inputMode="numeric"
          value={draft}
          onChange={(e) => setDraft(e.target.value.replace(/[^0-9]/g, ""))}
          onBlur={() => {
            const n = Math.min(max, Math.max(min, Number(draft) || value));
            setDraft(String(n));
            if (n !== value) onChange(n);
          }}
        />
        <span className="muted small">{unit}</span>
      </div>
    </SettingRow>
  );
}

/* Voices (Voice Enrollment & Profiles) */

function VoicesSection({ onOpenModels }: { onOpenModels: () => void }) {
  const { toast } = useApp();
  const [packReady, setPackReady] = useState(true);
  const [profiles, setProfiles] = useState<SpeakerProfile[]>([]);
  const [expandedId, setExpandedId] = useState<number | null>(null);
  const [samples, setSamples] = useState<SpeakerSample[]>([]);
  const [enrollModal, setEnrollModal] = useState<{
    title: string;
    initialName: string;
    isSelf: boolean;
    profileId: number | null;
  } | null>(null);
  const [fileModal, setFileModal] = useState<{
    path: string;
    name: string;
    isSelf: boolean;
    profileId: number | null;
  } | null>(null);
  const [renamingId, setRenamingId] = useState<number | null>(null);
  const [renameText, setRenameText] = useState("");
  const [fileBusy, setFileBusy] = useState(false);

  const reload = async () => {
    try {
      const [ready, list] = await Promise.all([
        commands.meetingPackInstalled(),
        commands.listSpeakerProfiles(),
      ]);
      setPackReady(ready);
      setProfiles(list);
    } catch (e) {
      toast(formatError(e));
    }
  };

  useEffect(() => {
    void reload();
  }, []);

  const toggleSamples = async (profileId: number) => {
    if (expandedId === profileId) {
      setExpandedId(null);
      setSamples([]);
      return;
    }
    setExpandedId(profileId);
    try {
      setSamples(await commands.listSpeakerSamples(profileId));
    } catch (e) {
      toast(formatError(e));
    }
  };

  const pickAudioForVoice = async (profileId: number | null, existingName = "", isSelf = false) => {
    const selected = await open({
      multiple: false,
      title: "Select speech sample (at least 3 seconds)",
      filters: [{ name: "Audio / Video", extensions: MEDIA_EXTENSIONS }],
    });
    if (!selected || typeof selected !== "string") return;
    const base = selected.split(/[/\\]/).pop()?.replace(/\.[^.]+$/, "") ?? "Speaker";
    setFileModal({
      path: selected,
      name: existingName || base,
      isSelf,
      profileId,
    });
  };

  const submitFileVoice = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!fileModal || fileBusy) return;
    setFileBusy(true);
    try {
      const updated = await commands.enrollVoiceFromFile(
        fileModal.path,
        fileModal.name.trim() || "Speaker",
        fileModal.isSelf,
        fileModal.profileId,
      );
      setProfiles(updated);
      if (expandedId !== null && fileModal.profileId === expandedId) {
        setSamples(await commands.listSpeakerSamples(expandedId));
      }
      toast("Voiceprint saved.");
      setFileModal(null);
    } catch (err) {
      toast(formatError(err));
    } finally {
      setFileBusy(false);
    }
  };

  const hasSelf = profiles.some((p) => p.isSelf);

  return (
    <div className="stack">
      {!packReady && (
        <div className="banner error">
          <Icon name="download" />
          <div style={{ flex: 1 }}>
            <strong>Meeting Notes Pack required for voiceprints.</strong>
            <div className="small muted">Download it in Voice &amp; AI Models to enroll and match speakers.</div>
          </div>
          <button type="button" className="btn btn-primary btn-sm" onClick={onOpenModels}>
            Open Models
          </button>
        </div>
      )}

      <div className="card settings-card">
        <div className="row-between" style={{ alignItems: "flex-start", flexWrap: "wrap" }}>
          <div>
            <h3 className="card-title">Voice Profiles</h3>
            <p className="card-sub">
              Teach Moustache your own voice or teammates&apos; voices so meetings and imported recordings label everyone accurately.
            </p>
          </div>
        </div>
        <div className="row" style={{ gap: 8, marginTop: 14, flexWrap: "wrap" }}>
          <button
            type="button"
            className="btn btn-primary"
            disabled={!packReady}
            onClick={() =>
              setEnrollModal({
                title: hasSelf ? "Add another sample for You" : "Enroll my voice",
                initialName: "You",
                isSelf: true,
                profileId: profiles.find((p) => p.isSelf)?.id ?? null,
              })
            }
          >
            <Icon name="mic" size={16} />
            {hasSelf ? "Add sample for my voice" : "Enroll My Voice (15s)"}
          </button>
          <button
            type="button"
            className="btn"
            disabled={!packReady}
            onClick={() =>
              setEnrollModal({
                title: "Add speaker via microphone",
                initialName: "",
                isSelf: false,
                profileId: null,
              })
            }
          >
            <Icon name="plus" size={16} />
            Add Voice (Mic 15s)
          </button>
          <button
            type="button"
            className="btn"
            disabled={!packReady}
            onClick={() => void pickAudioForVoice(null, "", false)}
          >
            <Icon name="upload" size={16} />
            Add Voice from File…
          </button>
        </div>
      </div>

      {profiles.length === 0 ? (
        <div className="empty">No voice profiles yet. Record a 15-second clip or name a speaker in any meeting transcript.</div>
      ) : (
        <div className="stack">
          {profiles.map((p) => (
            <div key={p.id} className="card settings-card">
              <div className="row-between" style={{ gap: 10, flexWrap: "wrap" }}>
                <div style={{ minWidth: 0 }}>
                  {renamingId === p.id ? (
                    <form
                      className="row"
                      style={{ gap: 6 }}
                      onSubmit={async (e) => {
                        e.preventDefault();
                        if (!renameText.trim() || p.id === null) return;
                        try {
                          setProfiles(await commands.renameSpeakerProfile(p.id, renameText.trim()));
                          setRenamingId(null);
                        } catch (err) {
                          toast(formatError(err));
                        }
                      }}
                    >
                      <input
                        className="input"
                        style={{ width: 180 }}
                        value={renameText}
                        autoFocus
                        onChange={(e) => setRenameText(e.target.value)}
                      />
                      <button type="submit" className="btn btn-sm btn-primary">
                        Save
                      </button>
                      <button type="button" className="btn btn-sm btn-ghost" onClick={() => setRenamingId(null)}>
                        Cancel
                      </button>
                    </form>
                  ) : (
                    <div className="row" style={{ gap: 8 }}>
                      <strong style={{ fontSize: 15 }}>{p.name}</strong>
                      {p.isSelf && <span className="pill pill-accent">You</span>}
                      <span className="pill">
                        {p.samples} sample{p.samples === 1 ? "" : "s"}
                      </span>
                    </div>
                  )}
                  <div className="small muted" style={{ marginTop: 4 }}>
                    Updated {formatShortDate(p.updatedAt)} {formatClock(p.updatedAt)}
                  </div>
                </div>
                <div className="row" style={{ gap: 6, flexWrap: "wrap" }}>
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={p.id === null}
                    onClick={() => p.id !== null && void toggleSamples(p.id)}
                  >
                    {expandedId === p.id ? "Hide samples" : "Samples"}
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={!packReady || p.id === null}
                    onClick={() =>
                      setEnrollModal({
                        title: `Add mic sample for ${p.name}`,
                        initialName: p.name,
                        isSelf: p.isSelf,
                        profileId: p.id,
                      })
                    }
                  >
                    + Mic
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm"
                    disabled={!packReady || p.id === null}
                    onClick={() => void pickAudioForVoice(p.id, p.name, p.isSelf)}
                  >
                    + File
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    onClick={() => {
                      setRenamingId(p.id);
                      setRenameText(p.name);
                    }}
                  >
                    Rename
                  </button>
                  <button
                    type="button"
                    className="btn btn-sm btn-ghost"
                    onClick={async () => {
                      if (!window.confirm(`Remove voice profile for ${p.name}?`)) return;
                      try {
                        setProfiles(await commands.deleteSpeakerProfile(p.id));
                        if (expandedId === p.id) setExpandedId(null);
                      } catch (err) {
                        toast(formatError(err));
                      }
                    }}
                  >
                    Delete
                  </button>
                </div>
              </div>

              {expandedId === p.id && (
                <div style={{ marginTop: 12, paddingTop: 10, borderTop: "1px solid var(--border)" }} className="stack">
                  {samples.length === 0 ? (
                    <div className="small muted">No individual samples stored.</div>
                  ) : (
                    samples.map((s) => (
                      <div key={s.id} className="row-between small" style={{ flexWrap: "wrap", gap: 8 }}>
                        <span>
                          Clip · {((s.durationMs ?? 0) / 1000).toFixed(1)}s · {formatShortDate(s.createdAt)}{" "}
                          {formatClock(s.createdAt)}
                        </span>
                        <button
                          type="button"
                          className="btn btn-sm btn-ghost"
                          onClick={async () => {
                            try {
                              const next = await commands.deleteSpeakerSample(s.id);
                              setProfiles(next);
                              if (p.id !== null) {
                                setSamples(await commands.listSpeakerSamples(p.id));
                              }
                            } catch (err) {
                              toast(formatError(err));
                            }
                          }}
                        >
                          Remove sample
                        </button>
                      </div>
                    ))
                  )}
                </div>
              )}
            </div>
          ))}
        </div>
      )}

      {enrollModal && (
        <VoiceEnrollModal
          title={enrollModal.title}
          initialName={enrollModal.initialName}
          isSelf={enrollModal.isSelf}
          profileId={enrollModal.profileId}
          onClose={() => setEnrollModal(null)}
          onSaved={async (updated) => {
            setProfiles(updated);
            if (expandedId !== null) {
              setSamples(await commands.listSpeakerSamples(expandedId));
            }
          }}
        />
      )}

      {fileModal && (
        <Modal title="Enroll voice from audio file" onClose={() => !fileBusy && setFileModal(null)}>
          <form className="stack" onSubmit={(e) => void submitFileVoice(e)}>
            <div className="small muted" style={{ wordBreak: "break-all" }}>
              {fileModal.path}
            </div>
            {fileModal.profileId === null && (
              <>
                <div>
                  <label className="label" htmlFor="voice-file-name">
                    Speaker name
                  </label>
                  <input
                    id="voice-file-name"
                    className="input"
                    value={fileModal.name}
                    onChange={(e) => setFileModal({ ...fileModal, name: e.target.value })}
                  />
                </div>
                <label className="row" style={{ gap: 8, cursor: "pointer" }}>
                  <input
                    type="checkbox"
                    checked={fileModal.isSelf}
                    onChange={(e) => setFileModal({ ...fileModal, isSelf: e.target.checked })}
                  />
                  <span className="small">This is my voice (&quot;You&quot;)</span>
                </label>
              </>
            )}
            <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
              <button type="button" className="btn btn-ghost" disabled={fileBusy} onClick={() => setFileModal(null)}>
                Cancel
              </button>
              <button type="submit" className="btn btn-primary" disabled={fileBusy || !fileModal.name.trim()}>
                {fileBusy ? "Processing…" : "Save Voiceprint"}
              </button>
            </div>
          </form>
        </Modal>
      )}
    </div>
  );
}

/* Microphone */

function MicrophoneSection() {
  const { settings, saveSettings, devices, refreshDevices } = useApp();
  return (
    <div className="card settings-card stack">
      <div>
        <label className="label" htmlFor="mic">
          Microphone
        </label>
        <div className="row">
          <select
            id="mic"
            className="select"
            style={{ flex: 1, minWidth: 0 }}
            value={settings.selectedInputDevice ?? ""}
            onChange={(e) => saveSettings({ selectedInputDevice: e.target.value || null })}
          >
            <option value="">Windows default microphone</option>
            {devices.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
                {d.isDefault ? " (default)" : ""}
              </option>
            ))}
          </select>
          <button type="button" className="btn" onClick={refreshDevices} aria-label="Refresh microphones">
            <Icon name="refresh" size={16} />
          </button>
        </div>
      </div>
      <MicMeter deviceId={settings.selectedInputDevice} />
      <p className="hint">The microphone is only on while you hold the key or test it here.</p>
    </div>
  );
}

/* Voice & AI Models */

function PackCard({
  title,
  badge,
  description,
  ids,
}: {
  title: string;
  badge?: string;
  description: string;
  ids: ModelId[];
}) {
  const { models, downloadPack, cancelPack, packProgress, refreshModels, toast } = useApp();
  const [confirm, setConfirm] = useState(false);
  const status = packStatus(models, ids);
  const progress = packProgress(ids);
  return (
    <div className="card settings-card">
      <div className="row-between" style={{ flexWrap: "wrap", gap: 12 }}>
        <div style={{ flex: "1 1 240px", minWidth: 0 }}>
          <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
            <h3 className="card-title">{title}</h3>
            {badge && <span className="pill">{badge}</span>}
            {status.installed && <span className="pill pill-success">Installed</span>}
          </div>
          <p className="card-sub">
            {description} {formatBytes(status.total)}.
          </p>
        </div>
        <div className="settings-actions">
          {progress ? (
            <button type="button" className="btn btn-sm" onClick={() => cancelPack(ids)}>
              Cancel
            </button>
          ) : status.installed ? (
            <button type="button" className="btn btn-sm btn-ghost" onClick={() => setConfirm(true)}>
              Remove
            </button>
          ) : (
            <button type="button" className="btn btn-primary btn-sm" onClick={() => downloadPack(ids)}>
              <Icon name="download" size={14} />
              {status.downloaded > 0 ? "Resume" : "Download"}
            </button>
          )}
        </div>
      </div>
      {progress && (
        <div style={{ marginTop: 12 }}>
          <DownloadLine progress={progress} />
        </div>
      )}
      {confirm && (
        <Modal title={`Remove ${title}?`} onClose={() => setConfirm(false)}>
          <p className="muted">You can download it again at any time.</p>
          <div className="row" style={{ justifyContent: "flex-end" }}>
            <button type="button" className="btn" onClick={() => setConfirm(false)}>
              Keep
            </button>
            <button
              type="button"
              className="btn btn-danger"
              onClick={async () => {
                try {
                  for (const id of ids) await commands.deleteModel(id);
                } catch (e) {
                  toast(formatError(e));
                }
                setConfirm(false);
                await refreshModels();
              }}
            >
              Remove
            </button>
          </div>
        </Modal>
      )}
    </div>
  );
}

function ModelsSection({ onOpenPolish }: { onOpenPolish: () => void }) {
  const { settings, saveSettings } = useApp();
  const tier = LOCAL_AI_TIERS.find((t) => t.tier === settings.llm.localTier) ?? LOCAL_AI_TIERS[0];
  return (
    <div className="stack">
      <PackCard
        title="Core Voice Pack"
        badge="Required"
        description="Speech recognition for 25 European languages, including English, Dutch and Portuguese. Runs offline."
        ids={CORE_VOICE_PACK}
      />
      <div className="card settings-card">
        <div className="row-between" style={{ flexWrap: "wrap", gap: 12 }}>
          <div style={{ flex: "1 1 240px", minWidth: 0 }}>
            <h3 className="card-title">Built-In Local AI Polish</h3>
            <p className="card-sub">
              Cleans up punctuation and filler words on your computer. Choose a size below.
            </p>
          </div>
          <button type="button" className="btn btn-sm btn-ghost" onClick={onOpenPolish}>
            AI Polish settings
          </button>
        </div>
        <div className="segmented" style={{ marginTop: 12 }}>
          {LOCAL_AI_TIERS.map((t) => (
            <button
              key={t.tier}
              type="button"
              className={settings.llm.localTier === t.tier ? "on" : ""}
              onClick={() => saveSettings({ llm: { ...settings.llm, localTier: t.tier } })}
            >
              {t.name}
            </button>
          ))}
        </div>
        <p className="hint">{tier.blurb}</p>
      </div>
      {LOCAL_AI_TIERS.map((t) => (
        <PackCard
          key={t.tier}
          title={`Local AI: ${t.name}`}
          badge={t.tier === settings.llm.localTier ? "In use" : undefined}
          description={`${t.model}. ${t.blurb}`}
          ids={[t.id]}
        />
      ))}
      <PackCard
        title="Extra Languages Pack"
        badge="Optional"
        description="Adds 99+ languages, including Chinese, Japanese and Arabic."
        ids={EXTRA_LANGUAGES_PACK}
      />
      <PackCard
        title="Meeting Notes Pack"
        badge="Optional"
        description="Tells voices apart in meetings and recognises people you named before. Loaded only during and right after a meeting."
        ids={MEETING_PACK}
      />
      <div className="card settings-card">
        <SettingRow
          title="Offer notes when a call starts"
          sub="Moustache checks which app uses your microphone (Teams, Zoom, Meet, Slack, Discord, Webex). It never listens until you click Take notes."
        >
          <Toggle
            on={settings.meetingDetection}
            onChange={(v) => saveSettings({ meetingDetection: v })}
            label="Offer notes when a call starts"
          />
        </SettingRow>
        <SettingRow
          title="Remove call audio from my microphone"
          sub="Echo cancellation for online calls, so the other people are not also written down as you."
        >
          <Toggle
            on={settings.meetingEchoCancellation}
            onChange={(v) => saveSettings({ meetingEchoCancellation: v })}
            label="Echo cancellation"
          />
        </SettingRow>
        <SettingRow
          title="Follow my Teams mute button"
          sub="While you are muted in Teams, Moustache does not transcribe your microphone. In Teams, turn on Settings > Privacy > Manage API, then select Allow when Teams asks. You can always pause your mic with Ctrl+Alt+M."
        >
          <Toggle
            on={settings.meetingTeamsMuteSync}
            onChange={(v) => saveSettings({ meetingTeamsMuteSync: v })}
            label="Follow my Teams mute button"
          />
        </SettingRow>
        <SettingRow
          title="Meeting language"
          sub="The main language of your meetings. Moustache uses it to find lines that came out in the wrong language. You can change it per meeting while it records."
        >
          <select
            className="select"
            aria-label="Meeting language"
            value={settings.meetingLanguage ?? "auto"}
            onChange={(e) => saveSettings({ meetingLanguage: e.target.value === "auto" ? null : e.target.value })}
          >
            <option value="auto">Detect</option>
            <option value="nl">Dutch</option>
            <option value="en">English</option>
            <option value="de">German</option>
            <option value="fr">French</option>
            <option value="es">Spanish</option>
          </select>
        </SettingRow>
        <SettingRow
          title="Check short lines in another language again"
          sub="After the meeting, lines that look like the wrong language or have low confidence are decoded again with Whisper Large v3 Turbo in the meeting language. Needs Whisper installed. Runs on this PC."
        >
          <Toggle
            on={settings.meetingRedecodeSuspects}
            onChange={(v) => saveSettings({ meetingRedecodeSuspects: v })}
            label="Check short lines again"
          />
        </SettingRow>
        <SettingRow
          title="Fix dictionary words in transcripts"
          sub="After the meeting, words that sound like a dictionary term are replaced by that term. Every change is underlined and you can undo it."
        >
          <Toggle
            on={settings.meetingDictionaryPass}
            onChange={(v) => saveSettings({ meetingDictionaryPass: v })}
            label="Fix dictionary words"
          />
        </SettingRow>
        <SettingRow
          title="Local AI transcript check"
          sub="After the meeting, the local AI may replace a word or a short phrase with a dictionary term, a name or a clear spelling fix. It cannot rewrite or translate text. Every change is underlined and you can undo it. Runs on this PC."
        >
          <select
            className="select"
            aria-label="Local AI transcript check"
            value={settings.meetingCorrectionTier ?? "off"}
            onChange={(e) =>
              saveSettings({
                meetingCorrectionTier: e.target.value === "off" ? null : (e.target.value as "fast" | "balanced" | "deep"),
              })
            }
          >
            <option value="off">Off</option>
            <option value="fast">Fast (Qwen3.5 0.8B)</option>
            <option value="balanced">Balanced (Qwen3.5 2B)</option>
            <option value="deep">Deep (Gemma 4 E2B)</option>
          </select>
        </SettingRow>
        <SettingRow
          title="Stop recording when the call ends"
          sub="Moustache sees that the call ended (Teams API, the call app audio, the meeting window, or silence). You get 15 s to select Keep recording."
        >
          <Toggle
            on={settings.meetingAutoStop}
            onChange={(v) => saveSettings({ meetingAutoStop: v })}
            label="Stop recording when the call ends"
          />
        </SettingRow>
        {settings.meetingAutoStop && (
          <NumberSetting
            title="Stop after silence on the call and my microphone"
            unit="seconds"
            value={settings.meetingSilenceStopSecs}
            min={15}
            max={600}
            onChange={(v) => saveSettings({ meetingSilenceStopSecs: v })}
          />
        )}
      </div>
      <div className="card settings-card">
        <label className="label" htmlFor="lang">
          Language you speak
        </label>
        <select
          id="lang"
          className="select"
          value={settings.languageHint ?? ""}
          onChange={(e) => saveSettings({ languageHint: e.target.value || null })}
        >
          {LANGUAGES.map((l) => (
            <option key={l.code ?? "auto"} value={l.code ?? ""}>
              {l.label}
            </option>
          ))}
        </select>
        <p className="hint">
          Automatic detection covers the Core Voice Pack languages. For Chinese and other languages, install the
          Extra Languages Pack and pick your language here.
        </p>
      </div>
    </div>
  );
}

/* AI Polish */

const POLISH_OPTIONS: { id: LlmPreset; title: string; sub: string; badge?: string }[] = [
  {
    id: "off",
    title: "Off (fastest, voice only)",
    sub: "Moustache pastes exactly what it heard, with no AI rewrite.",
  },
  {
    id: "local",
    title: "Built-In Local AI",
    sub: "Private and offline. No Ollama, no accounts, no API keys. English, Dutch, Chinese, Portuguese and more.",
    badge: "Recommended",
  },
  {
    id: "open_router",
    title: "OpenRouter (cloud)",
    sub: "One key for Claude, GPT, DeepSeek and many more. Your text is sent to the model you pick.",
  },
  {
    id: "ollama",
    title: "Ollama (on this computer)",
    sub: "Use models you already run in Ollama.",
  },
];

function PolishSection() {
  const { settings, saveSettings, models, downloadPack, packProgress, toast } = useApp();
  const llm = settings.llm;
  const setLlm = (patch: Partial<LlmConfig_Serialize>) => saveSettings({ llm: { ...llm, ...patch } });
  const tierId = tierModelId(llm.localTier);
  const tierInstalled = models.find((m) => m.id === tierId)?.installed ?? false;
  const progress = packProgress([tierId]);
  const [result, setResult] = useState<PolishTestResult | null>(null);
  const [testing, setTesting] = useState(false);
  const sample = "um so i think we should uh move the demo to friday you know";

  const runTest = async () => {
    setTesting(true);
    setResult(null);
    try {
      setResult(await commands.testAiPolish(llm, "natural", sample));
    } catch (e) {
      toast(formatError(e));
    } finally {
      setTesting(false);
    }
  };

  return (
    <div className="stack">
      {POLISH_OPTIONS.map((o) => (
        <button
          key={o.id}
          type="button"
          className={`choice ${llm.preset === o.id ? "on" : ""}`}
          onClick={() => setLlm({ preset: o.id })}
        >
          <span className="radio" />
          <span>
            <span className="row" style={{ gap: 8 }}>
              <strong>{o.title}</strong>
              {o.badge && <span className="pill pill-accent">{o.badge}</span>}
            </span>
            <span className="small muted" style={{ display: "block", marginTop: 2 }}>
              {o.sub}
            </span>
          </span>
        </button>
      ))}

      {llm.preset === "local" && (
        <div className="card settings-card stack">
          <div>
            <span className="label">Model size</span>
            <div className="segmented">
              {LOCAL_AI_TIERS.map((t) => (
                <button
                  key={t.tier}
                  type="button"
                  className={llm.localTier === t.tier ? "on" : ""}
                  onClick={() => setLlm({ localTier: t.tier })}
                >
                  {t.name} {t.tier === "fast" ? "0.8B" : t.tier === "balanced" ? "2B" : ""}
                </button>
              ))}
            </div>
            <p className="hint">{LOCAL_AI_TIERS.find((t) => t.tier === llm.localTier)?.blurb}</p>
          </div>
          {!tierInstalled && !progress && (
            <button type="button" className="btn btn-primary" onClick={() => downloadPack([tierId])}>
              <Icon name="download" size={16} />
              Download and enable (
              {formatBytes(models.find((m) => m.id === tierId)?.totalBytes)})
            </button>
          )}
          {progress && <DownloadLine progress={progress} />}
          {tierInstalled && <span className="pill pill-success">Ready. Runs only on this computer.</span>}
        </div>
      )}

      {llm.preset === "open_router" && <OpenRouterCard llm={llm} setLlm={setLlm} />}
      {llm.preset === "ollama" && <OllamaCard llm={llm} setLlm={setLlm} />}

      {llm.preset !== "off" && (
        <div className="card settings-card">
          <div className="row-between" style={{ flexWrap: "wrap", gap: 12 }}>
            <div style={{ flex: "1 1 220px", minWidth: 0 }}>
              <h3 className="card-title">Test AI Polish</h3>
              <p className="card-sub">Runs one cleanup with your choice above.</p>
            </div>
            <button type="button" className="btn" onClick={runTest} disabled={testing}>
              {testing ? "Testing..." : "Run test"}
            </button>
          </div>
          {testing && llm.preset === "local" && (
            <p className="hint">The first run loads the model. This can take a few seconds.</p>
          )}
          {result && (
            <div className="example">
              <span className="before">{sample}</span>
              <span className="after">{result.output}</span>
              <span className="small muted">{result.latencyMs ?? 0} ms</span>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

function OpenRouterCard({
  llm,
  setLlm,
}: {
  llm: LlmConfig_Serialize;
  setLlm: (p: Partial<LlmConfig_Serialize>) => void;
}) {
  const { toast } = useApp();
  const [hasKey, setHasKey] = useState(false);
  const [key, setKey] = useState("");
  const [models, setModels] = useState<string[]>([]);
  const [filter, setFilter] = useState("");

  useEffect(() => {
    void commands.hasProviderApiKey("open_router").then(setHasKey);
    commands
      .listOpenrouterModels()
      .then(setModels)
      .catch(() => setModels([]));
  }, []);

  const shown = models.filter((m) => m.toLowerCase().includes(filter.toLowerCase())).slice(0, 200);

  return (
    <div className="card settings-card stack">
      <div>
        <label className="label" htmlFor="or-key">
          OpenRouter key
        </label>
        <div className="row" style={{ flexWrap: "wrap" }}>
          <input
            id="or-key"
            type="password"
            className="input"
            style={{ flex: "1 1 180px", minWidth: 0 }}
            placeholder={hasKey ? "Saved in Windows Credential Manager" : "sk-or-..."}
            value={key}
            onChange={(e) => setKey(e.target.value)}
          />
          <button
            type="button"
            className="btn"
            disabled={!key.trim()}
            onClick={async () => {
              try {
                await commands.setProviderApiKey("open_router", key);
                setKey("");
                setHasKey(true);
                toast("Key saved.");
              } catch (e) {
                toast(formatError(e));
              }
            }}
          >
            Save
          </button>
          {hasKey && (
            <button
              type="button"
              className="btn btn-ghost"
              onClick={async () => {
                await commands.setProviderApiKey("open_router", "");
                setHasKey(false);
              }}
            >
              Remove
            </button>
          )}
        </div>
        <p className="hint">
          Get a key at <span style={{ color: "var(--accent)", userSelect: "text" }}>openrouter.ai/keys</span>. The key is
          stored in Windows Credential Manager, not in Moustache files.
        </p>
      </div>
      <div>
        <label className="label" htmlFor="or-model">
          Model
        </label>
        {models.length > 0 ? (
          <>
            <input
              className="input"
              placeholder="Filter models, for example: claude, gpt, deepseek"
              value={filter}
              onChange={(e) => setFilter(e.target.value)}
              style={{ marginBottom: 8 }}
            />
            <select
              id="or-model"
              className="select"
              value={llm.openrouterModel}
              onChange={(e) => setLlm({ openrouterModel: e.target.value })}
            >
              <option value="">Choose a model</option>
              {llm.openrouterModel && !shown.includes(llm.openrouterModel) && (
                <option value={llm.openrouterModel}>{llm.openrouterModel}</option>
              )}
              {shown.map((m) => (
                <option key={m} value={m}>
                  {m}
                </option>
              ))}
            </select>
          </>
        ) : (
          <input
            id="or-model"
            className="input"
            placeholder="Model ID from openrouter.ai/models"
            value={llm.openrouterModel}
            onChange={(e) => setLlm({ openrouterModel: e.target.value })}
          />
        )}
      </div>
    </div>
  );
}

function OllamaCard({
  llm,
  setLlm,
}: {
  llm: LlmConfig_Serialize;
  setLlm: (p: Partial<LlmConfig_Serialize>) => void;
}) {
  const [models, setModels] = useState<string[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const detect = async () => {
    setError(null);
    try {
      setModels(await commands.listOllamaModels(llm.ollamaBaseUrl));
    } catch (e) {
      setModels([]);
      setError(formatError(e));
    }
  };

  // biome-ignore lint: detect once per address change
  useEffect(() => {
    void detect();
  }, [llm.ollamaBaseUrl]);

  return (
    <div className="card settings-card stack">
      <div className="row-between" style={{ flexWrap: "wrap", gap: 12 }}>
        <div style={{ flex: "1 1 220px", minWidth: 0 }}>
          <h3 className="card-title">Ollama</h3>
          <p className="card-sub">
            {error
              ? "Ollama is not running. Start Ollama, then check again."
              : models === null
                ? "Looking for Ollama..."
                : `Found ${models.length} installed model${models.length === 1 ? "" : "s"}.`}
          </p>
        </div>
        <button type="button" className="btn btn-sm" onClick={detect}>
          <Icon name="refresh" size={14} />
          Check again
        </button>
      </div>
      {models && models.length > 0 && (
        <select
          className="select"
          value={llm.ollamaModel}
          onChange={(e) => setLlm({ ollamaModel: e.target.value })}
          aria-label="Ollama model"
        >
          <option value="">Choose a model</option>
          {models.map((m) => (
            <option key={m} value={m}>
              {m}
            </option>
          ))}
        </select>
      )}
      <details className="advanced" style={{ marginTop: 0 }}>
        <summary>Advanced</summary>
        <div className="advanced-body">
          <label className="label" htmlFor="ollama-url">
            Ollama address
          </label>
          <input
            id="ollama-url"
            className="input"
            placeholder="http://127.0.0.1:11434"
            value={llm.ollamaBaseUrl ?? ""}
            onChange={(e) => setLlm({ ollamaBaseUrl: e.target.value || null })}
          />
        </div>
      </details>
    </div>
  );
}

/* Updates, Diagnostics & Uninstall */

function UpdatesSection() {
  const { settings, saveSettings, info, update, setUpdate, refreshModels, toast } = useApp();
  const [checking, setChecking] = useState(false);
  const [checked, setChecked] = useState<string | null>(null);
  const [installing, setInstalling] = useState(false);
  const [progress, setProgress] = useState<{ done: number; total: number | null } | null>(null);
  const [confirm, setConfirm] = useState<"models" | "uninstall" | null>(null);
  const [diag, setDiag] = useState<DiagnosticsReport_Serialize | null>(null);
  const [exportingDiag, setExportingDiag] = useState(false);
  const [diagIncludeMinidumps, setDiagIncludeMinidumps] = useState(false);
  const [crashPreview, setCrashPreview] = useState<CrashReportPreview_Serialize | null>(null);
  const [crashSaved, setCrashSaved] = useState<CrashReportSaved_Serialize | null>(null);
  const [crashBusy, setCrashBusy] = useState(false);
  const [crashIncludeDumps, setCrashIncludeDumps] = useState(false);

  useEffect(() => {
    void commands.getDiagnosticsReport(80).then(setDiag).catch(() => setDiag(null));
    const sub = events.updateProgressEvent.listen((ev) => {
      if (ev.payload.finished) return;
      setProgress({ done: ev.payload.downloadedBytes ?? 0, total: ev.payload.totalBytes ?? null });
    });
    return () => {
      void sub.then((u) => u());
    };
  }, []);

  const copyDiagnostics = async () => {
    try {
      const report = await commands.getDiagnosticsReport(100);
      setDiag(report);
      await navigator.clipboard.writeText(JSON.stringify(report, null, 2));
      toast("Sanitized diagnostics copied to clipboard.");
    } catch (e) {
      toast(formatError(e));
    }
  };

  const exportDiagnostics = async () => {
    if (exportingDiag) return;
    setExportingDiag(true);
    try {
      let defaultPath = `moustache-diagnostics-${new Date().toISOString().slice(0, 10)}.zip`;
      try {
        const downloads = await downloadDir();
        defaultPath = await join(downloads, defaultPath);
      } catch {
        // Fallback when Downloads lookup fails.
      }
      const dest = await save({
        title: "Save diagnostic bundle",
        defaultPath,
        filters: [{ name: "ZIP Archive", extensions: ["zip"] }],
      });
      if (!dest) return;
      await commands.exportDiagnosticsZip(dest, diagIncludeMinidumps);
      toast("Diagnostic bundle saved.");
    } catch (e) {
      toast(formatError(e));
    } finally {
      setExportingDiag(false);
    }
  };

  const prepareCrashReport = async (includeDumps: boolean) => {
    if (crashBusy) return;
    setCrashBusy(true);
    setCrashSaved(null);
    try {
      setCrashPreview(await commands.prepareCrashReport(includeDumps));
      setCrashIncludeDumps(includeDumps);
    } catch (e) {
      toast(formatError(e));
      setCrashIncludeDumps(crashPreview?.includeMinidumps ?? false);
    } finally {
      setCrashBusy(false);
    }
  };

  const sendCrashReport = async () => {
    if (crashBusy) return;
    setCrashBusy(true);
    try {
      const saved = await commands.sendCrashReport();
      setCrashSaved(saved);
      if (saved.browserError) toast(`Zip saved. ${saved.browserError}`);
    } catch (e) {
      toast(formatError(e));
    } finally {
      setCrashBusy(false);
    }
  };

  const check = async () => {
    setChecking(true);
    setChecked(null);
    try {
      const found = await commands.checkForUpdate();
      setUpdate(found);
      setChecked(found ? null : "You have the latest version.");
    } catch (e) {
      setChecked(formatError(e));
    } finally {
      setChecking(false);
    }
  };

  return (
    <div className="stack">
      <div className="card settings-card">
        <div className="row-between" style={{ flexWrap: "wrap", gap: 12 }}>
          <div style={{ flex: "1 1 220px", minWidth: 0 }}>
            <h3 className="card-title">Moustache {info?.version ?? ""}</h3>
            <p className="card-sub">Updates keep your models, history and settings.</p>
          </div>
          <button type="button" className="btn" onClick={check} disabled={checking || installing}>
            <Icon name="refresh" size={16} />
            {checking ? "Checking..." : "Check for Updates"}
          </button>
        </div>
        {checked && <p className="hint">{checked}</p>}
        {update && (
          <div className="banner" style={{ marginTop: 14, marginBottom: 0, display: "block" }}>
            <div className="row-between" style={{ flexWrap: "wrap", gap: 10 }}>
              <strong>Version {update.version} is available</strong>
              <button
                type="button"
                className="btn btn-primary btn-sm"
                disabled={installing}
                onClick={async () => {
                  setInstalling(true);
                  try {
                    await commands.installUpdate();
                  } catch (e) {
                    toast(formatError(e));
                    setInstalling(false);
                  }
                }}
              >
                {installing ? "Updating..." : "Update & Restart"}
              </button>
            </div>
            {update.notes && (
              <div className="small muted feed-text" style={{ marginTop: 8, maxHeight: 160, overflowY: "auto" }}>
                {update.notes}
              </div>
            )}
            {progress && (
              <div style={{ marginTop: 10 }}>
                <ProgressBar value={progress.total ? progress.done / progress.total : 0} />
                <div className="small muted" style={{ marginTop: 4 }}>
                  {formatBytes(progress.done)}
                  {progress.total ? ` of ${formatBytes(progress.total)}` : ""}
                </div>
              </div>
            )}
          </div>
        )}
        <div className="divider" />
        <SettingRow title="Check for updates automatically" sub="At startup and every 12 hours.">
          <Toggle
            on={settings.autoUpdateCheck}
            onChange={(v) => saveSettings({ autoUpdateCheck: v })}
            label="Automatic update checks"
          />
        </SettingRow>
      </div>

      <div className="card settings-card">
        <SettingRow
          title="Diagnostics & crash logs"
          sub={
            diag
              ? `${diag.logsDir} · ${diag.crashFiles.length} saved crash file(s)`
              : "No transcripts or keys are ever included in diagnostics."
          }
        >
          <div className="settings-actions">
            <button
              type="button"
              className="btn btn-sm"
              onClick={() => commands.openLogsFolder().catch((e) => toast(formatError(e)))}
            >
              <Icon name="folder" size={14} />
              Open Logs Folder
            </button>
            <button type="button" className="btn btn-sm" onClick={() => void copyDiagnostics()}>
              Copy Diagnostics
            </button>
            <button
              type="button"
              className="btn btn-sm btn-primary"
              disabled={exportingDiag}
              onClick={() => void exportDiagnostics()}
            >
              {exportingDiag ? "Exporting…" : "Export Diagnostic Bundle (.zip)"}
            </button>
            <label className="row" style={{ gap: 8, cursor: "pointer" }}>
              <input
                type="checkbox"
                checked={diagIncludeMinidumps}
                disabled={exportingDiag}
                onChange={(e) => setDiagIncludeMinidumps(e.target.checked)}
              />
              <span className="small">Include crash dumps (can contain fragments of dictated or meeting text)</span>
            </label>
          </div>
        </SettingRow>
        <div className="divider" />
        <SettingRow
          title="Report a problem"
          sub={
            diag?.previousExitKind
              ? `The last run ended without a clean shutdown (${diag.previousExitKind}). You see the full report before anything is sent.`
              : "Send a crash report to the Moustache team. You see the full report before anything is sent."
          }
        >
          <button type="button" className="btn btn-sm" disabled={crashBusy} onClick={() => void prepareCrashReport(false)}>
            {crashBusy && !crashPreview ? "Preparing…" : "Send Crash Report…"}
          </button>
        </SettingRow>
        <div className="divider" />
        <SettingRow title="Data folder" sub={info?.dataDir ?? ""}>
          <button type="button" className="btn btn-sm" onClick={() => commands.openDataFolder().catch((e) => toast(formatError(e)))}>
            <Icon name="folder" size={14} />
            Open Data Folder
          </button>
        </SettingRow>
        <div className="divider" />
        <SettingRow title="Downloaded models" sub="Free disk space. You can download them again later.">
          <button type="button" className="btn btn-sm" onClick={() => setConfirm("models")}>
            Clear Downloaded Models
          </button>
        </SettingRow>
        {info?.isWindows && (
          <>
            <div className="divider" />
            <SettingRow title="Uninstall Moustache" sub="Opens the Windows uninstaller. You can choose to keep or delete your data.">
              <button
                type="button"
                className="btn btn-sm btn-danger"
                disabled={!info.uninstallAvailable}
                onClick={() => setConfirm("uninstall")}
              >
                Uninstall Moustache
              </button>
            </SettingRow>
          </>
        )}
      </div>

      {crashPreview && (
        <Modal
          title="Send crash report"
          onClose={() => {
            setCrashPreview(null);
            setCrashSaved(null);
          }}
        >
          <p className="small muted">
            Send opens a new issue in the private repository {crashPreview.repo} in your browser, with the text below.
            You can edit it there before you submit. It also saves a zip file on this PC that you can drag into the
            issue. Audio, meeting text, transcripts, history and settings are never included. User names, e-mail
            addresses, device names and the computer name are removed.
            {crashPreview.bodyTruncated ? " The issue text is shortened to fit in the link; the zip has everything." : ""}
          </p>
          <label className="row" style={{ gap: 8, cursor: "pointer", marginBottom: 12 }}>
            <input
              type="checkbox"
              checked={crashIncludeDumps}
              disabled={crashBusy || crashSaved !== null}
              onChange={(e) => void prepareCrashReport(e.target.checked)}
            />
            <span className="small">Include crash dumps (can contain fragments of dictated or meeting text)</span>
          </label>
          <textarea
            className="textarea"
            readOnly
            value={crashPreview.previewText}
            aria-label="Crash report preview"
            style={{ minHeight: 280, fontFamily: "monospace", fontSize: 12 }}
          />
          {crashSaved ? (
            <div className="banner" style={{ marginTop: 12, marginBottom: 0, display: "block" }}>
              <div className="small">Zip saved: {crashSaved.zipPath}</div>
              <div className="small muted">Drag this file into the GitHub issue, then click Submit new issue.</div>
              <div className="row" style={{ justifyContent: "flex-end", marginTop: 8 }}>
                <button
                  type="button"
                  className="btn btn-sm"
                  onClick={() =>
                    commands.showCrashReportInFolder(crashSaved.zipPath).catch((e) => toast(formatError(e)))
                  }
                >
                  <Icon name="folder" size={14} />
                  Show in folder
                </button>
              </div>
            </div>
          ) : (
            <div className="row" style={{ justifyContent: "flex-end", marginTop: 12 }}>
              <button type="button" className="btn" onClick={() => setCrashPreview(null)}>
                Cancel
              </button>
              <button
                type="button"
                className="btn btn-primary"
                disabled={crashBusy}
                onClick={() => void sendCrashReport()}
              >
                {crashBusy ? "Sending…" : "Send"}
              </button>
            </div>
          )}
        </Modal>
      )}
      {confirm === "models" && (
        <Modal title="Clear all downloaded models?" onClose={() => setConfirm(null)}>
          <p className="muted">
            Voice and AI models are removed from this computer. Dictation stops working until you download the Core
            Voice Pack again.
          </p>
          <div className="row" style={{ justifyContent: "flex-end" }}>
            <button type="button" className="btn" onClick={() => setConfirm(null)}>
              Cancel
            </button>
            <button
              type="button"
              className="btn btn-danger"
              onClick={async () => {
                try {
                  await commands.clearDownloadedModels();
                  toast("Models removed.");
                } catch (e) {
                  toast(formatError(e));
                }
                setConfirm(null);
                await refreshModels();
              }}
            >
              Clear models
            </button>
          </div>
        </Modal>
      )}
      {confirm === "uninstall" && (
        <Modal title="Uninstall Moustache?" onClose={() => setConfirm(null)}>
          <p className="muted">
            Moustache closes and the Windows uninstaller opens. To also delete your models and history, select "Delete
            the application data" in the uninstaller.
          </p>
          <div className="row" style={{ justifyContent: "flex-end" }}>
            <button type="button" className="btn" onClick={() => setConfirm(null)}>
              Cancel
            </button>
            <button
              type="button"
              className="btn btn-danger"
              onClick={() => commands.uninstallMoustache().catch((e) => toast(formatError(e)))}
            >
              Uninstall
            </button>
          </div>
        </Modal>
      )}
    </div>
  );
}
