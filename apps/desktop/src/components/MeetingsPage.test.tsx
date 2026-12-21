import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type {
  AppSettings_Serialize,
  MeetingDetail_Serialize,
  MeetingSummary_Serialize,
} from "../bindings";
import { AppProvider } from "../lib/state";
import { ErrorBoundary } from "./ErrorBoundary";
import { MeetingDetail, MeetingsPage } from "./MeetingsPage";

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
  meetingLanguage: null,
  meetingRedecodeSuspects: true,
  meetingDictionaryPass: true,
  meetingCorrectionTier: null,
  meetingAutoStop: true,
  meetingSilenceStopSecs: 60,
};

const MEETING_8_SUMMARY: MeetingSummary_Serialize = {
  id: 8,
  createdAt: 1764680600,
  endedAt: 1764680750,
  title: "Microsoft Teams call",
  mode: "online_call",
  sourceApp: "Microsoft Teams",
  status: "ready",
  snippet: null,
  sourceKind: "live",
  sourceFile: null,
  durationMs: null,
};

const MEETING_8_DETAIL: MeetingDetail_Serialize = {
  meeting: MEETING_8_SUMMARY,
  userNotes: "",
  aiNotes: null,
  speakers: [
    { id: 10, label: "You", profileId: null, isSelf: true, matchConfidence: "high" },
    { id: 11, label: "Speaker 1", profileId: null, isSelf: false, matchConfidence: "high" },
  ],
  corrections: [],
  blocks: [],
  segments: [
    { id: 101, speakerId: 10, startMs: 1000, endMs: 4000, text: "Goedemiddag, kun je me horen?" },
    { id: 102, speakerId: 11, startMs: 5000, endMs: 6700, text: "Yeah." },
  ],
};

const MEETING_9_SUMMARY: MeetingSummary_Serialize = {
  id: 9,
  createdAt: 1764681000,
  endedAt: 1764681600,
  title: "Microsoft Teams call",
  mode: "online_call",
  sourceApp: "Microsoft Teams",
  status: "ready",
  snippet: null,
  sourceKind: "live",
  sourceFile: null,
  durationMs: null,
};

const MEETING_9_DETAIL: MeetingDetail_Serialize = {
  meeting: MEETING_9_SUMMARY,
  userNotes: "",
  aiNotes: "### Summary\n- Discussed quarterly roadmap and rollout steps.",
  speakers: [
    { id: 20, label: "You", profileId: null, isSelf: true, matchConfidence: "high" },
  ],
  corrections: [],
  blocks: [],
  segments: [
    { id: 201, speakerId: 20, startMs: 1200, endMs: 5000, text: "Let us walk through the rollout timeline." },
  ],
};

type InvokeHandler = (cmd: string, args?: Record<string, unknown>) => unknown;

function installTauriMock(handler: InvokeHandler) {
  let cbId = 1;
  const win = window as unknown as Record<string, unknown>;
  win.__TAURI_INTERNALS__ = {
    invoke: async (cmd: string, args?: Record<string, unknown>) => handler(cmd, args),
    transformCallback: () => cbId++,
    unregisterCallback: () => {},
    convertFileSrc: (p: string) => p,
  };
  win.__TAURI_EVENT_PLUGIN_INTERNALS__ = {
    unregisterListener: () => {},
  };
}

describe("MeetingsPage & ErrorBoundary", () => {
  const loggedFrontendErrors: Array<Record<string, unknown>> = [];
  let activeMeeting: unknown = null;

  beforeEach(() => {
    loggedFrontendErrors.length = 0;
    activeMeeting = null;
    // jsdom does not implement scrolling; the live transcript scrolls to its end.
    Element.prototype.scrollIntoView = vi.fn();
    installTauriMock((cmd, args) => {
      switch (cmd) {
        case "list_models":
          return [];
        case "list_audio_devices":
          return [];
        case "get_app_info":
          return null;
        case "get_hud_state":
          return { kind: "idle" };
        case "get_active_meeting":
          return activeMeeting;
        case "meeting_pack_installed":
          return true;
        case "list_speaker_profiles":
          return [{ id: 1, name: "You", samples: 1, isSelf: true, updatedAt: 1 }];
        case "get_file_import":
          return null;
        case "list_meetings":
          return [MEETING_8_SUMMARY, MEETING_9_SUMMARY];
        case "get_meeting": {
          const id = args?.id;
          if (id === 8) return MEETING_8_DETAIL;
          if (id === 9) return MEETING_9_DETAIL;
          return null;
        }
        case "log_frontend_error":
          if (args) loggedFrontendErrors.push(args);
          return null;
        case "plugin:event|listen":
          return 1;
        case "plugin:event|unlisten":
          return null;
        default:
          return null;
      }
    });
  });

  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  it("renders Meeting 8 (aiNotes: null, snippet: null, durationMs: null) without hook errors", async () => {
    render(
      <AppProvider initial={BASE_SETTINGS}>
        <MeetingDetail
          id={8}
          telemetry={null}
          onDismissTelemetry={() => {}}
          onOpenSettings={() => {}}
          onBack={() => {}}
        />
      </AppProvider>,
    );

    await screen.findByDisplayValue("Microsoft Teams call");
    expect(screen.getByRole("button", { name: /Generate notes/i })).toBeTruthy();
    expect(screen.getByText(/Automatic meeting notes are skipped on the Fast \(0\.8B\) local model/i)).toBeTruthy();
    expect(screen.getByText(/Balanced \(2B\), OpenRouter, or Claude Code MCP/i)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Transcript" }));
    expect(screen.getByText("Goedemiddag, kun je me horen?")).toBeTruthy();
    expect(screen.getByText("Yeah.")).toBeTruthy();
  });

  it("renders Meeting 9 (aiNotes string, 1 speaker, snippet: null, durationMs: null) via MeetingsPage click", async () => {
    render(
      <AppProvider initial={BASE_SETTINGS}>
        <MeetingsPage onOpenSettings={() => {}} onImport={() => {}} />
      </AppProvider>,
    );

    const rows = await screen.findAllByRole("button", { name: /Microsoft Teams call/i });
    expect(rows.length).toBe(2);

    // Header actions wrap cleanly without clipping.
    const newMeetingBtn = screen.getByRole("button", { name: /New meeting/i });
    expect(newMeetingBtn.parentElement?.style.flexWrap).toBe("wrap");

    // Click Meeting 9 (second row in list).
    fireEvent.click(rows[1]);
    await screen.findByText(/Discussed quarterly roadmap and rollout steps/i);
    expect(screen.getByRole("button", { name: /Write again/i })).toBeTruthy();
  });

  it("lets you browse previous meetings while recording, with the recording banner", async () => {
    activeMeeting = {
      id: 42,
      mode: "online_call",
      startedAt: Math.floor(Date.now() / 1000),
      sourceApp: "Microsoft Teams",
      title: "Live call",
    };
    render(
      <AppProvider initial={BASE_SETTINGS}>
        <MeetingsPage onOpenSettings={() => {}} onImport={() => {}} />
      </AppProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "All meetings" }));
    const banner = await screen.findByRole("status");
    expect(within(banner).getByText("Recording in progress")).toBeTruthy();
    expect(within(banner).getByRole("button", { name: "Stop" })).toBeTruthy();

    const rows = await screen.findAllByRole("button", { name: /Microsoft Teams call/i });
    expect(rows.length).toBe(2);
    fireEvent.click(rows[1]);
    await screen.findByText(/Discussed quarterly roadmap and rollout steps/i);
    expect(screen.getByText("Recording in progress")).toBeTruthy();
  });

  it("collapses empty manual notes behind + Add notes and keeps them open when notes exist", async () => {
    const { unmount } = render(
      <AppProvider initial={BASE_SETTINGS}>
        <MeetingDetail
          id={8}
          telemetry={null}
          onDismissTelemetry={() => {}}
          onOpenSettings={() => {}}
          onBack={() => {}}
        />
      </AppProvider>,
    );
    await screen.findByDisplayValue("Microsoft Teams call");
    expect(screen.queryByLabelText("My notes")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "+ Add notes" }));
    expect(screen.getByLabelText("My notes")).toBeTruthy();
    unmount();

    render(
      <AppProvider initial={BASE_SETTINGS}>
        <MeetingDetail
          id={9}
          telemetry={null}
          onDismissTelemetry={() => {}}
          onOpenSettings={() => {}}
          onBack={() => {}}
        />
      </AppProvider>,
    );
    await screen.findByText(/Discussed quarterly roadmap and rollout steps/i);
    expect(screen.queryByRole("button", { name: "+ Add notes" })).toBeNull();
    expect(screen.getByLabelText("My notes")).toBeTruthy();
  });

  it("ErrorBoundary catches render errors, forwards to log_frontend_error, and recovers on Reload View", async () => {
    const consoleSpy = vi.spyOn(console, "error").mockImplementation(() => {});
    let shouldThrow = true;
    function BuggyChild() {
      if (shouldThrow) {
        throw new Error("Simulated hook violation");
      }
      return <div>Recovered Meetings View</div>;
    }

    render(
      <ErrorBoundary scope="Meetings">
        <BuggyChild />
      </ErrorBoundary>,
    );

    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(screen.getByText("Simulated hook violation")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Copy Error" })).toBeTruthy();
    const reloadBtn = screen.getByRole("button", { name: "Reload View" });
    expect(reloadBtn).toBeTruthy();

    await waitFor(() => {
      expect(loggedFrontendErrors.length).toBe(1);
    });
    expect(loggedFrontendErrors[0].message).toBe("Simulated hook violation");

    shouldThrow = false;
    fireEvent.click(reloadBtn);
    expect(await screen.findByText("Recovered Meetings View")).toBeTruthy();
    consoleSpy.mockRestore();
  });
});
