import { useState } from "react";
import {
  type AppRule_Serialize,
  type LlmPreset,
  type MatchKind,
  commands,
} from "../bindings";

interface AppRulesTabProps {
  rules: AppRule_Serialize[];
  onRulesChanged: (next: AppRule_Serialize[]) => void;
}

const EMPTY_FORM = {
  id: "",
  matchKind: "domain" as MatchKind,
  pattern: "",
  tone: "concise",
  cleanupLevel: "balanced",
  customPrompt: "",
  llmPresetOverride: "" as "" | LlmPreset,
  llmModelOverride: "",
  vocabularyBoostText: "",
  autoEnter: false,
  enabled: true,
  priority: 10,
};

export function AppRulesTab({ rules, onRulesChanged }: AppRulesTabProps) {
  const [form, setForm] = useState(EMPTY_FORM);

  const handleSave = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!form.pattern.trim()) return;
    const id = form.id.trim() || `${form.matchKind}:${form.pattern.trim().toLowerCase()}`;
    const updated = await commands.upsertAppRule({
      id,
      matchKind: form.matchKind,
      pattern: form.pattern.trim(),
      tone: form.tone.trim() || "neutral",
      cleanupLevel: form.cleanupLevel.trim() || "balanced",
      customPrompt: form.customPrompt.trim(),
      llmPresetOverride: form.llmPresetOverride || null,
      llmModelOverride: form.llmModelOverride.trim() || null,
      vocabularyBoost: form.vocabularyBoostText
        .split(",")
        .map((s) => s.trim())
        .filter(Boolean),
      autoEnter: form.autoEnter,
      enabled: form.enabled,
      priority: Number(form.priority) || 10,
    });
    onRulesChanged(updated);
    setForm(EMPTY_FORM);
  };

  const editRule = (rule: AppRule_Serialize) => {
    setForm({
      id: rule.id,
      matchKind: rule.matchKind,
      pattern: rule.pattern,
      tone: rule.tone,
      cleanupLevel: rule.cleanupLevel,
      customPrompt: rule.customPrompt,
      llmPresetOverride: rule.llmPresetOverride ?? "",
      llmModelOverride: rule.llmModelOverride ?? "",
      vocabularyBoostText: rule.vocabularyBoost.join(", "),
      autoEnter: rule.autoEnter,
      enabled: rule.enabled,
      priority: rule.priority,
    });
  };

  return (
    <div className="space-y-6">
      <header>
        <h1 className="text-xl font-semibold">App &amp; Domain Context Rules</h1>
        <p className="text-sm text-zinc-400">
          Resolution precedence: Browser Domain &gt; Executable / Bundle ID &gt; Window App Name.
        </p>
      </header>

      <form
        onSubmit={(e) => void handleSave(e)}
        className="rounded-lg border border-zinc-800 bg-zinc-900/60 p-4 space-y-4 text-sm"
      >
        <div className="grid grid-cols-1 sm:grid-cols-3 gap-3">
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Match Kind</span>
            <select
              value={form.matchKind}
              onChange={(e) => setForm({ ...form, matchKind: e.target.value as MatchKind })}
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
            >
              <option value="domain">Browser Domain</option>
              <option value="bundle_or_exe">Executable / Bundle ID</option>
              <option value="app_name">App Display Name</option>
            </select>
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Pattern (e.g. github.com, code.exe)</span>
            <input
              type="text"
              required
              value={form.pattern}
              onChange={(e) => setForm({ ...form, pattern: e.target.value })}
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
            />
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Priority (higher wins)</span>
            <input
              type="number"
              value={form.priority}
              onChange={(e) => setForm({ ...form, priority: Number(e.target.value) })}
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
            />
          </label>
        </div>

        <div className="grid grid-cols-1 sm:grid-cols-4 gap-3">
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Tone</span>
            <input
              type="text"
              value={form.tone}
              onChange={(e) => setForm({ ...form, tone: e.target.value })}
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
            />
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Cleanup Level</span>
            <input
              type="text"
              value={form.cleanupLevel}
              onChange={(e) => setForm({ ...form, cleanupLevel: e.target.value })}
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
            />
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">LLM Override (optional)</span>
            <select
              value={form.llmPresetOverride}
              onChange={(e) =>
                setForm({ ...form, llmPresetOverride: e.target.value as "" | LlmPreset })
              }
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
            >
              <option value="">Follow Global Mode</option>
              <option value="anthropic">Anthropic</option>
              <option value="open_router">OpenRouter</option>
              <option value="ollama">Local Ollama</option>
            </select>
          </label>
          <label className="space-y-1">
            <span className="text-xs text-zinc-400">Override Model ID</span>
            <input
              type="text"
              placeholder="optional"
              value={form.llmModelOverride}
              onChange={(e) => setForm({ ...form, llmModelOverride: e.target.value })}
              className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
            />
          </label>
        </div>

        <label className="block space-y-1">
          <span className="text-xs text-zinc-400">Extra Boost Terms (comma separated)</span>
          <input
            type="text"
            placeholder="e.g. Supabase, WebRTC, Tauri"
            value={form.vocabularyBoostText}
            onChange={(e) => setForm({ ...form, vocabularyBoostText: e.target.value })}
            className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
          />
        </label>

        <label className="block space-y-1">
          <span className="text-xs text-zinc-400">Custom System Instructions</span>
          <textarea
            rows={2}
            value={form.customPrompt}
            onChange={(e) => setForm({ ...form, customPrompt: e.target.value })}
            className="w-full rounded-md border border-zinc-700 bg-zinc-950 px-3 py-1.5"
          />
        </label>

        <div className="flex flex-wrap items-center justify-between gap-3">
          <div className="flex items-center gap-4 text-xs text-zinc-300">
            <label className="flex items-center gap-1.5">
              <input
                type="checkbox"
                checked={form.enabled}
                onChange={(e) => setForm({ ...form, enabled: e.target.checked })}
              />
              Enabled
            </label>
            <label className="flex items-center gap-1.5">
              <input
                type="checkbox"
                checked={form.autoEnter}
                onChange={(e) => setForm({ ...form, autoEnter: e.target.checked })}
              />
              Auto-Enter after paste
            </label>
          </div>
          <div className="flex gap-2">
            {form.id && (
              <button
                type="button"
                onClick={() => setForm(EMPTY_FORM)}
                className="px-3 py-1.5 rounded-md border border-zinc-700 text-xs"
              >
                Cancel Edit
              </button>
            )}
            <button
              type="submit"
              className="px-3 py-1.5 rounded-md bg-zinc-100 text-zinc-950 text-xs font-medium hover:bg-white"
            >
              {form.id ? "Update Rule" : "Add Rule"}
            </button>
          </div>
        </div>
      </form>

      <div className="space-y-2">
        {rules.length === 0 ? (
          <p className="text-xs text-zinc-500">No custom rules yet.</p>
        ) : (
          rules.map((rule) => (
            <div
              key={rule.id}
              className="rounded-lg border border-zinc-800 bg-zinc-900/50 px-4 py-3 flex items-center justify-between gap-3"
            >
              <div className="space-y-0.5">
                <div className="text-sm font-medium">
                  <span className="text-zinc-400 mr-2">[{rule.matchKind}]</span>
                  {rule.pattern}
                  {!rule.enabled && (
                    <span className="ml-2 text-xs text-zinc-500">(disabled)</span>
                  )}
                </div>
                <div className="text-xs text-zinc-400">
                  tone: {rule.tone} • cleanup: {rule.cleanupLevel} • priority: {rule.priority}
                  {rule.llmPresetOverride ? ` • override: ${rule.llmPresetOverride}` : ""}
                </div>
              </div>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={() => editRule(rule)}
                  className="px-2.5 py-1 rounded border border-zinc-700 text-xs hover:border-zinc-500"
                >
                  Edit
                </button>
                <button
                  type="button"
                  onClick={() => void commands.deleteAppRule(rule.id).then(onRulesChanged)}
                  className="px-2.5 py-1 rounded border border-zinc-700 text-xs text-red-300 hover:border-red-700"
                >
                  Delete
                </button>
              </div>
            </div>
          ))
        )}
      </div>
    </div>
  );
}
