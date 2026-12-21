import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  type ActiveMeetingInfo_Serialize,
  type ImportTelemetry,
  type MeetingDetail_Serialize,
  type MeetingMode,
  type MeetingSegment_Serialize,
  type MeetingSpeaker_Serialize,
  type MeetingSummary_Serialize,
  commands,
  events,
} from "../bindings";
import { type DayGroup, dayGroup, formatClock, formatError, formatShortDate } from "../lib/format";
import { useApp } from "../lib/state";
import type { SettingsSection } from "./SettingsPage";
import { ImportProgressCard } from "./ImportRecording";
import { VoiceEnrollModal } from "./VoiceEnrollModal";
import { CopyButton, Icon, Modal } from "./ui";

function stamp(ms: number | null): string {
  const s = Math.max(0, Math.floor((ms ?? 0) / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = s % 60;
  const mm = String(m).padStart(2, "0");
  const ss = String(sec).padStart(2, "0");
  return h > 0 ? `${h}:${mm}:${ss}` : `${mm}:${ss}`;
}

function modeLabel(mode: MeetingMode): string {
  return mode === "in_person" ? "In person" : "Online call";
}

function useDebounced(fn: (v: string) => void, ms: number) {
  const timer = useRef<number | undefined>(undefined);
  useEffect(() => () => window.clearTimeout(timer.current), []);
  return useCallback(
    (v: string) => {
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => fn(v), ms);
    },
    [fn, ms],
  );
}

function download(name: string, text: string) {
  const url = URL.createObjectURL(new Blob([text], { type: "text/markdown" }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 2000);
}

export function MeetingsPage({
  onOpenSettings,
  onImport,
}: {
  onOpenSettings: (s: SettingsSection) => void;
  onImport: () => void;
}) {
  const { toast } = useApp();
  const [active, setActive] = useState<ActiveMeetingInfo_Serialize | null>(null);
  const [openId, setOpenId] = useState<number | null>(null);
  const [choosing, setChoosing] = useState(false);
  const [packReady, setPackReady] = useState(true);
  const [enrollingSelf, setEnrollingSelf] = useState(false);
  const [hasSelfVoice, setHasSelfVoice] = useState(false);
  const [lastTelemetry, setLastTelemetry] = useState<ImportTelemetry | null>(null);
  // True when the user navigated away from the live view while a meeting records.
  const [browsing, setBrowsing] = useState(false);

  useEffect(() => {
    void commands.getActiveMeeting().then(setActive);
    void commands.meetingPackInstalled().then(setPackReady);
    void commands
      .listSpeakerProfiles()
      .then((list) => setHasSelfVoice(list.some((p) => p.isSelf)))
      .catch(() => setHasSelfVoice(false));
    const un = events.meetingStateEvent.listen((ev) => setActive(ev.payload));
    return () => {
      void un.then((f) => f());
    };
  }, []);

  const start = async (mode: MeetingMode) => {
    setChoosing(false);
    setBrowsing(false);
    try {
      setActive(await commands.startMeeting(mode, null));
    } catch (e) {
      toast(formatError(e));
    }
  };

  const stop = async () => {
    try {
      const id = await commands.stopMeeting();
      setActive(null);
      setBrowsing(false);
      if (id !== null) setOpenId(id);
    } catch (e) {
      toast(formatError(e));
    }
  };

  if (active && !browsing && openId === null) {
    return <LiveMeeting info={active} onStop={stop} onBrowse={() => setBrowsing(true)} />;
  }

  // While recording, every other Meetings view keeps a banner with Stop and a way back.
  const banner = active ? (
    <div className="banner recording-banner" role="status">
      <span className="rec-dot" aria-hidden="true" />
      <span>Recording in progress</span>
      <span aria-hidden="true">&bull;</span>
      <button type="button" className="btn btn-sm" onClick={() => void stop()}>
        Stop
      </button>
      <button
        type="button"
        className="btn btn-ghost btn-sm"
        onClick={() => {
          setOpenId(null);
          setBrowsing(false);
        }}
      >
        View recording
      </button>
    </div>
  ) : null;

  if (openId !== null) {
    return (
      <>
        {banner}
        <MeetingDetail
          id={openId}
          telemetry={lastTelemetry}
          onDismissTelemetry={() => setLastTelemetry(null)}
          onOpenSettings={onOpenSettings}
          onBack={() => {
            setLastTelemetry(null);
            setOpenId(null);
          }}
        />
      </>
    );
  }

  return (
    <>
    {banner}
    <div className="page">
      <div className="page-head row-between" style={{ alignItems: "flex-end", flexWrap: "wrap", gap: 16 }}>
        <div style={{ flex: "1 1 260px", minWidth: 0 }}>
          <h1 className="page-title">Meetings</h1>
          <p className="page-sub">Notes and a transcript of your calls and meetings. No bot joins the call.</p>
        </div>
        <div className="row" style={{ gap: 8, flexWrap: "wrap", minWidth: 0 }}>
          {packReady && (
            <button type="button" className="btn" onClick={() => setEnrollingSelf(true)}>
              <Icon name="mic" size={16} />
              {hasSelfVoice ? "Add voice sample" : "Enroll my voice"}
            </button>
          )}
          <button type="button" className="btn" onClick={onImport}>
            <Icon name="upload" size={16} />
            Import recording
          </button>
          <button type="button" className="btn btn-primary" onClick={() => setChoosing((v) => !v)}>
            <Icon name="plus" size={16} />
            New meeting
          </button>
        </div>
      </div>
      <ImportProgressCard onOpenMeeting={setOpenId} onTelemetry={setLastTelemetry} />

      {choosing && (
        <div className="grid-2" style={{ marginBottom: 20 }}>
          <button type="button" className="choice" onClick={() => start("online_call")}>
            <Icon name="people" />
            <span>
              <strong>Online call</strong>
              <span className="small muted" style={{ display: "block", marginTop: 2 }}>
                Teams, Zoom, Meet or any call app. Your voice is "You", the call audio is the others.
              </span>
            </span>
          </button>
          <button
            type="button"
            className="choice"
            onClick={() => (packReady ? start("in_person") : onOpenSettings("models"))}
          >
            <Icon name="mic" />
            <span>
              <strong>In person (shared mic)</strong>
              <span className="small muted" style={{ display: "block", marginTop: 2 }}>
                {packReady
                  ? "One microphone in the room. Moustache tells the voices apart."
                  : "Needs the Meeting Notes Pack. Click to download it."}
              </span>
            </span>
          </button>
        </div>
      )}

      {!packReady && (
        <div className="banner">
          <Icon name="download" />
          <div style={{ flex: 1 }}>
            <strong>Get speaker names in your notes.</strong>
            <div className="small muted">
              The Meeting Notes Pack (about 31 MB) tells voices apart and recognises people you named before.
            </div>
          </div>
          <button type="button" className="btn btn-sm" onClick={() => onOpenSettings("models")}>
            Download
          </button>
        </div>
      )}

      {packReady && !hasSelfVoice && (
        <div className="banner">
          <Icon name="mic" />
          <div style={{ flex: 1 }}>
            <strong>Recognize your voice automatically in shared-mic &amp; imported meetings.</strong>
            <div className="small muted">
              Record a 15-second voice sample once, or manage voices in Settings.
            </div>
          </div>
          <div className="row" style={{ gap: 8 }}>
            <button type="button" className="btn btn-sm" onClick={() => onOpenSettings("voices")}>
              Manage Voices
            </button>
            <button type="button" className="btn btn-primary btn-sm" onClick={() => setEnrollingSelf(true)}>
              Enroll my voice
            </button>
          </div>
        </div>
      )}

      <MeetingList onOpen={setOpenId} />

      {enrollingSelf && (
        <VoiceEnrollModal
          title="Enroll my voice"
          initialName="You"
          isSelf
          onClose={() => setEnrollingSelf(false)}
          onSaved={(list) => setHasSelfVoice(list.some((p) => p.isSelf))}
        />
      )}
    </div>
    </>
  );
}

function MeetingList({ onOpen }: { onOpen: (id: number) => void }) {
  const [query, setQuery] = useState("");
  const [items, setItems] = useState<MeetingSummary_Serialize[]>([]);
  const [version, setVersion] = useState(0);

  useEffect(() => {
    const un = events.meetingUpdatedEvent.listen(() => setVersion((v) => v + 1));
    return () => {
      void un.then((f) => f());
    };
  }, []);

  useEffect(() => {
    const t = window.setTimeout(() => {
      commands
        .listMeetings(query)
        .then(setItems)
        .catch(() => setItems([]));
    }, 120);
    return () => window.clearTimeout(t);
  }, [query, version]);

  const groups = useMemo(() => {
    const out: Record<DayGroup, MeetingSummary_Serialize[]> = { Today: [], Yesterday: [], Earlier: [] };
    for (const it of items) out[dayGroup(it.createdAt)].push(it);
    return out;
  }, [items]);

  return (
    <>
      <div className="row-between" style={{ marginTop: 8, flexWrap: "wrap", gap: 12 }}>
        <h2 className="section-title" style={{ margin: 0 }}>
          Your meetings
        </h2>
        <div style={{ position: "relative", width: 260, maxWidth: "100%" }}>
          <span style={{ position: "absolute", left: 10, top: 10, color: "var(--text-3)" }}>
            <Icon name="search" size={16} />
          </span>
          <input
            type="search"
            className="input"
            style={{ paddingLeft: 34 }}
            placeholder="Search notes and transcripts"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
          />
        </div>
      </div>
      {items.length === 0 ? (
        <div className="empty" style={{ marginTop: 14 }}>
          {query
            ? "No meetings match your search."
            : "No meetings yet. Start one above, join a call and accept the prompt, or drop a recording here."}
        </div>
      ) : (
        (["Today", "Yesterday", "Earlier"] as DayGroup[]).map((g) =>
          groups[g].length === 0 ? null : (
            <section key={g}>
              <div className="feed-group">{g}</div>
              {groups[g].map((m) => (
                <button key={m.id} type="button" className="feed-item meeting-row" onClick={() => m.id !== null && onOpen(m.id)}>
                  <div className="feed-time">
                    {g === "Earlier" ? formatShortDate(m.createdAt) : formatClock(m.createdAt)}
                  </div>
                  <div>
                    <div className="feed-text" style={{ fontWeight: 600 }}>
                      {m.title}
                    </div>
                    {m.snippet && <div className="small muted">...{m.snippet}...</div>}
                    <div className="row" style={{ marginTop: 6, gap: 6 }}>
                      <span className="pill">
                        {m.sourceKind === "imported_file" ? "Imported recording" : modeLabel(m.mode)}
                      </span>
                      {m.durationMs ? (
                        <span className="pill">{Math.max(1, Math.round(m.durationMs / 60000))} min</span>
                      ) : null}
                      {!m.durationMs && m.endedAt && m.createdAt && (
                        <span className="pill">{Math.max(1, Math.round((m.endedAt - m.createdAt) / 60))} min</span>
                      )}
                      {m.status === "refining" && <span className="pill pill-accent">Writing notes...</span>}
                    </div>
                  </div>
                  <span />
                </button>
              ))}
            </section>
          ),
        )
      )}
    </>
  );
}

/** True when the Moustache mute (not the Teams mute) is on. */
function muteToggleState(info: ActiveMeetingInfo_Serialize): boolean {
  return info.micMuted && !info.mutedByTeams;
}

function muteStatus(info: ActiveMeetingInfo_Serialize): string {
  if (info.mutedByTeams) return "You are muted in Teams, so your microphone is not transcribed.";
  if (info.micMuted) return "Your microphone is paused. The other people are still transcribed. Ctrl+Alt+M resumes.";
  switch (info.teamsSync) {
    case "synced":
      return "Follows your Teams mute button. Ctrl+Alt+M pauses your mic.";
    case "connected":
      return "Connected to Teams. If Teams asks to allow Moustache, select Allow. Ctrl+Alt+M pauses your mic.";
    case "notConnected":
      return "Teams mute is not followed (Teams > Settings > Privacy > Manage API is off). Ctrl+Alt+M pauses your mic.";
    default:
      return "Ctrl+Alt+M pauses your mic.";
  }
}

export const MEETING_LANGUAGES: { code: string; label: string }[] = [
  { code: "auto", label: "Detect" },
  { code: "nl", label: "Dutch" },
  { code: "en", label: "English" },
  { code: "de", label: "German" },
  { code: "fr", label: "French" },
  { code: "es", label: "Spanish" },
];

/** Language of this meeting only. "Default" follows Settings > Meetings. */
function MeetingLanguageSelect({ meetingId }: { meetingId: number | null }) {
  const [value, setValue] = useState("default");
  useEffect(() => {
    if (meetingId == null) return;
    void commands.getMeetingLanguage(meetingId).then((l) => setValue(l ?? "default"));
  }, [meetingId]);
  if (meetingId == null) return null;
  return (
    <select
      className="select"
      aria-label="Meeting language"
      title="Language of this meeting"
      value={value}
      onChange={(e) => {
        const v = e.target.value;
        setValue(v);
        void commands.setMeetingLanguage(meetingId, v === "default" ? null : v);
      }}
    >
      <option value="default">Language: default</option>
      {MEETING_LANGUAGES.filter((l) => l.code !== "auto").map((l) => (
        <option key={l.code} value={l.code}>
          Language: {l.label}
        </option>
      ))}
    </select>
  );
}

function LiveMeeting({
  info,
  onStop,
  onBrowse,
}: {
  info: ActiveMeetingInfo_Serialize;
  onStop: () => void;
  onBrowse: () => void;
}) {
  const [segments, setSegments] = useState<{ seg: MeetingSegment_Serialize; label: string; self: boolean }[]>([]);
  const [notes, setNotes] = useState("");
  const [now, setNow] = useState(Date.now());
  const bottom = useRef<HTMLDivElement>(null);
  const saveNotes = useDebounced(
    useCallback((v: string) => void commands.updateMeetingNotes(info.id, v), [info.id]),
    600,
  );

  useEffect(() => {
    void commands.getMeeting(info.id).then((d) => {
      if (!d) return;
      setNotes(d.userNotes);
      setSegments(
        d.segments.map((seg) => {
          const sp = d.speakers.find((s) => s.id === seg.speakerId);
          return { seg, label: sp?.label ?? "Unknown", self: sp?.isSelf ?? false };
        }),
      );
    });
    const un = events.meetingSegmentEvent.listen((ev) => {
      if (ev.payload.meetingId !== info.id) return;
      setSegments((s) => [
        ...s,
        { seg: ev.payload.segment, label: ev.payload.speaker.label, self: ev.payload.speaker.isSelf },
      ]);
    });
    const t = window.setInterval(() => setNow(Date.now()), 1000);
    return () => {
      void un.then((f) => f());
      window.clearInterval(t);
    };
  }, [info.id]);

  useEffect(() => {
    bottom.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [segments.length]);

  const elapsed = info.startedAt ? Math.max(0, Math.floor(now / 1000 - info.startedAt)) : 0;

  return (
    <div className="page">
      <div className="page-head row-between" style={{ alignItems: "flex-end" }}>
        <div>
          <span className="pill pill-accent">
            <span className="rec-dot" /> Taking notes - {stamp(elapsed * 1000)}
          </span>
          <h1 className="page-title" style={{ marginTop: 10 }}>
            {info.title}
          </h1>
          <p className="page-sub">{modeLabel(info.mode)}. Write your own quick notes; Moustache adds the details.</p>
          <p className="muted small" role="status">
            {muteStatus(info)}
          </p>
          {info.teamsApiHint && (
            <p className="small" role="note">
              Turn on the Teams API one time: Teams &gt; Settings &gt; Privacy &gt; Third-party app API &gt; Manage
              API
            </p>
          )}
        </div>
        <div className="row" style={{ gap: 8, flexWrap: "wrap" }}>
          <button
            type="button"
            className={`btn ${info.micMuted ? "btn-danger" : ""}`}
            aria-pressed={info.micMuted}
            title="Ctrl+Alt+M"
            onClick={() => void commands.setMeetingMicMuted(!muteToggleState(info))}
          >
            <Icon name={info.micMuted ? "mic-off" : "mic"} size={16} />
            {info.micMuted ? "My mic is not transcribed" : "Pause my mic"}
          </button>
          <MeetingLanguageSelect meetingId={info.id} />
          <button type="button" className="btn" onClick={onBrowse}>
            All meetings
          </button>
          <button type="button" className="btn btn-primary" onClick={onStop}>
            <Icon name="stop" size={16} />
            Stop and write notes
          </button>
        </div>
      </div>
      <div className="meeting-live">
        <div className="card">
          <label className="label" htmlFor="live-notes">
            My notes
          </label>
          <textarea
            id="live-notes"
            className="textarea"
            style={{ minHeight: 280 }}
            placeholder="- budget for Q3&#10;- ask Anna about the sorter"
            value={notes}
            onChange={(e) => {
              setNotes(e.target.value);
              saveNotes(e.target.value);
            }}
          />
        </div>
        <div className="card transcript">
          <div className="label">Live transcript</div>
          {segments.length === 0 ? (
            <p className="muted small">Listening. Text appears after each sentence.</p>
          ) : (
            segments.map(({ seg, label, self }) => (
              <div key={seg.id} className={`line ${self ? "self" : ""}`}>
                <span className="who">{label}</span>
                <span className="when">{stamp(seg.startMs)}</span>
                <div>{seg.text}</div>
              </div>
            ))
          )}
          <div ref={bottom} />
        </div>
      </div>
    </div>
  );
}

export function MeetingDetail({
  id,
  telemetry,
  onDismissTelemetry,
  onOpenSettings,
  onBack,
}: {
  id: number;
  telemetry: ImportTelemetry | null;
  onDismissTelemetry: () => void;
  onOpenSettings: (s: SettingsSection) => void;
  onBack: () => void;
}) {
  const { settings, toast } = useApp();
  const [detail, setDetail] = useState<MeetingDetail_Serialize | null>(null);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [tab, setTab] = useState<"notes" | "transcript">("notes");
  const [title, setTitle] = useState("");
  const [notes, setNotes] = useState("");
  const [notesOpen, setNotesOpen] = useState(false);
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    try {
      const d = await commands.getMeeting(id);
      setDetail(d);
      setLoadError(null);
      if (d) {
        setTitle(d.meeting.title);
        setNotes(d.userNotes);
      }
    } catch (e) {
      setLoadError(formatError(e));
    } finally {
      setLoading(false);
    }
  }, [id]);

  useEffect(() => {
    setLoading(true);
    void load();
    const un = events.meetingUpdatedEvent.listen((ev) => {
      if (ev.payload === id) void load();
    });
    return () => {
      void un.then((f) => f());
    };
  }, [id, load]);

  const saveNotes = useDebounced(
    useCallback((v: string) => void commands.updateMeetingNotes(id, v), [id]),
    600,
  );

  // All hooks must run unconditionally on every render before any early return.
  const wordCount = useMemo(
    () =>
      (detail?.segments ?? []).reduce(
        (acc, seg) => acc + seg.text.trim().split(/\s+/).filter(Boolean).length,
        0,
      ),
    [detail?.segments],
  );

  if (loading && !detail) {
    return (
      <div className="page">
        <button type="button" className="btn btn-ghost btn-sm" onClick={onBack} style={{ marginBottom: 12 }}>
          &larr; All meetings
        </button>
        <div className="empty">Loading meeting...</div>
      </div>
    );
  }

  if (loadError && !detail) {
    return (
      <div className="page">
        <button type="button" className="btn btn-ghost btn-sm" onClick={onBack} style={{ marginBottom: 12 }}>
          &larr; All meetings
        </button>
        <div className="banner error">{loadError}</div>
      </div>
    );
  }

  if (!detail) {
    return (
      <div className="page">
        <button type="button" className="btn btn-ghost btn-sm" onClick={onBack} style={{ marginBottom: 12 }}>
          &larr; All meetings
        </button>
        <div className="empty">Meeting not found.</div>
      </div>
    );
  }

  const m = detail.meeting;
  const speakerOf = (sid: number | null) => detail.speakers.find((s) => s.id === sid);

  const regenerate = async () => {
    setBusy(true);
    try {
      await commands.regenerateMeetingNotes(id);
      await load();
    } catch (e) {
      toast(formatError(e));
    } finally {
      setBusy(false);
    }
  };

  const remove = async () => {
    if (!window.confirm("Delete this meeting, its notes and its transcript?")) return;
    try {
      await commands.deleteMeeting(id);
      onBack();
    } catch (e) {
      toast(formatError(e));
    }
  };

  const transcriptText = detail.segments
    .map((s) => `[${stamp(s.startMs)}] ${speakerOf(s.speakerId)?.label ?? "Unknown"}: ${s.text}`)
    .join("\n");

  const isFastTier = settings.llm.preset === "local" && settings.llm.localTier === "fast";
  const showFastTierHint = isFastTier && (!detail.aiNotes || wordCount > 500);
  // Manual notes stay collapsed only when both user notes and AI notes are empty.
  const notesVisible = notesOpen || notes.trim() !== "" || detail.aiNotes !== null;
  const durationMinutes = m.durationMs
    ? Math.max(1, Math.round(m.durationMs / 60000))
    : m.endedAt && m.createdAt
      ? Math.max(1, Math.round((m.endedAt - m.createdAt) / 60))
      : null;

  return (
    <div className="page">
      <button type="button" className="btn btn-ghost btn-sm" onClick={onBack} style={{ marginBottom: 12 }}>
        &larr; All meetings
      </button>
      {telemetry && (
        <div className="banner" style={{ marginBottom: 12 }}>
          <Icon name="check" />
          <div style={{ flex: 1 }} className="small">
            <strong>Import finished:</strong> Decode {Math.round((telemetry.decodeMs ?? 0) / 1000)}s · Diarize{" "}
            {Math.round((telemetry.diarizeMs ?? 0) / 1000)}s · STT {Math.round((telemetry.sttMs ?? 0) / 1000)}s ·{" "}
            {telemetry.speakerCount} speakers · {telemetry.threadsUsed} CPU threads ({telemetry.engineUsed})
          </div>
          <button type="button" className="btn btn-ghost btn-sm" onClick={onDismissTelemetry}>
            Dismiss
          </button>
        </div>
      )}
      <div className="page-head row-between" style={{ alignItems: "flex-start" }}>
        <div style={{ flex: 1, minWidth: 0 }}>
          <input
            className="title-input"
            value={title}
            aria-label="Meeting title"
            onChange={(e) => setTitle(e.target.value)}
            onBlur={() => title.trim() && title !== m.title && void commands.renameMeeting(id, title)}
          />
          <div className="row" style={{ gap: 6, marginTop: 6, flexWrap: "wrap" }}>
            <span className="pill">{m.sourceKind === "imported_file" ? "Imported recording" : modeLabel(m.mode)}</span>
            {m.sourceFile && <span className="pill">{m.sourceFile}</span>}
            {durationMinutes !== null && <span className="pill">{durationMinutes} min</span>}
            <span className="pill">
              {formatShortDate(m.createdAt)} {formatClock(m.createdAt)}
            </span>
            {m.status === "refining" && <span className="pill pill-accent">Writing notes...</span>}
          </div>
        </div>
        <div className="row" style={{ gap: 2 }}>
          <CopyButton text={tab === "notes" ? (detail.aiNotes ?? notes) : transcriptText} label="Copy" />
          <button
            type="button"
            className="icon-btn"
            title="Export as Markdown"
            aria-label="Export as Markdown"
            onClick={async () => download(`${m.title.replace(/[\\/:*?"<>|]/g, "")}.md`, await commands.meetingMarkdown(id))}
          >
            <Icon name="download" size={16} />
          </button>
          <button type="button" className="icon-btn" title="Delete" aria-label="Delete" onClick={remove}>
            <Icon name="trash" size={16} />
          </button>
        </div>
      </div>

      <div className="segmented" style={{ marginBottom: 16 }}>
        <button type="button" className={tab === "notes" ? "on" : ""} onClick={() => setTab("notes")}>
          Notes
        </button>
        <button type="button" className={tab === "transcript" ? "on" : ""} onClick={() => setTab("transcript")}>
          Transcript
        </button>
      </div>

      {tab === "notes" ? (
        <div className="stack">
          {showFastTierHint && (
            <div className="banner">
              <Icon name="spark" />
              <div style={{ flex: 1 }}>
                <strong>Automatic meeting notes are skipped on the Fast (0.8B) local model.</strong>
                <div className="small muted">
                  0.8B is tuned for short dictation cleanup. For automatic meeting summaries, switch to Balanced (2B), OpenRouter, or Claude Code MCP — or click Generate notes below.
                </div>
              </div>
              <button type="button" className="btn btn-sm" onClick={() => onOpenSettings("polish")}>
                AI Settings
              </button>
            </div>
          )}
          <div className="card">
            <div className="row-between">
              <h3 className="card-title">Meeting notes</h3>
              <button type="button" className="btn btn-sm" onClick={regenerate} disabled={busy || m.status === "refining"}>
                <Icon name="spark" size={14} />
                {busy ? "Writing..." : detail.aiNotes ? "Write again" : "Generate notes"}
              </button>
            </div>
            {detail.aiNotes ? (
              <div className="notes-text">{detail.aiNotes}</div>
            ) : (
              <p className="muted small" style={{ marginTop: 8 }}>
                {m.status === "refining"
                  ? "Moustache is sorting the speakers and finalizing your meeting."
                  : isFastTier
                    ? "Your clean transcript is ready. Click Generate notes to run a manual summary, or use Balanced (2B) / OpenRouter / Claude Code MCP."
                    : "No AI notes yet. Click Generate notes to summarize this transcript."}
              </p>
            )}
          </div>
          <div className="card">
            {notesVisible ? (
              <>
                <label className="label" htmlFor="my-notes">
                  My notes
                </label>
                <textarea
                  id="my-notes"
                  className="textarea"
                  style={{ minHeight: 140 }}
                  value={notes}
                  onChange={(e) => {
                    setNotes(e.target.value);
                    saveNotes(e.target.value);
                  }}
                />
              </>
            ) : (
              <button
                type="button"
                className="btn btn-ghost btn-sm notes-toggle"
                aria-expanded={false}
                aria-controls="my-notes"
                onClick={() => setNotesOpen(true)}
              >
                + Add notes
              </button>
            )}
          </div>
        </div>
      ) : (
        <Transcript detail={detail} onChanged={load} />
      )}
    </div>
  );
}

type SpeakerEditTarget = {
  speaker: MeetingSpeaker_Serialize;
  segment: MeetingSegment_Serialize | null;
};

function defaultDisplayName(label: string): string {
  return label.startsWith("Speaker ") || label === "Others" ? "" : label;
}

type Correction = NonNullable<MeetingDetail_Serialize["corrections"]>[number];

const CORRECTION_SOURCE: Record<string, string> = {
  dictionary: "dictionary",
  llm: "local AI",
  redecode: "second recognizer pass",
};

/** Segment text with applied corrections underlined; click one to undo it. */
export function CorrectedText({
  text,
  corrections,
  onUndo,
}: {
  text: string;
  corrections: Correction[];
  onUndo: (c: Correction) => void;
}) {
  if (corrections.length === 0) return <>{text}</>;
  type Part = { text: string; correction?: Correction };
  let parts: Part[] = [{ text }];
  for (const c of corrections) {
    const next: Part[] = [];
    let done = false;
    for (const p of parts) {
      const at = p.correction || done ? -1 : p.text.indexOf(c.newText);
      if (at < 0) {
        next.push(p);
        continue;
      }
      done = true;
      if (at > 0) next.push({ text: p.text.slice(0, at) });
      next.push({ text: c.newText, correction: c });
      const rest = p.text.slice(at + c.newText.length);
      if (rest) next.push({ text: rest });
    }
    parts = next;
  }
  return (
    <>
      {parts.map((p, i) =>
        p.correction ? (
          <button
            key={i}
            type="button"
            className="correction-mark"
            title={`Changed from "${p.correction.oldText}" by the ${CORRECTION_SOURCE[p.correction.source] ?? p.correction.source}. Click to undo.`}
            onClick={() => p.correction && onUndo(p.correction)}
          >
            {p.text}
          </button>
        ) : (
          <span key={i}>{p.text}</span>
        ),
      )}
    </>
  );
}

function Transcript({ detail, onChanged }: { detail: MeetingDetail_Serialize; onChanged: () => void }) {
  const { toast } = useApp();
  const [target, setTarget] = useState<SpeakerEditTarget | null>(null);
  const [scope, setScope] = useState<"turn" | "all">("all");
  const [name, setName] = useState("");
  const [rememberVoice, setRememberVoice] = useState(true);
  const [assignSpeakerId, setAssignSpeakerId] = useState<string>("");
  const [saving, setSaving] = useState(false);

  const openEditor = (speaker: MeetingSpeaker_Serialize, segment: MeetingSegment_Serialize | null) => {
    setTarget({ speaker, segment });
    setScope(segment ? "turn" : "all");
    setName(defaultDisplayName(speaker.label));
    setAssignSpeakerId("");
    setRememberVoice(!speaker.isSelf && speaker.matchConfidence !== "low");
  };

  const saveEdit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!target || saving) return;
    setSaving(true);
    try {
      if (scope === "turn" && target.segment) {
        const pickedId =
          assignSpeakerId && assignSpeakerId !== "__new__" ? Number(assignSpeakerId) : null;
        const newLabel = pickedId === null ? name.trim() : null;
        if (pickedId === null && !newLabel) {
          toast("Select an existing speaker or type a name.");
          setSaving(false);
          return;
        }
        await commands.reassignMeetingSegment(detail.meeting.id, target.segment.id, pickedId, newLabel);
        toast("Updated this turn.");
      } else {
        if (!name.trim()) {
          toast("Enter a speaker name.");
          setSaving(false);
          return;
        }
        const enrolled = await commands.renameMeetingSpeakerV2(
          target.speaker.id,
          name.trim(),
          rememberVoice,
        );
        toast(
          enrolled
            ? `Saved. Moustache will remember ${name.trim()}'s voice in future meetings.`
            : "Speaker renamed.",
        );
      }
      setTarget(null);
      onChanged();
    } catch (err) {
      toast(formatError(err));
    } finally {
      setSaving(false);
    }
  };

  const applied = (detail.corrections ?? []).filter((c) => c.applied);
  const blocks =
    detail.blocks && detail.blocks.length > 0
      ? detail.blocks
      : detail.segments.map((s) => ({ speakerId: s.speakerId, startMs: s.startMs, endMs: s.endMs, segmentIds: [s.id] }));

  const undoCorrection = async (c: Correction) => {
    try {
      await commands.setMeetingCorrectionApplied(detail.meeting.id, c.id, false);
      onChanged();
    } catch (err) {
      toast(formatError(err));
    }
  };

  if (detail.segments.length === 0) return <div className="empty">This meeting has no transcript.</div>;

  return (
    <div className="stack">
      <div className="card">
        <div className="label">Speakers</div>
        <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
          {detail.speakers.map((sp) => (
            <button
              key={sp.id}
              type="button"
              className={`pill speaker-pill ${sp.matchConfidence === "low" ? "low" : ""}`}
              title={
                sp.matchConfidence === "low"
                  ? "Low confidence match — click to confirm or rename"
                  : sp.isSelf
                    ? "This is you"
                    : "Click to name or edit this speaker"
              }
              onClick={() => openEditor(sp, null)}
            >
              {sp.label}
              {sp.matchConfidence === "low" && (
                <span className="small" style={{ color: "#E89A48", marginLeft: 4 }}>
                  ?
                </span>
              )}
              <Icon name="pencil" size={12} />
            </button>
          ))}
        </div>
        <p className="hint">Click any speaker badge or turn label to fix one turn or rename everyone cleanly.</p>
      </div>
      {applied.length > 0 && (
        <p className="hint">
          {applied.length} automatic {applied.length === 1 ? "correction is" : "corrections are"} underlined. Click
          one to undo it. The original recognizer text is kept.
        </p>
      )}
      <div className="card transcript transcript-primary">
        {blocks.map((block) => {
          const segs = block.segmentIds
            .map((sid) => detail.segments.find((s) => s.id === sid))
            .filter((s): s is MeetingSegment_Serialize => Boolean(s));
          const first = segs[0];
          if (!first) return null;
          const sp = detail.speakers.find((s) => s.id === block.speakerId);
          return (
            <div key={first.id} className={`line ${sp?.isSelf ? "self" : ""}`}>
              <button
                type="button"
                className="who turn-speaker-btn"
                title="Click to fix just this turn or rename speaker"
                onClick={() => sp && openEditor(sp, first)}
              >
                {sp?.label ?? "Unknown"}
                {sp?.matchConfidence === "low" && (
                  <span style={{ color: "#E89A48" }} title="Uncertain speaker match">
                    ?
                  </span>
                )}
              </button>
              <span className="when">{stamp(block.startMs)}</span>
              <div>
                {segs.map((seg, i) => (
                  <span key={seg.id}>
                    {i > 0 ? " " : ""}
                    <CorrectedText
                      text={seg.text}
                      corrections={applied.filter((c) => c.segmentId === seg.id)}
                      onUndo={(c) => void undoCorrection(c)}
                    />
                  </span>
                ))}
              </div>
            </div>
          );
        })}
      </div>

      {target && (
        <Modal
          title={target.segment ? "Fix speaker for this turn or meeting" : `Rename ${target.speaker.label}`}
          onClose={() => setTarget(null)}
        >
          <form className="stack" onSubmit={(e) => void saveEdit(e)}>
            {target.segment && (
              <div className="segmented">
                <button type="button" className={scope === "turn" ? "on" : ""} onClick={() => setScope("turn")}>
                  Change just this turn
                </button>
                <button type="button" className={scope === "all" ? "on" : ""} onClick={() => setScope("all")}>
                  Rename all of {target.speaker.label}
                </button>
              </div>
            )}

            {scope === "turn" && target.segment ? (
              <>
                <div>
                  <label className="label" htmlFor="turn-speaker-select">
                    Move this turn to
                  </label>
                  <select
                    id="turn-speaker-select"
                    className="select"
                    value={assignSpeakerId}
                    onChange={(e) => setAssignSpeakerId(e.target.value)}
                  >
                    <option value="">Choose an option…</option>
                    {detail.speakers
                      .filter((s) => s.id !== target.speaker.id)
                      .map((s) => (
                        <option key={s.id} value={String(s.id)}>
                          {s.label}
                        </option>
                      ))}
                    <option value="__new__">Someone new…</option>
                  </select>
                </div>
                {(assignSpeakerId === "__new__" || assignSpeakerId === "") && (
                  <div>
                    <label className="label" htmlFor="turn-new-speaker">
                      Or type a new speaker name
                    </label>
                    <input
                      id="turn-new-speaker"
                      className="input"
                      value={name}
                      onChange={(e) => {
                        setName(e.target.value);
                        if (assignSpeakerId === "") setAssignSpeakerId("__new__");
                      }}
                      placeholder="Speaker name"
                    />
                  </div>
                )}
              </>
            ) : (
              <>
                <div>
                  <label className="label" htmlFor="rename-speaker-input">
                    Speaker name
                  </label>
                  <input
                    id="rename-speaker-input"
                    className="input"
                    autoFocus
                    value={name}
                    onChange={(e) => setName(e.target.value)}
                    placeholder="e.g. Alex"
                  />
                </div>
                {!target.speaker.isSelf && (
                  <label className="row" style={{ gap: 8, cursor: "pointer" }}>
                    <input
                      type="checkbox"
                      checked={rememberVoice}
                      onChange={(e) => setRememberVoice(e.target.checked)}
                    />
                    <span className="small">
                      Remember this voice for future meetings
                      {target.speaker.matchConfidence === "low"
                        ? " (unchecked because this cluster was uncertain)"
                        : ""}
                    </span>
                  </label>
                )}
              </>
            )}

            <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
              <button type="button" className="btn btn-ghost" onClick={() => setTarget(null)}>
                Cancel
              </button>
              <button type="submit" className="btn btn-primary" disabled={saving}>
                {saving ? "Saving…" : "Save"}
              </button>
            </div>
          </form>
        </Modal>
      )}
    </div>
  );
}

/** Small always-on-top window shown when a call starts. */
export function CallPrompt() {
  const [app, setApp] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    void commands.getDetectedCall().then(setApp);
    const t = window.setTimeout(() => void commands.dismissCallPrompt(), 30_000);
    return () => window.clearTimeout(t);
  }, []);
  return (
    <div className="call-prompt">
      <div className="call-prompt-top">
        <div className="brand-mark" style={{ width: 28, height: 28, borderRadius: 8, flex: "none" }}>
          <img src="/moustache-mark.svg" alt="" style={{ width: 20, height: 20 }} />
        </div>
        <div className="call-prompt-copy">
          <div className="call-prompt-title">Call detected{app ? ` · ${app}` : ""}</div>
          <div className="call-prompt-sub">{error ?? "Start private notes · no bot joins"}</div>
        </div>
        <button
          type="button"
          className="call-prompt-close"
          aria-label="Close"
          onClick={() => void commands.dismissCallPrompt()}
        >
          ×
        </button>
      </div>
      <div className="call-prompt-actions">
        <button
          type="button"
          className="call-prompt-btn ghost"
          onClick={() => void commands.dismissCallPrompt()}
        >
          Not now
        </button>
        <button
          type="button"
          className="call-prompt-btn primary"
          onClick={async () => {
            try {
              await commands.startMeeting("online_call", app);
            } catch (e) {
              setError(formatError(e));
            }
          }}
        >
          Start Notes
        </button>
      </div>
    </div>
  );
}

const CALL_END_GRACE_S = 15;

/** Small always-on-top window shown when the call ended: stop in 15 s unless Keep recording. */
export function CallEndPrompt() {
  const [left, setLeft] = useState(CALL_END_GRACE_S);
  useEffect(() => {
    const t = window.setInterval(() => setLeft((n) => Math.max(0, n - 1)), 1000);
    return () => window.clearInterval(t);
  }, []);
  return (
    <div className="call-prompt">
      <div className="call-prompt-top">
        <div className="brand-mark" style={{ width: 28, height: 28, borderRadius: 8, flex: "none" }}>
          <img src="/moustache-mark.svg" alt="" style={{ width: 20, height: 20 }} />
        </div>
        <div className="call-prompt-copy">
          <div className="call-prompt-title">Meeting ended. Stopping in {left} s.</div>
          <div className="call-prompt-sub">Moustache then writes the notes.</div>
        </div>
      </div>
      <div className="call-prompt-actions">
        <button
          type="button"
          className="call-prompt-btn primary"
          onClick={() => void commands.keepMeetingRecording()}
        >
          Keep recording
        </button>
      </div>
    </div>
  );
}
