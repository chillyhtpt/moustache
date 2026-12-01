import { useEffect, useState } from "react";
import { type AppSettings_Serialize, type LlmPreset, commands } from "../bindings";
import { formatError } from "./format";

interface ProvidersTabProps {
  settings: AppSettings_Serialize;
  onSaveSettings: (next: AppSettings_Serialize) => Promise<void>;
  busy: boolean;
}

const PRESET_OPTIONS: { value: LlmPreset; label: string; defaultModel: string }[] = [
  { value: "anthropic", label: "Anthropic (Native Messages API)", defaultModel: "claude-sonnet-4-5" },
  { value: "open_router", label: "OpenRouter (OpenAI-Compatible)", defaultModel: "anthropic/claude-sonnet-4.5" },
  { value: "ollama", label: "Local Ollama (No Key Required)", defaultModel: "qwen3:8b" },
];

export function ProvidersTab({ settings, onSaveSettings, busy }: ProvidersTabProps) {
  const [hasKeys, setHasKeys] = useState<Partial<Record<LlmPreset, boolean>>>({});
  const [keyInput, setKeyInput] = useState("");
  const [keyPreset, setKeyPreset] = useState<LlmPreset>(settings.llm.preset);
  const [testOutput, setTestOutput] = useState<string | null>(null);
  const [testing, setTesting] = useState(false);

  const refreshKeyStatus = async () => {
    const entries = await Promise.all(
      PRESET_OPTIONS.map(async (p) => [p.value, await commands.hasProviderApiKey(p.value)] as const),
    );
    setHasKeys(Object.fromEntries(entries));
  };

  useEffect(() => {
    void refreshKeyStatus();
  }, []);

  const saveApiKey = async () => {
    if (!keyInput.trim()) return;
    await commands.setProviderApiKey(keyPreset, keyInput.trim());
    setKeyInput("");
    await refreshKeyStatus();
    setTestOutput(`Saved ${keyPreset} key into OS Credential Vault / Keychain.`);
  };

  const runTest = async () => {
    setTesting(true);
    setTestOutput(null);
    try {
      const effectivePreset: LlmPreset = settings.llm.useAnthropicForAll
        ? "anthropic"
        : settings.llm.preset;
      const reply = await commands.testLlmProvider(
        effectivePreset,
        settings.llm.model,
        settings.llm.baseUrl ?? null,
      );
      setTestOutput(`OK (${effectivePreset}): ${reply}`);
    } catch (err) {
      setTestOutput(`Error: ${formatError(err)}`);
    } finally {
      setTesting(false);
    }
  };

  return (
    <div className="space-y-6">
      <header>
        <h1 className="text-xl font-semibold">BYOK LLM &amp; Keychain Vault</h1>
        <p className="text-sm text-zinc-400">
          API secrets stay strictly in OS Keychain / Windows Credential Manager, never plaintext SQLite.
        </p>
      </header>

      <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-4">
        <label className="flex items-start gap-3 cursor-pointer">
          <input
            type="checkbox"
            disabled={busy}
            checked={settings.llm.useAnthropicForAll}
            onChange={(e) =>
              void onSaveSettings({
                ...settings,
                llm: {
                  ...settings.llm,
                  useAnthropicForAll: e.target.checked,
                  preset: e.target.checked ? "anthropic" : settings.llm.preset,
                },
              })
            }
            className="mt-1"
          />
          <div>
            <div className="text-sm font-medium text-zinc-100">Use Anthropic for All</div>
            <p className="text-xs text-zinc-400">
              One-switch global routing: use your Anthropic key &amp; model across cleanup, disambiguation, and app rules unless a rule defines an explicit override.
            </p>
          </div>
        </label>

        <div className="grid grid-cols-1 sm:grid-cols-3 gap-4 text-sm">
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Default Provider Preset</span>
            <select
              disabled={busy || settings.llm.useAnthropicForAll}
              value={settings.llm.useAnthropicForAll ? "anthropic" : settings.llm.preset}
              onChange={(e) => {
                const preset = e.target.value as LlmPreset;
                const found = PRESET_OPTIONS.find((p) => p.value === preset);
                void onSaveSettings({
                  ...settings,
                  llm: {
                    ...settings.llm,
                    preset,
                    model: found?.defaultModel ?? settings.llm.model,
                  },
                });
              }}
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            >
              {PRESET_OPTIONS.map((p) => (
                <option key={p.value} value={p.value}>
                  {p.label}
                </option>
              ))}
            </select>
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Model ID</span>
            <input
              type="text"
              disabled={busy}
              value={settings.llm.model}
              onChange={(e) =>
                void onSaveSettings({
                  ...settings,
                  llm: { ...settings.llm, model: e.target.value },
                })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            />
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Base URL (optional / Ollama)</span>
            <input
              type="text"
              placeholder="http://127.0.0.1:11434"
              disabled={busy}
              value={settings.llm.baseUrl ?? ""}
              onChange={(e) =>
                void onSaveSettings({
                  ...settings,
                  llm: { ...settings.llm, baseUrl: e.target.value.trim() || null },
                })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
            />
          </label>
        </div>

        <div className="flex items-center gap-3">
          <button
            type="button"
            disabled={testing}
            onClick={() => void runTest()}
            className="px-3 py-1.5 rounded-md bg-zinc-100 text-zinc-950 text-xs font-medium hover:bg-white disabled:opacity-50"
          >
            {testing ? "Testing..." : "Test Connection"}
          </button>
          {testOutput && <span className="text-xs text-zinc-300">{testOutput}</span>}
        </div>
      </section>

      <section className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-3">
        <h2 className="text-sm font-semibold">Credential Vault Status</h2>
        <div className="flex flex-wrap gap-3 text-xs">
          {PRESET_OPTIONS.map((p) => (
            <span
              key={p.value}
              className={`px-2.5 py-1 rounded border ${
                hasKeys[p.value]
                  ? "border-emerald-800 bg-emerald-950 text-emerald-300"
                  : "border-zinc-800 bg-zinc-950 text-zinc-400"
              }`}
            >
              {p.value}: {hasKeys[p.value] ? "Stored in Keychain" : "Not set"}
            </span>
          ))}
        </div>

        <div className="flex flex-wrap gap-2 pt-2">
          <select
            value={keyPreset}
            onChange={(e) => setKeyPreset(e.target.value as LlmPreset)}
            className="rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
          >
            <option value="anthropic">Anthropic</option>
            <option value="open_router">OpenRouter</option>
            <option value="ollama">Ollama (optional bearer)</option>
          </select>
          <input
            type="password"
            placeholder="Paste API key to save in OS Keychain..."
            value={keyInput}
            onChange={(e) => setKeyInput(e.target.value)}
            className="flex-1 min-w-56 rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5 text-sm"
          />
          <button
            type="button"
            onClick={() => void saveApiKey()}
            className="px-3 py-1.5 rounded-md bg-zinc-800 text-zinc-100 text-xs font-medium hover:bg-zinc-700"
          >
            Save to Vault
          </button>
        </div>
      </section>
    </div>
  );
}
