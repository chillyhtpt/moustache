import {
  type AppSettings_Serialize,
  type AudioDeviceInfo,
  type CloudSttPreset,
  type HudEdge,
  type HudState,
  type ModelId,
  type ModelStatus,
  type PermissionOverview,
  type SingleTapPolicy,
  commands,
} from "../bindings";

interface OnboardingDictationTabProps {
  settings: AppSettings_Serialize;
  devices: AudioDeviceInfo[];
  permissions: PermissionOverview | null;
  hudState: HudState;
  models: ModelStatus[];
  onSaveSettings: (next: AppSettings_Serialize) => Promise<void>;
  onOpenModels: () => void;
  onQuickDownload: (id: ModelId) => void;
  busy: boolean;
}

const CORE_TIER_A_IDS: ModelId[] = [
  "silero-vad-v6",
  "smart-turn-v3-2",
  "parakeet-tdt-v3-int8",
];

function hudBadge(state: HudState): { label: string; className: string } {
  switch (state.kind) {
    case "idle":
      return { label: "HUD Idle (mic closed)", className: "bg-zinc-800 text-zinc-300" };
    case "recording":
      return {
        label: state.hands_free ? "Recording (Hands-Free)" : "Recording (Push-to-Talk)",
        className: "bg-emerald-950 text-emerald-300 border border-emerald-700",
      };
    case "processing":
      return {
        label: "Processing STT + Context",
        className: "bg-amber-950 text-amber-300 border border-amber-700",
      };
    case "notice":
      return {
        label: state.message,
        className: state.is_error
          ? "bg-red-950 text-red-300 border border-red-700"
          : "bg-zinc-800 text-zinc-200",
      };
  }
}

export function OnboardingDictationTab({
  settings,
  devices,
  permissions,
  hudState,
  models,
  onSaveSettings,
  onOpenModels,
  onQuickDownload,
  busy,
}: OnboardingDictationTabProps) {
  const missingTierA = models.filter(
    (m) => CORE_TIER_A_IDS.includes(m.id) && !m.installed,
  );
  const badge = hudBadge(hudState);

  const patchSettings = (partial: Partial<AppSettings_Serialize>) => {
    void onSaveSettings({ ...settings, ...partial });
  };

  return (
    <div className="space-y-6">
      <header className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold">Dictation &amp; Onboarding</h1>
          <p className="text-sm text-zinc-400">
            Zero idle microphone capture. Native Direct2D HUD pill renders outside WebView.
          </p>
        </div>
        <span className={`px-3 py-1.5 rounded-full text-xs font-medium ${badge.className}`}>
          {badge.label}
        </span>
      </header>

      {missingTierA.length > 0 && (
        <section className="rounded-lg border border-amber-800/70 bg-amber-950/20 p-4 space-y-3">
          <div className="flex items-center justify-between gap-2">
            <div>
              <h2 className="text-sm font-semibold text-amber-200">
                First-Run Setup: Core Tier-A Local Models Needed
              </h2>
              <p className="text-xs text-amber-300/80">
                Download SHA-256 verified VAD, Smart-Turn, and Parakeet TDT v3 for offline dictation.
              </p>
            </div>
            <button
              type="button"
              onClick={onOpenModels}
              className="px-3 py-1.5 rounded-md bg-amber-600/20 border border-amber-500/40 text-xs text-amber-100 hover:bg-amber-600/30"
            >
              Open Models Tab
            </button>
          </div>
          <div className="flex flex-wrap gap-2">
            {missingTierA.map((m) => (
              <button
                key={m.id}
                type="button"
                onClick={() => onQuickDownload(m.id)}
                className="px-3 py-1.5 rounded-md bg-zinc-900 border border-zinc-700 text-xs hover:border-zinc-500"
              >
                Download {m.displayName}
              </button>
            ))}
          </div>
        </section>
      )}

      {permissions && (
        <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-3">
          <div className="flex items-center justify-between">
            <h2 className="text-sm font-semibold">OS Permissions ({permissions.hostOs})</h2>
          </div>
          <div className="grid grid-cols-1 sm:grid-cols-3 gap-3 text-xs">
            {(
              [
                ["Microphone", permissions.microphone, "microphone"],
                ["Accessibility", permissions.accessibility, "accessibility"],
                ["Input Monitoring", permissions.inputMonitoring, "inputMonitoring"],
              ] as const
            ).map(([label, grant, area]) => (
              <div
                key={area}
                className="flex items-center justify-between rounded-md border border-zinc-800 bg-zinc-950/70 px-3 py-2"
              >
                <div>
                  <div className="text-zinc-300 font-medium">{label}</div>
                  <div
                    className={
                      grant === "denied" ? "text-red-400" : "text-emerald-400"
                    }
                  >
                    {grant}
                  </div>
                </div>
                {grant === "denied" && (
                  <button
                    type="button"
                    onClick={() => void commands.openPermissionSettings(area)}
                    className="px-2 py-1 rounded bg-zinc-800 text-zinc-200 hover:bg-zinc-700"
                  >
                    Grant
                  </button>
                )}
              </div>
            ))}
          </div>
        </section>
      )}

      <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-4">
        <h2 className="text-sm font-semibold">Universal Key (Caps Lock State Machine)</h2>
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-4 text-sm">
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Hold threshold (ms)</span>
            <input
              type="number"
              min={150}
              max={800}
              disabled={busy}
              value={settings.gestures.holdThresholdMs}
              onChange={(e) =>
                patchSettings({
                  gestures: {
                    ...settings.gestures,
                    holdThresholdMs: Number(e.target.value) || 250,
                  },
                })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            />
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Double-tap window (ms)</span>
            <input
              type="number"
              min={150}
              max={600}
              disabled={busy}
              value={settings.gestures.doubleTapWindowMs}
              onChange={(e) =>
                patchSettings({
                  gestures: {
                    ...settings.gestures,
                    doubleTapWindowMs: Number(e.target.value) || 300,
                  },
                })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            />
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Single short tap</span>
            <select
              disabled={busy}
              value={settings.gestures.singleTapPolicy}
              onChange={(e) =>
                patchSettings({
                  gestures: {
                    ...settings.gestures,
                    singleTapPolicy: e.target.value as SingleTapPolicy,
                  },
                })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            >
              <option value="ignore">Cancel silently (ignore)</option>
              <option value="toggleNativeCapsLock">Toggle native Caps Lock</option>
            </select>
          </label>
        </div>
      </section>

      <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-4">
        <h2 className="text-sm font-semibold">Audio, STT &amp; Clipboard Paste</h2>
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-4 text-sm">
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Input Microphone</span>
            <select
              disabled={busy}
              value={settings.selectedInputDevice ?? ""}
              onChange={(e) =>
                patchSettings({
                  selectedInputDevice: e.target.value || null,
                })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            >
              <option value="">System Default (Cached)</option>
              {devices.map((dev) => (
                <option key={dev.id} value={dev.id}>
                  {dev.name} ({dev.sampleRate} Hz, {dev.channels}ch)
                </option>
              ))}
            </select>
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Language Hint (blank = Auto-LID)</span>
            <input
              type="text"
              placeholder="e.g. en, nl, ja, or blank for Auto"
              disabled={busy}
              value={settings.languageHint ?? ""}
              onChange={(e) =>
                patchSettings({ languageHint: e.target.value.trim() || null })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            />
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">STT Engine</span>
            <select
              disabled={busy}
              value={settings.cloudStt ?? "local"}
              onChange={(e) =>
                patchSettings({
                  cloudStt:
                    e.target.value === "local"
                      ? null
                      : (e.target.value as CloudSttPreset),
                })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            >
              <option value="local">Local ONNX (Parakeet TDT v3 / Whisper Fallback)</option>
              <option value="openAiTranscribe">BYOK Cloud: OpenAI gpt-4o-transcribe</option>
              <option value="deepgramFlux">BYOK Cloud: Deepgram Nova/Flux</option>
              <option value="elevenLabsScribe">BYOK Cloud: ElevenLabs Scribe</option>
            </select>
          </label>
          <div className="space-y-2">
            <label className="flex items-center gap-2 text-xs text-zinc-300">
              <input
                type="checkbox"
                disabled={busy}
                checked={settings.paste.restoreClipboard}
                onChange={(e) =>
                  patchSettings({
                    paste: { ...settings.paste, restoreClipboard: e.target.checked },
                  })
                }
              />
              Preserve &amp; restore prior clipboard after paste
            </label>
            <label className="block space-y-1">
              <span className="text-xs text-zinc-400">
                Restore settle delay (ms, 400–600 recommended)
              </span>
              <input
                type="number"
                min={100}
                max={2000}
                disabled={busy || !settings.paste.restoreClipboard}
                value={settings.paste.restoreDelayMs}
                onChange={(e) =>
                  patchSettings({
                    paste: {
                      ...settings.paste,
                      restoreDelayMs: Number(e.target.value) || 450,
                    },
                  })
                }
                className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
              />
            </label>
          </div>
        </div>
      </section>

      <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-3">
        <h2 className="text-sm font-semibold">Native HUD Pill Anchor</h2>
        <div className="grid grid-cols-1 sm:grid-cols-2 gap-4 text-sm">
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Screen Edge</span>
            <select
              disabled={busy}
              value={settings.hud.edge}
              onChange={(e) =>
                patchSettings({
                  hud: { ...settings.hud, edge: e.target.value as HudEdge },
                })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            >
              <option value="bottom">Bottom Center</option>
              <option value="left">Left Edge</option>
              <option value="right">Right Edge</option>
            </select>
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">
              Anchor offset ({Math.round((settings.hud.anchor ?? 0.5) * 100)}%)
            </span>
            <input
              type="range"
              min={0.1}
              max={0.9}
              step={0.05}
              disabled={busy}
              value={settings.hud.anchor ?? 0.5}
              onChange={(e) =>
                patchSettings({
                  hud: { ...settings.hud, anchor: Number(e.target.value) },
                })
              }
              className="w-full accent-zinc-200"
            />
          </label>
        </div>
      </section>
    </div>
  );
}
