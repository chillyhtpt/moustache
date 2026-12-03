use std::sync::Mutex;
use std::sync::atomic::AtomicUsize;

use core_context::MeetingStatus;
use core_voice::{LlmPreset, LlmRequest, LlmResponse, VoiceError};

use super::*;

/// Writes a 16 kHz mono 16-bit WAV.
fn write_wav(path: &Path, samples: &[f32]) {
    let data: Vec<u8> = samples
        .iter()
        .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes())
        .collect();
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&16_000u32.to_le_bytes());
    out.extend_from_slice(&32_000u32.to_le_bytes());
    out.extend_from_slice(&2u16.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    std::fs::write(path, out).expect("write wav");
}

fn tone(secs: f32, amp: f32) -> Vec<f32> {
    (0..(16_000.0 * secs) as usize)
        .map(|i| amp * (std::f32::consts::TAU * 220.0 * i as f32 / 16_000.0).sin())
        .collect()
}

/// Returns "um the Schiphol sorter is ready number N" and counts calls.
/// With `cancel_after`, sets the cancel flag on that call.
struct FakeStt {
    calls: AtomicUsize,
    cancel_after: Option<(usize, Arc<AtomicBool>)>,
    models: Mutex<Vec<SttModelChoice>>,
    /// (sample count, RMS dBFS) of every window handed to the engine.
    inputs: Mutex<Vec<(usize, f32)>>,
}

impl FakeStt {
    fn new() -> Self {
        Self {
            calls: AtomicUsize::new(0),
            cancel_after: None,
            models: Mutex::new(Vec::new()),
            inputs: Mutex::new(Vec::new()),
        }
    }
}

#[async_trait]
impl Transcriber for FakeStt {
    async fn transcribe(
        &self,
        samples_16k: &[f32],
        model: SttModelChoice,
        _request: &SttRequest,
    ) -> Result<String, String> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        self.models.lock().expect("lock").push(model);
        let ms = samples_16k.iter().map(|s| s * s).sum::<f32>() / samples_16k.len().max(1) as f32;
        self.inputs
            .lock()
            .expect("lock")
            .push((samples_16k.len(), 10.0 * ms.max(1e-12).log10()));
        if let Some((at, flag)) = &self.cancel_after
            && n >= *at
        {
            flag.store(true, Ordering::SeqCst);
        }
        let secs = samples_16k.len() / 16_000;
        Ok(format!(
            "um the Schiphol sorter is ready number {n} ({secs} s)"
        ))
    }
}

/// Two voices told apart by loudness: quiet = [1, 0], loud = [0, 1].
struct FakeSpeakers {
    installed: bool,
    turns: Vec<DiarizationTurn>,
}

#[async_trait]
impl SpeakerEngine for FakeSpeakers {
    fn installed(&self) -> bool {
        self.installed
    }

    async fn diarize(&self, _samples: Vec<f32>) -> Result<Vec<DiarizationTurn>, String> {
        Ok(self.turns.clone())
    }

    async fn voiceprint(&self, samples: Vec<f32>) -> Result<Option<Vec<f32>>, String> {
        if samples.is_empty() {
            return Ok(None);
        }
        let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
        Ok(Some(if rms < 0.3 {
            vec![1.0, 0.0]
        } else {
            vec![0.0, 1.0]
        }))
    }
}

struct FakeNotes;

#[async_trait]
impl LlmProvider for FakeNotes {
    fn preset(&self) -> LlmPreset {
        LlmPreset::Local
    }

    async fn complete(&self, request: &LlmRequest) -> Result<LlmResponse, VoiceError> {
        assert!(request.user_text.contains("Schiphol"));
        Ok(LlmResponse {
            text: "- The sorter is ready".into(),
            provider_id: "fake",
            latency_ms: 1,
        })
    }
}

fn turn(a: f32, b: f32, s: i32) -> DiarizationTurn {
    DiarizationTurn {
        start_s: a,
        end_s: b,
        speaker: s,
    }
}

fn request(path: &Path, mode: ImportMode) -> FileImportRequest {
    FileImportRequest {
        path: path.to_path_buf(),
        mode,
        model: SttModelChoice::Auto,
        language: None,
        title: None,
        save: true,
        summarize: true,
        num_speakers: None,
    }
}

#[tokio::test]
async fn recorded_meeting_is_diarized_matched_saved_and_searchable() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("Weekly sync.wav");
    let mut audio = tone(2.0, 0.2);
    audio.extend(tone(2.0, 0.8));
    audio.extend(tone(2.0, 0.2));
    write_wav(&file, &audio);

    let db = ContextDatabase::open_in_memory().expect("db");
    // Enroll "Anna" with the quiet voiceprint from an earlier meeting.
    db.enroll_speaker_profile("Anna", false, &[1.0, 0.0], 4_000)
        .expect("enroll");

    let stt = FakeStt::new();
    let speakers = FakeSpeakers {
        installed: true,
        turns: vec![turn(0.0, 2.0, 0), turn(2.0, 4.0, 1), turn(4.0, 6.0, 0)],
    };
    let scratch = dir.path().join("scratch");
    let ctx = ImportContext {
        db: &db,
        transcriber: &stt,
        speakers: &speakers,
        notes: Some(&FakeNotes),
        vad_model: None,
        scratch_dir: scratch.clone(),
    };
    let mut events = Vec::new();
    let result = run_file_import(
        "job-1",
        &request(&file, ImportMode::Meeting),
        &ctx,
        &AtomicBool::new(false),
        &mut |p| events.push(p),
    )
    .await
    .expect("import");

    assert_eq!(result.title, "Weekly sync");
    assert_eq!(result.speakers, vec!["Anna", "Speaker 1"]);
    assert_eq!(result.lines.len(), 3);
    assert_eq!(result.lines[0].speaker, "Anna");
    assert_eq!(result.lines[1].speaker, "Speaker 1");
    assert_eq!(result.lines[1].start_ms, 2_000);
    // Filler cleaner ran on the transcript.
    assert!(
        result.lines[0].text.starts_with("The Schiphol"),
        "{}",
        result.lines[0].text
    );
    assert_eq!(result.notes.as_deref(), Some("- The sorter is ready"));
    assert!((result.duration_seconds - 6.0).abs() < 0.05);
    assert_eq!(result.model, "parakeet");

    // Saved, searchable, linked to the enrolled profile.
    let id = result.meeting_id.expect("saved");
    let hits = db.list_meetings("schiphol", 10).expect("search");
    assert!(
        hits.iter()
            .any(|m| m.id == id && m.source_kind == "imported_file")
    );
    let detail = db.meeting_detail(id).expect("detail").expect("some");
    assert_eq!(detail.meeting.status, MeetingStatus::Ready);
    assert_eq!(
        detail.meeting.source_file.as_deref(),
        Some("Weekly sync.wav")
    );
    assert!(
        detail
            .speakers
            .iter()
            .any(|s| s.label == "Anna" && s.profile_id.is_some())
    );
    assert_eq!(detail.segments.len(), 3);

    // Progress: increasing percentages, stages in order, ends with Completed.
    let stages: Vec<ImportStage> = events.iter().map(|e| e.stage).collect();
    assert_eq!(stages.first(), Some(&ImportStage::Decoding));
    assert_eq!(stages.last(), Some(&ImportStage::Completed));
    assert!(stages.contains(&ImportStage::DetectingSpeakers));
    assert!(stages.contains(&ImportStage::Summarizing));
    let pct: Vec<f32> = events.iter().map(|e| e.percent).collect();
    assert!(pct.windows(2).all(|w| w[0] <= w[1] + 0.001), "{pct:?}");
    assert_eq!(events.last().and_then(|e| e.meeting_id), Some(id));
    // Scratch audio is gone.
    assert_eq!(
        std::fs::read_dir(&scratch).map(|d| d.count()).unwrap_or(0),
        0
    );
}

#[tokio::test]
async fn voice_memo_uses_lossless_single_window_under_28s_and_routes_zh_to_whisper() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("memo.wav");
    let mut audio = tone(1.5, 0.3);
    audio.extend(vec![0.0; 16_000 * 2]);
    audio.extend(tone(2.0, 0.3));
    write_wav(&file, &audio);
    let db = ContextDatabase::open_in_memory().expect("db");
    let stt = FakeStt::new();
    let speakers = FakeSpeakers {
        installed: false,
        turns: Vec::new(),
    };
    let ctx = ImportContext {
        db: &db,
        transcriber: &stt,
        speakers: &speakers,
        notes: None,
        vad_model: None,
        scratch_dir: dir.path().join("scratch"),
    };
    let mut req = request(&file, ImportMode::Memo);
    req.language = Some("zh".into());
    req.title = Some("Lecture".into());
    let result = run_file_import("job-2", &req, &ctx, &AtomicBool::new(false), &mut |_| {})
        .await
        .expect("memo");
    // 5.5 s <= 28 s threshold must stay intact as 1 lossless window covering all pauses.
    assert_eq!(result.lines.len(), 1);
    assert_eq!(result.speakers, vec!["Speaker"]);
    assert_eq!(result.lines[0].start_ms, 0);
    assert!(result.lines[0].end_ms >= 5_400);
    assert_eq!(result.title, "Lecture");
    assert!(result.notes.is_none());
    // Chinese routes Auto to Whisper.
    assert_eq!(result.model, "whisper");
    assert!(
        stt.models
            .lock()
            .expect("lock")
            .iter()
            .all(|m| *m == SttModelChoice::Whisper)
    );
}

#[tokio::test]
async fn sparse_ten_minute_memo_skips_dead_air_and_keeps_utterances_padded() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("sparse-10min.wav");
    // 10 min timeline: dead air except five quiet 1.5 s utterances (about -37 to -43 dBFS).
    let mut audio = vec![0.0f32; 16_000 * 600];
    let starts = [20.0f32, 150.0, 300.0, 450.0, 560.0];
    let amps = [0.02f32, 0.01, 0.02, 0.012, 0.015];
    for (s, a) in starts.iter().zip(amps) {
        let off = (*s * 16_000.0) as usize;
        let utt = tone(1.5, a);
        audio[off..off + utt.len()].copy_from_slice(&utt);
    }
    write_wav(&file, &audio);
    let db = ContextDatabase::open_in_memory().expect("db");
    let stt = FakeStt::new();
    let speakers = FakeSpeakers {
        installed: false,
        turns: Vec::new(),
    };
    let ctx = ImportContext {
        db: &db,
        transcriber: &stt,
        speakers: &speakers,
        notes: None,
        vad_model: None,
        scratch_dir: dir.path().join("scratch"),
    };
    let req = request(&file, ImportMode::Memo);
    let result = run_file_import(
        "job-sparse",
        &req,
        &ctx,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .await
    .expect("sparse memo");
    let inputs = stt.inputs.lock().expect("lock").clone();
    assert!(
        inputs.len() <= 6,
        "expected <= 6 windows, got {}",
        inputs.len()
    );
    assert!(
        inputs.iter().all(|(len, _)| *len <= 16_000 * 25),
        "every window must be <= 25 s"
    );
    // Each window is gain-normalized on its own: quiet utterances are lifted (not left at -37 dBFS).
    assert!(
        inputs.iter().all(|(_, rms)| *rms > -32.0),
        "windows: {inputs:?}"
    );
    for s in starts {
        let a = (s * 1000.0) as i64;
        let b = a + 1_500;
        let covered = result
            .lines
            .iter()
            .any(|l| l.start_ms <= a - 600 && l.end_ms >= b + 600);
        assert!(
            covered,
            "utterance at {s} s lacks 600 ms padding in any line"
        );
    }
}

#[tokio::test]
async fn voice_memo_137s_produces_around_6_lossless_windows_covering_100_percent() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("memo-2m17s.wav");
    // 137 s timeline: quiet opening (-26 dBFS / 0.07 amplitude) followed by alternating
    // active segments and 1.2 s pauses so zero pauses drop speech.
    let mut audio = tone(13.0, 0.07);
    let mut remaining_s = 124.0f32;
    while remaining_s > 0.0 {
        audio.extend(vec![0.0; 16_000]); // 1.0 s pause
        let speech_s = (remaining_s - 1.0).clamp(0.0, 9.0);
        if speech_s > 0.0 {
            audio.extend(tone(speech_s, 0.12));
        }
        remaining_s -= 1.0 + speech_s;
    }
    audio.truncate(16_000 * 137);
    write_wav(&file, &audio);

    let db = ContextDatabase::open_in_memory().expect("db");
    let stt = FakeStt::new();
    let speakers = FakeSpeakers {
        installed: false,
        turns: Vec::new(),
    };
    let ctx = ImportContext {
        db: &db,
        transcriber: &stt,
        speakers: &speakers,
        notes: None,
        vad_model: None,
        scratch_dir: dir.path().join("scratch"),
    };
    let req = request(&file, ImportMode::Memo);
    let result = run_file_import("job-137s", &req, &ctx, &AtomicBool::new(false), &mut |_| {})
        .await
        .expect("137s memo");
    assert!(
        (5..=7).contains(&result.lines.len()),
        "2m17s memo should yield ~6 lossless windows, got {}",
        result.lines.len()
    );
    assert_eq!(result.lines[0].start_ms, 0);
    assert!(
        result.lines.last().map(|l| l.end_ms).unwrap_or(0) >= 136_500,
        "final window must cover through the end of 137s clip"
    );
}

#[tokio::test]
async fn cancel_mid_job_saves_nothing_and_cleans_scratch() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("long.wav");
    // 64 s > 28 s guarantees at least 3 lossless windows so cancelling after chunk 2 aborts early.
    let mut audio = Vec::new();
    for _ in 0..32 {
        audio.extend(tone(1.0, 0.3));
        audio.extend(vec![0.0; 16_000]);
    }
    write_wav(&file, &audio);
    let db = ContextDatabase::open_in_memory().expect("db");
    let cancel = Arc::new(AtomicBool::new(false));
    let stt = FakeStt {
        cancel_after: Some((2, Arc::clone(&cancel))),
        ..FakeStt::new()
    };
    let speakers = FakeSpeakers {
        installed: false,
        turns: Vec::new(),
    };
    let scratch = dir.path().join("scratch");
    let ctx = ImportContext {
        db: &db,
        transcriber: &stt,
        speakers: &speakers,
        notes: None,
        vad_model: None,
        scratch_dir: scratch.clone(),
    };
    let mut last = None;
    let res = run_file_import(
        "job-3",
        &request(&file, ImportMode::Memo),
        &ctx,
        &cancel,
        &mut |p| last = Some(p.stage),
    )
    .await;
    assert!(matches!(res, Err(ImportError::Cancelled)));
    assert_eq!(last, Some(ImportStage::Cancelled));
    assert_eq!(stt.calls.load(Ordering::SeqCst), 2, "stops between chunks");
    assert!(db.list_meetings("", 10).expect("list").is_empty());
    assert_eq!(std::fs::read_dir(&scratch).expect("ls").count(), 0);
}

#[tokio::test]
async fn meeting_mode_without_pack_asks_for_it() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("a.wav");
    write_wav(&file, &tone(1.0, 0.3));
    let db = ContextDatabase::open_in_memory().expect("db");
    let stt = FakeStt::new();
    let speakers = FakeSpeakers {
        installed: false,
        turns: Vec::new(),
    };
    let ctx = ImportContext {
        db: &db,
        transcriber: &stt,
        speakers: &speakers,
        notes: None,
        vad_model: None,
        scratch_dir: dir.path().join("s"),
    };
    let mut failed = None;
    let res = run_file_import(
        "job-4",
        &request(&file, ImportMode::Meeting),
        &ctx,
        &AtomicBool::new(false),
        &mut |p| failed = p.message,
    )
    .await;
    assert!(matches!(res, Err(ImportError::MeetingPackMissing)));
    assert!(failed.unwrap_or_default().contains("Meeting Notes Pack"));
}

#[test]
fn pieces_join_short_gaps_and_split_long_turns() {
    let p = plan_pieces(&[
        turn(0.0, 3.0, 0),
        turn(3.4, 6.0, 0),
        turn(6.0, 8.0, 1),
        turn(8.0, 70.0, 0),
    ]);
    assert_eq!(
        p[0],
        Piece {
            start_s: 0.0,
            end_s: 6.0,
            cluster: 0
        }
    );
    assert_eq!(p[1].cluster, 1);
    // Long turns are split later by the window planner, not here.
    assert_eq!(p.len(), 3);
    assert_eq!(p.last().map(|x| x.end_s), Some(70.0));
}

#[test]
fn auto_model_routing() {
    assert_eq!(SttModelChoice::Auto.resolve(None), SttModelChoice::Parakeet);
    assert_eq!(
        SttModelChoice::Auto.resolve(Some("nl")),
        SttModelChoice::Parakeet
    );
    assert_eq!(
        SttModelChoice::Auto.resolve(Some("zh")),
        SttModelChoice::Whisper
    );
    assert_eq!(
        SttModelChoice::Whisper.resolve(Some("en")),
        SttModelChoice::Whisper
    );
    assert_eq!(
        SttModelChoice::Parakeet.resolve(Some("zh")),
        SttModelChoice::Parakeet
    );
    assert_eq!(
        default_title(Path::new("C:/x/Team call 3.mp4")),
        "Team call 3"
    );
}

#[tokio::test]
async fn non_silent_track_falls_back_to_speaker_1_when_diarizer_returns_empty() {
    let dir = tempfile::tempdir().expect("dir");
    let file = dir.path().join("remote-call.wav");
    write_wav(&file, &tone(2.5, 0.25));

    let db = ContextDatabase::open_in_memory().expect("db");
    let stt = FakeStt::new();
    let speakers = FakeSpeakers {
        installed: true,
        turns: Vec::new(),
    };
    let ctx = ImportContext {
        db: &db,
        transcriber: &stt,
        speakers: &speakers,
        notes: None,
        vad_model: None,
        scratch_dir: dir.path().join("scratch"),
    };
    let result = run_file_import(
        "job-fallback",
        &request(&file, ImportMode::Meeting),
        &ctx,
        &AtomicBool::new(false),
        &mut |_| {},
    )
    .await
    .expect("import with vad fallback");

    assert_eq!(result.speakers, vec!["Speaker 1"]);
    assert!(
        !result.lines.is_empty(),
        "non-silent audio must not be dropped"
    );
    assert_eq!(result.lines[0].speaker, "Speaker 1");
}
