import { cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AppInfo_Serialize, AppSettings_Serialize, DiagnosticsReport_Serialize } from "../bindings";
import { AppProvider } from "../lib/state";
import { SettingsPage, type SettingsSection } from "./SettingsPage";

const BASE_SETTINGS: AppSettings_Serialize = {
  gestures: {
    holdThresholdMs: 250,
    doubleTapWindowMs: 300,
    singleTapPolicy: "ignore",
  },
  paste: {
    restoreDelayMs: 120,
    restoreClipboard: true,
    pasteIntoOriginalApp: true,
  },
  llm: {
    preset: "local",
    localTier: "fast",
    openrouterModel: "",
    ollamaModel: "",
    ollamaBaseUrl: null,
  },
  hud: { edge: "bottom", anchor: 0.5 },
  selectedInputDevice: null,
  languageHint: null,
  cloudStt: null,
  triggerKey: "caps_lock",
  styles: {
    workChat: "natural",
    email: "natural",
    notesDocs: "natural",
    code: "natural",
    other: "natural",
  },
  onboardingCompleted: true,
  autoUpdateCheck: true,
  removeFillers: true,
  alwaysShowBar: true,
  meetingDetection: true,
  meetingEchoCancellation: true,
  meetingTeamsMuteSync: true,
  meetingAutoStop: true,
  meetingSilenceStopSecs: 60,
};

const LONG_WIN_LOGS = "C:\\Users\\VeryLongUserAccountName\\AppData\\Local\\com.moustache.desktop\\logs";
const LONG_WIN_DATA = "C:\\Users\\VeryLongUserAccountName\\AppData\\Local\\com.moustache.desktop";
const LONG_WIN_MODELS = "C:\\Users\\VeryLongUserAccountName\\AppData\\Local\\com.moustache.desktop\\models";
const LONG_WIN_CLI = "C:\\Users\\VeryLongUserAccountName\\AppData\\Local\\Programs\\Moustache\\moustache-cli.exe";

const MOCK_INFO: AppInfo_Serialize = {
  version: "2.4.4",
  dataDir: LONG_WIN_DATA,
  modelsDir: LONG_WIN_MODELS,
  localAiRuntimeBundled: true,
  localAiLoaded: false,
  uninstallAvailable: true,
  isWindows: true,
  cliPath: LONG_WIN_CLI,
  hookHealth: { active: true, reinstallCount: 0, error: null },
  wisprFlowDetected: false,
};

const MOCK_DIAG: DiagnosticsReport_Serialize = {
  appVersion: "2.4.4",
  os: "windows",
  logsDir: LONG_WIN_LOGS,
  previousUncleanExit: false,
  hasUnacknowledgedCrash: false,
  latestCrashSummary: null,
  latestCrashFile: null,
  crashFiles: [],
  recentLogLines: [],
};

function installTauriMock() {
  let cbId = 1;
  const win = window as unknown as Record<string, unknown>;
  win.__TAURI_INTERNALS__ = {
    invoke: async (cmd: string) => {
      switch (cmd) {
        case "list_models":
          return [];
        case "list_audio_devices":
          return [];
        case "get_app_info":
          return MOCK_INFO;
        case "get_diagnostics_report":
          return MOCK_DIAG;
        case "get_hud_state":
          return { kind: "idle" };
        case "get_active_meeting":
          return null;
        case "meeting_pack_installed":
          return true;
        case "list_speaker_profiles":
          return [];
        case "get_file_import":
          return null;
        case "plugin:event|listen":
          return 1;
        case "plugin:event|unlisten":
          return null;
        default:
          return null;
      }
    },
    transformCallback: () => cbId++,
    unregisterCallback: () => {},
    convertFileSrc: (p: string) => p,
  };
  win.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: () => {},
  };
}

describe("SettingsPage layout and overflow guards", () => {
  beforeEach(() => {
    installTauriMock();
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("renders Updates & Diagnostics with wrappable paths, action groups, and layout classes", async () => {
    const { container } = render(
      <AppProvider initial={BASE_SETTINGS}>
        <SettingsPage section="updates" onSection={() => {}} onRunWizard={() => {}} />
      </AppProvider>,
    );

    expect(
      await screen.findByText(/C:\\Users\\VeryLongUserAccountName\\AppData\\Local\\com\.moustache\.desktop\\logs/),
    ).toBeTruthy();
    expect(screen.getByRole("button", { name: "Check for Updates" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Open Logs Folder" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy Diagnostics" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Export Diagnostic Bundle (.zip)" })).toBeTruthy();

    expect(container.querySelector(".settings-layout")).toBeTruthy();
    expect(container.querySelector(".settings-content")).toBeTruthy();
    expect(container.querySelectorAll(".settings-card").length).toBeGreaterThanOrEqual(2);
    expect(container.querySelector(".settings-row")).toBeTruthy();
    expect(container.querySelector(".settings-row-info")).toBeTruthy();
    expect(container.querySelector(".settings-row-sub")).toBeTruthy();
    expect(container.querySelector(".settings-row-control")).toBeTruthy();
    expect(container.querySelector(".settings-actions")).toBeTruthy();
  });

  it("renders Integrations long CLI path with wrappable pill and every Settings tab cleanly", async () => {
    const { rerender } = render(
      <AppProvider initial={BASE_SETTINGS}>
        <SettingsPage section="integrations" onSection={() => {}} onRunWizard={() => {}} />
      </AppProvider>,
    );

    const cliPill = await screen.findByText(new RegExp(`Installed:.*moustache-cli\\.exe`));
    expect(cliPill.className).toContain("settings-path");
    expect(cliPill.style.whiteSpace).toBe("normal");
    expect(cliPill.style.maxWidth).toBe("100%");

    const tabs: SettingsSection[] = ["general", "microphone", "voices", "models", "polish", "integrations", "updates"];
    for (const tab of tabs) {
      rerender(
        <AppProvider initial={BASE_SETTINGS}>
          <SettingsPage section={tab} onSection={() => {}} onRunWizard={() => {}} />
        </AppProvider>,
      );
      expect(screen.getByRole("heading", { name: "Settings" })).toBeTruthy();
    }
  });
});
