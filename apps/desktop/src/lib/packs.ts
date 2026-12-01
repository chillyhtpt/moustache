import type { LocalLlmTier, ModelId, ModelStatus, TriggerKey } from "../bindings";

export const CORE_VOICE_PACK: ModelId[] = [
  "silero-vad-v6",
  "smart-turn-v3-2",
  "parakeet-tdt-v3-int8",
];
export const EXTRA_LANGUAGES_PACK: ModelId[] = ["whisper-large-v3-turbo-int8"];
/** 3D-Speaker CAM++ voiceprints + Pyannote Segmentation 3.0 (meetings only). */
export const MEETING_PACK: ModelId[] = ["camp-plus-speaker-id", "pyannote-segmentation3-int8"];

export const LOCAL_AI_TIERS: {
  tier: LocalLlmTier;
  id: ModelId;
  name: string;
  model: string;
  blurb: string;
}[] = [
  {
    tier: "fast",
    id: "local-llm-fast",
    name: "Fast",
    model: "Qwen3.5 0.8B",
    blurb: "Recommended. Quickest results, also on laptops with 8 GB of memory.",
  },
  {
    tier: "balanced",
    id: "local-llm-balanced",
    name: "Balanced",
    model: "Qwen3.5 2B",
    blurb: "Better wording in English, Dutch, Chinese and Portuguese. Slower without a graphics card.",
  },
  {
    tier: "deep",
    id: "local-llm-deep",
    name: "Gemma 4 E2B",
    model: "Gemma 4 E2B",
    blurb: "Highest quality. Needs about 4 GB of free memory.",
  },
];

export function tierModelId(tier: LocalLlmTier): ModelId {
  return LOCAL_AI_TIERS.find((t) => t.tier === tier)?.id ?? "local-llm-fast";
}

export function packStatus(models: ModelStatus[], ids: ModelId[]) {
  const list = models.filter((m) => ids.includes(m.id));
  const total = list.reduce((s, m) => s + (m.totalBytes ?? 0), 0);
  const downloaded = list.reduce((s, m) => s + (m.downloadedBytes ?? 0), 0);
  const installed = list.length === ids.length && list.every((m) => m.installed);
  return { installed, total, downloaded };
}

export const TRIGGER_KEYS: { key: TriggerKey; label: string; note: string }[] = [
  { key: "caps_lock", label: "Caps Lock", note: "Recommended. Shift + Caps Lock still types capitals." },
  { key: "right_ctrl", label: "Right Ctrl", note: "Good if you use Caps Lock often." },
  { key: "scroll_lock", label: "Scroll Lock", note: "Rarely used by other apps." },
  { key: "insert", label: "Insert", note: "Handy on full-size keyboards." },
];

export function triggerLabel(key: TriggerKey | undefined): string {
  return TRIGGER_KEYS.find((k) => k.key === key)?.label ?? "Caps Lock";
}

export const LANGUAGES: { code: string | null; label: string }[] = [
  { code: null, label: "Detect automatically (25 European languages)" },
  { code: "en", label: "English" },
  { code: "nl", label: "Dutch (Nederlands)" },
  { code: "pt", label: "Portuguese (Portugues)" },
  { code: "de", label: "German (Deutsch)" },
  { code: "fr", label: "French (Francais)" },
  { code: "es", label: "Spanish (Espanol)" },
  { code: "it", label: "Italian (Italiano)" },
  { code: "pl", label: "Polish (Polski)" },
  { code: "zh", label: "Chinese (needs Extra Languages Pack)" },
  { code: "ja", label: "Japanese (needs Extra Languages Pack)" },
  { code: "ko", label: "Korean (needs Extra Languages Pack)" },
  { code: "ar", label: "Arabic (needs Extra Languages Pack)" },
  { code: "hi", label: "Hindi (needs Extra Languages Pack)" },
  { code: "tr", label: "Turkish (needs Extra Languages Pack)" },
];
