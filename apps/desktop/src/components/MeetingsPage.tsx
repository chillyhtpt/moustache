import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  type ActiveMeetingInfo_Serialize,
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
import { CopyButton, Icon } from "./ui";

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

  useEffect(() => {
    void commands.getActiveMeeting().then(setActive);
    void commands.meetingPackInstalled().then(setPackReady);
    const un = events.meetingStateEvent.listen((ev) => setActive(ev.payload));
    return () => {
      void un.then((f) => f());
    };
  }, []);

  const start = async (mode: MeetingMode) => {
    setChoosing(false);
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
      if (id !== null) setOpenId(id);
    } catch (e) {
      toast(formatError(e));
    }
  };

  if (active) return <LiveMeeting info={active} onStop={stop} />;
  if (openId !== null) return <MeetingDetail id={openId} onBack={() => setOpenId(null)} />;

  return (
    <div className="page">
      <div className="page-head row-between" style={{ alignItems: "flex-end" }}>
        <div>
          <h1 className="page-title">Meetings</h1>
          <p className="page-sub">Notes and a transcript of your calls and meetings. No bot joins the call.</p>
        </div>
        <div className="row" style={{ gap: 8 }}>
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
      <ImportProgressCard onOpenMeeting={setOpenId} />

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

      <MeetingList onOpen={setOpenId} />
    </div>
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
      <div className="row-between" style={{ marginTop: 8 }}>
        <h2 className="section-title" style={{ margin: 0 }}>
          Your meetings
        </h2>
        <div style={{ position: "relative", width: 260 }}>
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

function LiveMeeting({ info, onStop }: { info: ActiveMeetingInfo_Serialize; onStop: () => void }) {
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
        </div>
        <button type="button" className="btn btn-primary" onClick={onStop}>
          <Icon name="stop" size={16} />
          Stop and write notes
        </button>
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

function MeetingDetail({ id, onBack }: { id: number; onBack: () => void }) {
  const { toast } = useApp();
  const [detail, setDetail] = useState<MeetingDetail_Serialize | null>(null);
  const [tab, setTab] = useState<"notes" | "transcript">("notes");
  const [title, setTitle] = useState("");
  const [notes, setNotes] = useState("");
  const [busy, setBusy] = useState(false);

  const load = useCallback(async () => {
    const d = await commands.getMeeting(id);
    setDetail(d);
    if (d) {
      setTitle(d.meeting.title);
      setNotes(d.userNotes);
    }
  }, [id]);

  useEffect(() => {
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

  if (!detail) return <div className="page" />;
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

  return (
    <div className="page">
      <button type="button" className="btn btn-ghost btn-sm" onClick={onBack} style={{ marginBottom: 12 }}>
        &larr; All meetings
      </button>
      <div className="page-head row-between" style={{ alignItems: "flex-start" }}>
        <div style={{ flex: 1, minWidth: 0 }}>
          <input
            className="title-input"
            value={title}
            aria-label="Meeting title"
            onChange={(e) => setTitle(e.target.value)}
            onBlur={() => title.trim() && title !== m.title && void commands.renameMeeting(id, title)}
          />
          <div className="row" style={{ gap: 6, marginTop: 6 }}>
            <span className="pill">{m.sourceKind === "imported_file" ? "Imported recording" : modeLabel(m.mode)}</span>
            {m.sourceFile && <span className="pill">{m.sourceFile}</span>}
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
          <div className="card">
            <div className="row-between">
              <h3 className="card-title">Meeting notes</h3>
              <button type="button" className="btn btn-sm" onClick={regenerate} disabled={busy || m.status === "refining"}>
                <Icon name="spark" size={14} />
                {busy ? "Writing..." : detail.aiNotes ? "Write again" : "Write notes"}
              </button>
            </div>
            {detail.aiNotes ? (
              <div className="notes-text">{detail.aiNotes}</div>
            ) : (
              <p className="muted small" style={{ marginTop: 8 }}>
                {m.status === "refining"
                  ? "Moustache is sorting the speakers and writing your notes."
                  : "No AI notes yet. Turn on AI Polish in Settings, then click Write notes."}
              </p>
            )}
          </div>
          <div className="card">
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
          </div>
        </div>
      ) : (
        <Transcript detail={detail} onChanged={load} />
      )}
    </div>
  );
}

function Transcript({ detail, onChanged }: { detail: MeetingDetail_Serialize; onChanged: () => void }) {
  const { toast } = useApp();
  const [editing, setEditing] = useState<number | null>(null);
  const [name, setName] = useState("");

  const rename = async (sp: MeetingSpeaker_Serialize) => {
    try {
      const enrolled = await commands.renameMeetingSpeaker(sp.id, name);
      setEditing(null);
      toast(enrolled ? `Saved. Moustache will recognise ${name.trim()} in later meetings.` : "Saved.");
      onChanged();
    } catch (e) {
      toast(formatError(e));
    }
  };

  if (detail.segments.length === 0) return <div className="empty">This meeting has no transcript.</div>;

  return (
    <div className="stack">
      <div className="card">
        <div className="label">Speakers</div>
        <div className="row" style={{ flexWrap: "wrap", gap: 8 }}>
          {detail.speakers.map((sp) =>
            editing === sp.id ? (
              <form
                key={sp.id}
                className="row"
                style={{ gap: 6 }}
                onSubmit={(e) => {
                  e.preventDefault();
                  if (name.trim()) void rename(sp);
                }}
              >
                <input
                  className="input"
                  style={{ width: 160 }}
                  value={name}
                  autoFocus
                  onChange={(e) => setName(e.target.value)}
                  aria-label="Speaker name"
                />
                <button type="submit" className="btn btn-sm btn-primary" disabled={!name.trim()}>
                  Save
                </button>
                <button type="button" className="btn btn-sm btn-ghost" onClick={() => setEditing(null)}>
                  Cancel
                </button>
              </form>
            ) : (
              <button
                key={sp.id}
                type="button"
                className="pill speaker-pill"
                title={sp.isSelf ? "This is you" : "Click to name this voice"}
                onClick={() => {
                  setEditing(sp.id);
                  setName(sp.label.startsWith("Speaker ") || sp.label === "Others" ? "" : sp.label);
                }}
              >
                {sp.label}
                {!sp.isSelf && <Icon name="pencil" size={12} />}
              </button>
            ),
          )}
        </div>
        <p className="hint">Name a voice once. Moustache recognises it in your next meetings.</p>
      </div>
      <div className="card transcript">
        {detail.segments.map((seg) => {
          const sp = detail.speakers.find((s) => s.id === seg.speakerId);
          return (
            <div key={seg.id} className={`line ${sp?.isSelf ? "self" : ""}`}>
              <span className="who">{sp?.label ?? "Unknown"}</span>
              <span className="when">{stamp(seg.startMs)}</span>
              <div>{seg.text}</div>
            </div>
          );
        })}
      </div>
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
      <div className="row" style={{ gap: 10 }}>
        <div className="brand-mark" style={{ width: 30, height: 30, borderRadius: 8 }}>
          <img src="/moustache-mark.svg" alt="" style={{ width: 22, height: 22 }} />
        </div>
        <div style={{ fontWeight: 600 }}>Call detected{app ? ` in ${app}` : ""}</div>
      </div>
      <div className="small muted" style={{ margin: "6px 0 12px" }}>
        {error ?? "Start taking notes? No bot joins the call."}
      </div>
      <div className="row" style={{ justifyContent: "flex-end", gap: 8 }}>
        <button type="button" className="btn btn-sm btn-ghost" onClick={() => void commands.dismissCallPrompt()}>
          Not now
        </button>
        <button
          type="button"
          className="btn btn-sm btn-primary"
          onClick={async () => {
            try {
              await commands.startMeeting("online_call", app);
            } catch (e) {
              setError(formatError(e));
            }
          }}
        >
          Take notes
        </button>
      </div>
    </div>
  );
}
