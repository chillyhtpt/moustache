import { useCallback, useEffect, useState } from "react";
import {
  type AppRule_Serialize,
  type AppSettings_Serialize,
  type AudioDeviceInfo,
  type DictionaryEntry_Serialize,
  type DownloadProgressEvent,
  type HistoryItem_Serialize,
  type HudState,
  type LearnedCandidate,
  type ModelId,
  type ModelStatus,
  type PermissionOverview,
  type SnippetEntry,
  commands,
  events,
} from "./bindings";
import { AppRulesTab } from "./components/AppRulesTab";
import { DictionarySnippetsTab } from "./components/DictionarySnippetsTab";
import { HistoryTab } from "./components/HistoryTab";
import { ModelsTab } from "./components/ModelsTab";
import { OnboardingDictationTab } from "./components/OnboardingDictationTab";
import { ProvidersTab } from "./components/ProvidersTab";
import { formatError } from "./components/format";

type TabId = "dictation" | "models" | "providers" | "rules" | "dictionary" | "history";

const NAV_TABS: { id: TabId; label: string }[] = [
  { id: "dictation", label: "Dictation" },
  { id: "models", label: "Models" },
  { id: "providers", label: "Providers" },
  { id: "rules", label: "App Rules" },
  { id: "dictionary", label: "Dictionary" },
  { id: "history", label: "History" },
];

/**
 * Moustache v2 Phase 1 + Phase 2 Desktop Configuration Window.
 * Strictly adheres to Anti-Potemkin policy: exposes only backed features
 * (no unimplemented Phase 3 Meetings tab) and zero WebView HUD.
 */
export function App() {
  const [tab, setTab] = useState<TabId>("dictation");
  const [settings, setSettings] = useState<AppSettings_Serialize | null>(null);
  const [devices, setDevices] = useState<AudioDeviceInfo[]>([]);
  const [permissions, setPermissions] = useState<PermissionOverview | null>(null);
  const [hudState, setHudState] = useState<HudState>({ kind: "idle" });
  const [models, setModels] = useState<ModelStatus[]>([]);
  const [activeDownloads, setActiveDownloads] = useState<
    Partial<Record<ModelId, DownloadProgressEvent>>
  >({});
  const [rules, setRules] = useState<AppRule_Serialize[]>([]);
  const [dictionary, setDictionary] = useState<DictionaryEntry_Serialize[]>([]);
  const [candidates, setCandidates] = useState<LearnedCandidate[]>([]);
  const [snippets, setSnippets] = useState<SnippetEntry[]>([]);
  const [historyQuery, setHistoryQuery] = useState("");
  const [history, setHistory] = useState<HistoryItem_Serialize[]>([]);
  const [saving, setSaving] = useState(false);
  const [errorBanner, setErrorBanner] = useState<string | null>(null);
  const [diagnosticBanner, setDiagnosticBanner] = useState<string | null>(null);

  const loadAll = useCallback(async () => {
    try {
      const [s, d, p, h, m, r, dict, cand, snip, hist] = await Promise.all([
        commands.getSettings(),
        commands.listAudioDevices(),
        commands.getPermissions(),
        commands.getHudState(),
        commands.listModels(),
        commands.listAppRules(),
        commands.listDictionary(),
        commands.listLearnedCandidates(),
        commands.listSnippets(),
        commands.searchHistory("", 50),
      ]);
      setSettings(s);
      setDevices(d);
      setPermissions(p);
      setHudState(h);
      setModels(m);
      setRules(r);
      setDictionary(dict);
      setCandidates(cand);
      setSnippets(snip);
      setHistory(hist);
    } catch (err) {
      setErrorBanner(formatError(err));
    }
  }, []);

  useEffect(() => {
    void loadAll();
  }, [loadAll]);

  useEffect(() => {
    const cleanups: Promise<() => void>[] = [
      events.hudStateChangedEvent.listen((ev) => setHudState(ev.payload)),
      events.settingsUpdatedEvent.listen((ev) => setSettings(ev.payload)),
      events.transcriptCompletedEvent.listen((ev) => {
        setHistory((prev) => [ev.payload, ...prev].slice(0, 100));
        void commands.listLearnedCandidates().then(setCandidates);
      }),
      events.downloadProgressEvent.listen((ev) => {
        setActiveDownloads((prev) => ({
          ...prev,
          [ev.payload.modelId]: ev.payload,
        }));
      }),
      events.runtimeDiagnosticEvent.listen((ev) => {
        setDiagnosticBanner(`[${ev.payload.source}] ${ev.payload.message}`);
      }),
    ];
    return () => {
      for (const p of cleanups) {
        void p.then((unlisten) => unlisten());
      }
    };
  }, []);

  useEffect(() => {
    void commands
      .searchHistory(historyQuery, 50)
      .then(setHistory)
      .catch((err) => setErrorBanner(formatError(err)));
  }, [historyQuery]);

  const handleSaveSettings = async (next: AppSettings_Serialize) => {
    setSaving(true);
    setErrorBanner(null);
    try {
      const updated = await commands.updateSettings(next);
      setSettings(updated);
    } catch (err) {
      setErrorBanner(formatError(err));
    } finally {
      setSaving(false);
    }
  };

  const handleDownloadModel = async (id: ModelId) => {
    setErrorBanner(null);
    setActiveDownloads((prev) => ({
      ...prev,
      [id]: { modelId: id, artifact: "starting", downloadedBytes: 0, totalBytes: 0 },
    }));
    try {
      await commands.downloadModel(id);
      const updated = await commands.listModels();
      setModels(updated);
    } catch (err) {
      setErrorBanner(formatError(err));
    } finally {
      setActiveDownloads((prev) => {
        const copy = { ...prev };
        delete copy[id];
        return copy;
      });
    }
  };

  const handleCancelDownload = async (id: ModelId) => {
    await commands.cancelDownload(id);
    const updated = await commands.listModels();
    setModels(updated);
  };

  const handleDeleteModel = async (id: ModelId) => {
    await commands.deleteModel(id);
    const updated = await commands.listModels();
    setModels(updated);
  };

  return (
    <div className="min-h-screen flex bg-zinc-950 text-zinc-100">
      <aside className="w-56 border-r border-zinc-800 p-4 flex flex-col gap-1">
        <div className="px-2 pb-4 text-sm font-semibold tracking-tight text-zinc-200">
          Moustache v2
        </div>
        {NAV_TABS.map((item) => (
          <button
            key={item.id}
            type="button"
            onClick={() => setTab(item.id)}
            className={`px-3 py-2 rounded-md text-left text-sm transition-colors ${
              tab === item.id
                ? "bg-zinc-800 text-white font-medium"
                : "text-zinc-400 hover:text-zinc-200 hover:bg-zinc-900"
            }`}
          >
            {item.label}
          </button>
        ))}
      </aside>

      <main className="flex-1 p-8 max-w-4xl space-y-6">
        {errorBanner && (
          <div className="flex items-center justify-between rounded-md border border-red-800 bg-red-950/50 px-4 py-2 text-xs text-red-200">
            <span>{errorBanner}</span>
            <button
              type="button"
              onClick={() => setErrorBanner(null)}
              className="text-red-300 hover:text-white"
            >
              Dismiss
            </button>
          </div>
        )}
        {diagnosticBanner && (
          <div className="flex items-center justify-between rounded-md border border-amber-800/70 bg-amber-950/40 px-4 py-2 text-xs text-amber-200">
            <span>{diagnosticBanner}</span>
            <button
              type="button"
              onClick={() => setDiagnosticBanner(null)}
              className="text-amber-300 hover:text-white"
            >
              Dismiss
            </button>
          </div>
        )}

        {!settings ? (
          <div className="text-sm text-zinc-400">Loading workspace runtime...</div>
        ) : (
          <>
            {tab === "dictation" && (
              <OnboardingDictationTab
                settings={settings}
                devices={devices}
                permissions={permissions}
                hudState={hudState}
                models={models}
                onSaveSettings={handleSaveSettings}
                onOpenModels={() => setTab("models")}
                onQuickDownload={(id) => {
                  setTab("models");
                  void handleDownloadModel(id);
                }}
                busy={saving}
              />
            )}
            {tab === "models" && (
              <ModelsTab
                models={models}
                activeDownloads={activeDownloads}
                onDownload={(id) => void handleDownloadModel(id)}
                onCancel={(id) => void handleCancelDownload(id)}
                onDelete={(id) => void handleDeleteModel(id)}
              />
            )}
            {tab === "providers" && (
              <ProvidersTab
                settings={settings}
                onSaveSettings={handleSaveSettings}
                busy={saving}
              />
            )}
            {tab === "rules" && (
              <AppRulesTab rules={rules} onRulesChanged={setRules} />
            )}
            {tab === "dictionary" && (
              <DictionarySnippetsTab
                dictionary={dictionary}
                candidates={candidates}
                snippets={snippets}
                onDictionaryChanged={setDictionary}
                onCandidatesChanged={setCandidates}
                onSnippetsChanged={setSnippets}
                onRefreshDictionary={async () => {
                  setDictionary(await commands.listDictionary());
                }}
              />
            )}
            {tab === "history" && (
              <HistoryTab
                query={historyQuery}
                items={history}
                onQueryChange={setHistoryQuery}
              />
            )}
          </>
        )}
      </main>
    </div>
  );
}
