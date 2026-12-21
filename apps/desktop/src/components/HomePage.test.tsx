import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { AppSettings_Serialize, DiagnosticsReport_Serialize } from "../bindings";
import { AppProvider } from "../lib/state";
import { HomePage } from "./HomePage";

const BASE_SETTINGS: AppSettings_Serialize = {
  gestures: {
    holdThresholdMs: 250,
    doubleTapWindowMs: 420,
    singleTapPolicy: "ignore",
  },
  paste: {
    restoreDelayMs: 120,
    restoreClipboard: true,
    pasteIntoOriginalApp: true,
  },
  llm: {
    preset: "off",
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
  meetingLanguage: null,
  meetingRedecodeSuspects: true,
  meetingDictionaryPass: true,
  meetingCorrectionTier: null,
  meetingAutoStop: true,
  meetingSilenceStopSecs: 60,
};

const HUGE_BACKTRACE_CRASH = [
  "Moustache Crash Report (Rust Panic)",
  "Timestamp: 2026-12-03T10:00:00Z",
  "App: moustache-desktop v2.4.6",
  "OS: windows (x86_64)",
  "Thread: tokio-rt-worker",
  "Location: dictionary.rs:234:38",
  "Message: end byte index 6 is not a char boundary",
  "",
  "Backtrace:",
  ...Array.from({ length: 45 }, (_, i) => `   ${i}: frame_${i}_symbol_name`),
].join("\n");

function installHomeMock() {
  let cbId = 1;
  let dismissed = false;
  let dismissCalls = 0;

  const win = window as unknown as Record<string, unknown>;
  win.__TAURI_INTERNALS__ = {
    invoke: async (cmd: string) => {
      switch (cmd) {
        case "list_models":
          return [];
        case "list_audio_devices":
          return [];
        case "get_hud_state":
          return { kind: "idle" };
        case "get_active_meeting":
          return null;
        case "get_home_stats":
          return { totalWords: 0, totalDictations: 0, streakDays: 0 };
        case "get_recovery_recording":
          return null;
        case "search_history":
          return [];
        case "get_diagnostics_report":
          return {
            appVersion: "2.4.6",
            os: "windows (x86_64)",
            logsDir: "C:\\Users\\demo\\logs",
            previousUncleanExit: true,
            previousExitKind: "panic",
            hasUnacknowledgedCrash: !dismissed,
            latestCrashSummary: HUGE_BACKTRACE_CRASH,
            latestCrashFile: "crash_20261203T100000Z.txt",
            crashFiles: ["crash_20261203T100000Z.txt"],
            recentLogLines: [],
          } satisfies DiagnosticsReport_Serialize;
        case "dismiss_crash_report":
        case "acknowledge_crash_report":
          dismissed = true;
          dismissCalls += 1;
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

  return { getDismissCalls: () => dismissCalls };
}

describe("HomePage crash banner layout and persistent dismissal", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("shows compact 1-line summary, toggles details, and persists dismissal across remounts", async () => {
    const tracker = installHomeMock();
    const first = render(
      <AppProvider initial={BASE_SETTINGS}>
        <HomePage onOpenSettings={() => {}} onImport={() => {}} />
      </AppProvider>,
    );

    expect(await screen.findByText("Moustache closed unexpectedly last time.")).toBeTruthy();
    expect(screen.getByText("end byte index 6 is not a char boundary")).toBeTruthy();
    // Raw 45-line backtrace must stay hidden until user expands Show details.
    expect(screen.queryByText(/frame_12_symbol_name/)).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Show details" }));
    expect(screen.getByText(/frame_12_symbol_name/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    await waitFor(() => {
      expect(tracker.getDismissCalls()).toBe(1);
    });
    expect(screen.queryByText("Moustache closed unexpectedly last time.")).toBeNull();

    // Unmount and remount HomePage (simulating tab switch to Meetings and back).
    first.unmount();
    render(
      <AppProvider initial={BASE_SETTINGS}>
        <HomePage onOpenSettings={() => {}} onImport={() => {}} />
      </AppProvider>,
    );

    await waitFor(() => {
      expect(screen.getByText("Speak in any app. Moustache types it for you.")).toBeTruthy();
    });
    expect(screen.queryByText("Moustache closed unexpectedly last time.")).toBeNull();
  });
});
