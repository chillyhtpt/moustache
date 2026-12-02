import { useCallback, useEffect, useRef, useState } from "react";
import { type SpeakerProfile, commands, events } from "../bindings";
import { formatError } from "../lib/format";
import { useApp } from "../lib/state";
import { Icon, Modal, ProgressBar } from "./ui";

const ENROLL_SECONDS = 15;
const MIN_READY_SECONDS = 3.5;
const METER_BARS = 24;

export function VoiceEnrollModal({
  title = "Enroll your voice",
  initialName = "You",
  isSelf = true,
  profileId = null,
  onClose,
  onSaved,
}: {
  title?: string;
  initialName?: string;
  isSelf?: boolean;
  profileId?: number | null;
  onClose: () => void;
  onSaved: (profiles: SpeakerProfile[]) => void;
}) {
  const { settings, toast } = useApp();
  const [name, setName] = useState(initialName);
  const [recording, setRecording] = useState(false);
  const [levels, setLevels] = useState<number[]>(() => Array(METER_BARS).fill(0));
  const [elapsed, setElapsed] = useState(0);
  const [saving, setSaving] = useState(false);
  const activeRef = useRef(false);

  const stopWithoutSaving = useCallback(() => {
    if (!activeRef.current) return;
    activeRef.current = false;
    setRecording(false);
    void commands.stopMicTest();
  }, []);

  useEffect(() => () => stopWithoutSaving(), [stopWithoutSaving]);

  useEffect(() => {
    if (!recording) {
      setLevels(Array(METER_BARS).fill(0));
      return;
    }
    let alive = true;
    const un = events.micLevelEvent.listen((ev) => {
      if (!alive) return;
      const lvl = Math.min(1, Math.max(0, ev.payload ?? 0));
      setLevels((prev) => [...prev.slice(1), lvl]);
    });
    return () => {
      alive = false;
      void un.then((f) => f());
    };
  }, [recording]);

  const finishCapture = useCallback(async () => {
    if (!activeRef.current || saving) return;
    activeRef.current = false;
    setRecording(false);
    setSaving(true);
    try {
      const cleanName = name.trim() || "You";
      const profiles = await commands.finishVoiceSampleCapture(cleanName, isSelf, profileId);
      toast(`Saved voice sample for ${cleanName}.`);
      onSaved(profiles);
      onClose();
    } catch (e) {
      toast(formatError(e));
      setSaving(false);
    }
  }, [isSelf, name, onClose, onSaved, profileId, saving, toast]);

  useEffect(() => {
    if (!recording) return;
    const started = performance.now();
    const id = window.setInterval(() => {
      const s = (performance.now() - started) / 1000;
      setElapsed(s);
      if (s >= ENROLL_SECONDS) {
        window.clearInterval(id);
        void finishCapture();
      }
    }, 100);
    return () => window.clearInterval(id);
  }, [finishCapture, recording]);

  const startCapture = async () => {
    setElapsed(0);
    try {
      await commands.startMicTest(settings.selectedInputDevice);
      activeRef.current = true;
      setRecording(true);
    } catch (e) {
      toast(formatError(e));
    }
  };

  return (
    <Modal
      title={title}
      onClose={() => {
        stopWithoutSaving();
        onClose();
      }}
    >
      <div className="stack">
        {profileId === null && (
          <div>
            <label className="label" htmlFor="enroll-voice-name">
              Speaker name
            </label>
            <input
              id="enroll-voice-name"
              className="input"
              value={name}
              disabled={recording || saving}
              onChange={(e) => setName(e.target.value)}
              placeholder="Your name or teammate's name"
            />
          </div>
        )}

        <div className="card" style={{ padding: "12px 14px", background: "var(--surface-2, rgba(255,255,255,0.03))" }}>
          <div className="small muted" style={{ marginBottom: 6 }}>
            Read naturally for 10–15 seconds so Moustache learns your voice:
          </div>
          <div style={{ lineHeight: 1.5 }}>
            "Hi everyone, this is {name.trim() || "me"}. Today I am walking through our roadmap, sharing updates, and noting the key next steps for the team."
          </div>
        </div>

        <div className="meter live" aria-label="Microphone level">
          {levels.map((l, i) => (
            // biome-ignore lint: fixed bar indices
            <span key={i} style={{ height: `${Math.max(8, l * 100)}%` }} />
          ))}
        </div>
        <div>
          <div className="row-between small muted" style={{ marginBottom: 4 }}>
            <span>{saving ? "Extracting voiceprint…" : recording ? "Listening…" : "Ready"}</span>
            <span>
              {Math.min(elapsed, ENROLL_SECONDS).toFixed(1)}s / {ENROLL_SECONDS}s
            </span>
          </div>
          <ProgressBar value={Math.min(1, elapsed / ENROLL_SECONDS)} />
        </div>

        <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
          <button
            type="button"
            className="btn btn-ghost"
            disabled={saving}
            onClick={() => {
              stopWithoutSaving();
              onClose();
            }}
          >
            Cancel
          </button>
          {!recording ? (
            <button
              type="button"
              className="btn btn-primary"
              disabled={saving}
              onClick={() => void startCapture()}
            >
              <Icon name="mic" size={16} />
              Start 15s Recording
            </button>
          ) : (
            <button
              type="button"
              className="btn btn-primary"
              disabled={saving || elapsed < MIN_READY_SECONDS}
              onClick={() => void finishCapture()}
            >
              {saving ? "Saving…" : elapsed < MIN_READY_SECONDS ? "Keep speaking…" : "Save Voiceprint"}
            </button>
          )}
        </div>
      </div>
    </Modal>
  );
}
