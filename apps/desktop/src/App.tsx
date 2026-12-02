import { useCallback, useEffect, useState } from "react";
import { type AppSettings_Serialize, commands } from "./bindings";
import { DictionaryPage } from "./components/DictionaryPage";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { HomePage } from "./components/HomePage";
import { ImportModal, pickRecording, useFileDrop } from "./components/ImportRecording";
import { MeetingsPage } from "./components/MeetingsPage";
import { SettingsPage, type SettingsSection } from "./components/SettingsPage";
import { SetupWizard } from "./components/SetupWizard";
import { SnippetsPage } from "./components/SnippetsPage";
import { StylePage } from "./components/StylePage";
import { Icon } from "./components/ui";
import { formatError } from "./lib/format";
import { AppProvider, useApp } from "./lib/state";

export type View = "home" | "meetings" | "dictionary" | "snippets" | "style" | "settings";

export function App() {
  const [initial, setInitial] = useState<AppSettings_Serialize | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    commands
      .getSettings()
      .then(setInitial)
      .catch((e) => setError(formatError(e)));
  }, []);

  if (error) {
    return (
      <div className="page">
        <div className="banner error">Moustache could not start: {error}</div>
      </div>
    );
  }
  if (!initial) return null;
  return (
    <AppProvider initial={initial}>
      <Shell />
    </AppProvider>
  );
}

function Shell() {
  const { settings, saveSettings } = useApp();
  const [view, setView] = useState<View>("home");
  const [section, setSection] = useState<SettingsSection>("general");
  const [wizard, setWizard] = useState(!settings.onboardingCompleted);
  const [importPath, setImportPath] = useState<string | null>(null);
  const [dropHover, setDropHover] = useState(false);
  const openImport = useCallback((path: string) => {
    setImportPath(path);
    setView("meetings");
  }, []);
  const chooseImport = useCallback(async () => {
    const p = await pickRecording();
    if (p) openImport(p);
  }, [openImport]);
  useFileDrop(openImport, setDropHover);

  if (wizard) {
    return (
      <SetupWizard
        onFinish={async () => {
          await saveSettings({ onboardingCompleted: true });
          setWizard(false);
          setView("home");
        }}
      />
    );
  }

  const openSettings = (s: SettingsSection) => {
    setSection(s);
    setView("settings");
  };

  return (
    <div className="shell">
      <Sidebar
        view={view}
        onNavigate={setView}
        onOpenSettings={openSettings}
        onRunWizard={() => setWizard(true)}
      />
      <main className="main">
        {view === "home" && <HomePage onOpenSettings={openSettings} onImport={chooseImport} />}
        {view === "meetings" && (
          <ErrorBoundary scope="Meetings">
            <MeetingsPage onOpenSettings={openSettings} onImport={chooseImport} />
          </ErrorBoundary>
        )}
        {view === "dictionary" && <DictionaryPage />}
        {view === "snippets" && <SnippetsPage />}
        {view === "style" && <StylePage />}
        {view === "settings" && (
          <SettingsPage
            section={section}
            onSection={setSection}
            onRunWizard={() => setWizard(true)}
          />
        )}
      </main>
      {importPath && (
        <ImportModal
          path={importPath}
          onClose={() => setImportPath(null)}
          onStarted={() => setView("meetings")}
          onOpenSettings={(s) => {
            setImportPath(null);
            openSettings(s);
          }}
        />
      )}
      {dropHover && !wizard && (
        <div className="drop-overlay">
          <div>
            <Icon name="download" size={28} />
            <div style={{ fontWeight: 700, marginTop: 8 }}>Drop to import the recording</div>
            <div className="small muted">Audio or video: MP3, M4A, WAV, MP4, WebM, MKV, MOV and more</div>
          </div>
        </div>
      )}
    </div>
  );
}

const NAV: { id: View; label: string; icon: "home" | "people" | "book" | "snippet" | "style" }[] = [
  { id: "home", label: "Home", icon: "home" },
  { id: "meetings", label: "Meetings", icon: "people" },
  { id: "dictionary", label: "Dictionary", icon: "book" },
  { id: "snippets", label: "Snippets", icon: "snippet" },
  { id: "style", label: "Style", icon: "style" },
];

function Sidebar({
  view,
  onNavigate,
  onOpenSettings,
  onRunWizard,
}: {
  view: View;
  onNavigate: (v: View) => void;
  onOpenSettings: (s: SettingsSection) => void;
  onRunWizard: () => void;
}) {
  const { hud, coreReady, update, models } = useApp();
  const listening = hud.kind === "recording";
  const working = hud.kind === "processing";
  let status = { cls: "ready", label: "Ready" };
  if (models.length > 0 && !coreReady) status = { cls: "setup", label: "Setup needed" };
  if (working) status = { cls: "listening", label: "Writing..." };
  if (listening) status = { cls: "listening", label: "Listening" };

  return (
    <nav className="sidebar" aria-label="Main">
      <div className="brand">
        <div className="brand-mark">
          <img src="/moustache-mark.svg" alt="" />
        </div>
        <div>
          <div className="brand-name">Moustache</div>
          <span className={`status-dot ${status.cls}`}>{status.label}</span>
        </div>
      </div>
      {NAV.map((n) => (
        <button
          key={n.id}
          type="button"
          className={`nav-item ${view === n.id ? "active" : ""}`}
          onClick={() => onNavigate(n.id)}
        >
          <Icon name={n.icon} />
          {n.label}
        </button>
      ))}
      <div className="nav-spacer" />
      {update && (
        <button type="button" className="update-pill" onClick={() => onOpenSettings("updates")}>
          <Icon name="arrow-up" size={15} />
          Update available: {update.version}
        </button>
      )}
      <button
        type="button"
        className={`nav-item ${view === "settings" ? "active" : ""}`}
        onClick={() => onOpenSettings("general")}
      >
        <Icon name="settings" />
        Settings
      </button>
      <button type="button" className="nav-item" onClick={onRunWizard}>
        <Icon name="help" />
        Setup Wizard &amp; Help
      </button>
    </nav>
  );
}
