import { useEffect, useRef, useState } from "react";
import type { PolishStyle, TriggerKey } from "../bindings";
import { formatBytes } from "../lib/format";
import { CORE_VOICE_PACK, TRIGGER_KEYS, packStatus, tierModelId, triggerLabel } from "../lib/packs";
import { useApp } from "../lib/state";
import { DownloadLine, Icon, MacPermissionsCard, MicMeter, Toggle } from "./ui";

const STEPS = 4;

export function SetupWizard({ onFinish }: { onFinish: () => void }) {
  const [step, setStep] = useState(0);
  return (
    <div className="wizard">
      <div className="wizard-inner">
        <div className="wizard-steps" aria-label={`Step ${step + 1} of ${STEPS}`}>
          {Array.from({ length: STEPS }, (_, i) => (
            // biome-ignore lint: fixed step list
            <span key={i} className={i <= step ? "done" : ""} />
          ))}
        </div>
        {step === 0 && <WelcomeStep onNext={() => setStep(1)} />}
        {step === 1 && <MicStep onBack={() => setStep(0)} onNext={() => setStep(2)} />}
        {step === 2 && <ShortcutStep onBack={() => setStep(1)} onNext={() => setStep(3)} />}
        {step === 3 && <StyleStep onBack={() => setStep(2)} onFinish={onFinish} />}
      </div>
    </div>
  );
}

function Nav({
  onBack,
  onNext,
  nextLabel = "Continue",
  nextDisabled,
  skip,
}: {
  onBack?: () => void;
  onNext: () => void;
  nextLabel?: string;
  nextDisabled?: boolean;
  skip?: boolean;
}) {
  return (
    <div className="row-between" style={{ marginTop: 28 }}>
      {onBack ? (
        <button type="button" className="btn btn-ghost" onClick={onBack}>
          Back
        </button>
      ) : (
        <span />
      )}
      <div className="row">
        {skip && (
          <button type="button" className="btn btn-ghost" onClick={onNext}>
            Skip for now
          </button>
        )}
        <button type="button" className="btn btn-primary btn-lg" onClick={onNext} disabled={nextDisabled}>
          {nextLabel}
        </button>
      </div>
    </div>
  );
}

function WelcomeStep({ onNext }: { onNext: () => void }) {
  const { models, downloadPack, packProgress, settings, saveSettings } = useApp();
  const [withAi, setWithAi] = useState(true);
  const [started, setStarted] = useState(false);
  const aiId = tierModelId("fast");
  const core = packStatus(models, CORE_VOICE_PACK);
  const ai = packStatus(models, [aiId]);
  const ids = withAi && !ai.installed ? [...CORE_VOICE_PACK, aiId] : CORE_VOICE_PACK;
  const progress = packProgress(ids);
  const downloading = progress !== null;

  const start = async () => {
    setStarted(true);
    if (withAi) {
      await saveSettings({ llm: { ...settings.llm, preset: "local", localTier: "fast" } });
    }
    await downloadPack(ids);
  };

  return (
    <div>
      <div className="brand-mark" style={{ width: 64, height: 64, borderRadius: 16 }}>
        <img src="/moustache-mark.svg" alt="" style={{ width: 50, height: 50 }} />
      </div>
      <h1 className="wizard-title">Welcome to Moustache</h1>
      <p className="page-sub">
        Hold one key, talk, and your words appear in any app. Everything runs on this computer.
      </p>

      <div className="card stack" style={{ marginTop: 24 }}>
        <div className="row-between">
          <div>
            <h3 className="card-title">Voice Engine</h3>
            <p className="card-sub">Speech recognition for 25 languages. {formatBytes(core.total)}.</p>
          </div>
          {core.installed && <span className="pill pill-success">Installed</span>}
        </div>
        <div className="row-between">
          <div>
            <h3 className="card-title">Built-In Local AI Polish</h3>
            <p className="card-sub">
              Qwen3.5 0.8B, {formatBytes(ai.total)}. Fixes punctuation and filler words in English, Dutch, Chinese and
              Portuguese.
            </p>
          </div>
          {ai.installed ? (
            <span className="pill pill-success">Installed</span>
          ) : (
            <Toggle on={withAi} onChange={setWithAi} label="Also download Built-In Local AI Polish" />
          )}
        </div>
        {downloading && progress && <DownloadLine progress={progress} />}
        {!core.installed && !downloading && (
          <button type="button" className="btn btn-primary btn-lg" onClick={start}>
            <Icon name="download" />
            {started ? "Try download again" : "Download Voice Engine"}
          </button>
        )}
      </div>
      <Nav
        onNext={onNext}
        nextDisabled={!core.installed}
        nextLabel={core.installed && downloading ? "Continue (AI keeps downloading)" : "Continue"}
      />
    </div>
  );
}

function MicStep({ onBack, onNext }: { onBack: () => void; onNext: () => void }) {
  const { settings, saveSettings, devices, info } = useApp();
  const [heard, setHeard] = useState(false);
  return (
    <div>
      <span className="pill">Step 2 of 4</span>
      <h1 className="wizard-title">Check your microphone</h1>
      <p className="page-sub">Say a few words so Moustache can hear you.</p>
      <div className="stack" style={{ marginTop: 24 }}>
        <div className="card stack">
          <select
            className="select"
            value={settings.selectedInputDevice ?? ""}
            onChange={(e) => {
              setHeard(false);
              void saveSettings({ selectedInputDevice: e.target.value || null });
            }}
            aria-label="Microphone"
          >
            <option value="">{info?.isWindows ? "Windows default microphone" : "System default microphone"}</option>
            {devices.map((d) => (
              <option key={d.id} value={d.id}>
                {d.name}
              </option>
            ))}
          </select>
          <MicMeter deviceId={settings.selectedInputDevice} onHeard={() => setHeard(true)} />
        </div>
        <MacPermissionsCard />
      </div>
      <Nav onBack={onBack} onNext={onNext} nextDisabled={!heard} skip={!heard} />
    </div>
  );
}

function ShortcutStep({ onBack, onNext }: { onBack: () => void; onNext: () => void }) {
  const { settings, saveSettings, lastTranscript } = useApp();
  const [holdDone, setHoldDone] = useState(false);
  const [handsFreeDone, setHandsFreeDone] = useState(false);
  const [text, setText] = useState("");
  const seen = useRef(lastTranscript?.id ?? null);
  const boxRef = useRef<HTMLTextAreaElement>(null);
  const key = triggerLabel(settings.triggerKey);

  useEffect(() => {
    boxRef.current?.focus();
  }, []);

  useEffect(() => {
    if (!lastTranscript || lastTranscript.id === seen.current) return;
    seen.current = lastTranscript.id;
    if (lastTranscript.mode === "push_to_talk") setHoldDone(true);
    if (lastTranscript.mode === "hands_free") setHandsFreeDone(true);
    // Moustache pastes into this box like into any other app. When the paste does not
    // arrive (for example because the box did not have focus), show the words anyway.
    const words = lastTranscript.finalText.trim();
    if (!words) return;
    const t = window.setTimeout(() => {
      setText((current) => (current.includes(words) ? current : `${current}${current && !current.endsWith(" ") ? " " : ""}${words}`));
      boxRef.current?.focus();
    }, 400);
    return () => window.clearTimeout(t);
  }, [lastTranscript]);

  return (
    <div>
      <span className="pill">Step 3 of 4</span>
      <h1 className="wizard-title">Try your dictation key</h1>
      <p className="page-sub">Your words appear in the box below. Try both ways of talking.</p>
      <div className="stack" style={{ marginTop: 24 }}>
        <div className={`check ${holdDone ? "done" : ""}`}>
          <span className="check-icon">{holdDone && <Icon name="check" size={14} />}</span>
          <div>
            Hold <kbd>{key}</kbd>, say a short sentence, then let go.
          </div>
        </div>
        <div className={`check ${handsFreeDone ? "done" : ""}`}>
          <span className="check-icon">{handsFreeDone && <Icon name="check" size={14} />}</span>
          <div>
            Double-tap <kbd>{key}</kbd> to talk hands-free. Stop talking, or tap once, to finish.
          </div>
        </div>
        <textarea
          ref={boxRef}
          className="textarea"
          placeholder="Your words appear here."
          aria-label="Test box"
          value={text}
          onChange={(e) => setText(e.target.value)}
        />
        <div className="row">
          <label className="small muted" htmlFor="wiz-key">
            Prefer a different key?
          </label>
          <select
            id="wiz-key"
            className="select"
            style={{ width: 200 }}
            value={settings.triggerKey}
            onChange={(e) => {
              void saveSettings({ triggerKey: e.target.value as TriggerKey });
              boxRef.current?.focus();
            }}
          >
            {TRIGGER_KEYS.map((k) => (
              <option key={k.key} value={k.key}>
                {k.label}
              </option>
            ))}
          </select>
        </div>
        <p className="hint">The new key works right away. You do not need to restart Moustache.</p>
      </div>
      <Nav onBack={onBack} onNext={onNext} nextDisabled={!holdDone} skip={!holdDone} />
    </div>
  );
}

const DEFAULT_STYLES: { id: PolishStyle; title: string; example: string }[] = [
  { id: "natural", title: "Natural", example: "Hey, can you check the build before lunch?" },
  { id: "formal", title: "Formal", example: "Hello, could you please check the build before lunch?" },
  { id: "casual", title: "Casual", example: "hey, can you check the build before lunch?" },
  { id: "concise", title: "Concise", example: "Can you check the build before lunch?" },
];

function StyleStep({ onBack, onFinish }: { onBack: () => void; onFinish: () => void }) {
  const { settings, saveSettings } = useApp();
  const [choice, setChoice] = useState<PolishStyle>(settings.styles.other);
  return (
    <div>
      <span className="pill">Step 4 of 4</span>
      <h1 className="wizard-title">Pick your default style</h1>
      <p className="page-sub">You can change this per app later on the Style page.</p>
      <div className="stack" style={{ marginTop: 24 }}>
        {DEFAULT_STYLES.map((s) => (
          <button
            key={s.id}
            type="button"
            className={`choice ${choice === s.id ? "on" : ""}`}
            onClick={() => setChoice(s.id)}
          >
            <span className="radio" />
            <span>
              <strong>{s.title}</strong>
              <span className="small muted" style={{ display: "block", marginTop: 2 }}>
                {s.example}
              </span>
            </span>
          </button>
        ))}
      </div>
      <Nav
        onBack={onBack}
        nextLabel="Start using Moustache"
        onNext={async () => {
          await saveSettings({
            styles: { ...settings.styles, notesDocs: choice, other: choice, code: choice },
          });
          onFinish();
        }}
      />
    </div>
  );
}
