//! Pure decode-window planner for long and sparse file imports.
//!
//! Input is one [`FrameFeature`] per 512-sample frame (32 ms at 16 kHz): the frame
//! RMS in dBFS and a VAD speech probability. The planner has no I/O and no models,
//! so it is unit tested with synthetic features.
//!
//! Rules:
//! - A frame is *inactive* when RMS < -50 dBFS AND VAD probability < 0.15.
//! - A run of inactive frames longer than 3.0 s is a dead-air gap. Only the interior
//!   of the gap is skipped. 600 ms of pre-roll and post-roll stay around the audio
//!   on both sides of the gap. A leading or trailing gap keeps 600 ms next to the
//!   audio only.
//! - Kept audio is cut into windows of at most 25 s. Cuts prefer the centre of the
//!   longest pause of at least 352 ms, searched between 12 s and 25 s after the
//!   window start. Without such a pause the quietest frame is used and the window
//!   is marked `split_mid_thought`.
//! - Pauses shorter than 3.0 s are never skipped, so natural in-sentence pauses
//!   stay inside one region.

pub const PLAN_FRAME_SAMPLES: usize = 512;
const SAMPLE_RATE: usize = 16_000;
const DEAD_GAP_MIN_SAMPLES: usize = SAMPLE_RATE * 3;
const DEAD_GAP_RMS_DBFS: f32 = -50.0;
const DEAD_GAP_VAD_PROB: f32 = 0.15;
const PAD_SAMPLES: usize = SAMPLE_RATE * 6 / 10;
const MAX_WINDOW_SAMPLES: usize = SAMPLE_RATE * 25;
const EARLIEST_SPLIT_SAMPLES: usize = SAMPLE_RATE * 12;
/// 11 frames = 352 ms, the minimum pause that counts as a clean split point.
const MIN_PAUSE_FRAMES: usize = 11;

/// Per-frame features used by the planner.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FrameFeature {
    /// Frame RMS in dBFS (`-120.0` for silence).
    pub rms_dbfs: f32,
    /// VAD speech probability in `[0.0, 1.0]`. Use `1.0` or `0.0` when only a
    /// boolean VAD decision is available.
    pub vad_prob: f32,
}

/// A decode window in 16 kHz sample indices, `start..end` (end exclusive).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedWindow {
    pub start_sample: usize,
    pub end_sample: usize,
    /// True when the window ends without a clean pause (cut inside speech).
    pub split_mid_thought: bool,
}

/// Computes [`FrameFeature`] values for a 16 kHz buffer. `is_speech` returns the VAD
/// decision for one 512-sample frame. The last partial frame uses `is_speech` too.
pub fn frame_features(
    samples_16k: &[f32],
    mut is_speech: impl FnMut(&[f32]) -> bool,
) -> Vec<FrameFeature> {
    let mut out = Vec::with_capacity(samples_16k.len() / PLAN_FRAME_SAMPLES + 1);
    for frame in samples_16k.chunks(PLAN_FRAME_SAMPLES) {
        out.push(feature_of(frame, is_speech(frame)));
    }
    out
}

/// Builds one feature from a frame and its VAD decision.
pub fn feature_of(frame: &[f32], speech: bool) -> FrameFeature {
    FrameFeature {
        rms_dbfs: rms_dbfs(frame),
        vad_prob: if speech { 1.0 } else { 0.0 },
    }
}

fn rms_dbfs(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return -120.0;
    }
    let sum_sq: f64 = frame.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    let rms = (sum_sq / frame.len() as f64).sqrt() as f32;
    if rms <= 1e-6 {
        -120.0
    } else {
        20.0 * rms.log10()
    }
}

fn is_inactive(f: &FrameFeature) -> bool {
    f.rms_dbfs < DEAD_GAP_RMS_DBFS && f.vad_prob < DEAD_GAP_VAD_PROB
}

/// Plans decode windows for `total_samples` of 16 kHz audio described by `features`
/// (one entry per 512-sample frame, the last frame may be partial).
pub fn plan_decode_windows(features: &[FrameFeature], total_samples: usize) -> Vec<PlannedWindow> {
    let frame_count = total_samples.div_ceil(PLAN_FRAME_SAMPLES);
    let inactive: Vec<bool> = (0..frame_count)
        .map(|i| features.get(i).is_none_or(is_inactive))
        .collect();

    let skips = dead_air_skips(&inactive, total_samples);
    let mut windows = Vec::new();
    let mut cursor = 0usize;
    let mut kept: Vec<(usize, usize)> = Vec::new();
    for (s, e) in skips {
        if s > cursor {
            kept.push((cursor, s));
        }
        cursor = cursor.max(e);
    }
    if cursor < total_samples {
        kept.push((cursor, total_samples));
    }
    for (start, end) in kept {
        split_region(start, end, features, &mut windows);
    }
    windows
}

/// Returns the interior sample ranges of dead-air gaps to skip.
fn dead_air_skips(inactive: &[bool], total_samples: usize) -> Vec<(usize, usize)> {
    let mut skips = Vec::new();
    let mut i = 0usize;
    while i < inactive.len() {
        if !inactive[i] {
            i += 1;
            continue;
        }
        let run_start = i;
        while i < inactive.len() && inactive[i] {
            i += 1;
        }
        let gap_start = run_start * PLAN_FRAME_SAMPLES;
        let gap_end = (i * PLAN_FRAME_SAMPLES).min(total_samples);
        if gap_end.saturating_sub(gap_start) <= DEAD_GAP_MIN_SAMPLES {
            continue;
        }
        let skip_start = if run_start == 0 {
            0
        } else {
            gap_start + PAD_SAMPLES
        };
        let skip_end = if gap_end >= total_samples {
            total_samples
        } else {
            gap_end.saturating_sub(PAD_SAMPLES)
        };
        if skip_end > skip_start {
            skips.push((skip_start, skip_end));
        }
    }
    skips
}

fn split_region(start: usize, end: usize, features: &[FrameFeature], out: &mut Vec<PlannedWindow>) {
    let mut cur = start;
    while end - cur > MAX_WINDOW_SAMPLES {
        let (split, mid_thought) = find_split(cur, end, features);
        out.push(PlannedWindow {
            start_sample: cur,
            end_sample: split,
            split_mid_thought: mid_thought,
        });
        cur = split;
    }
    out.push(PlannedWindow {
        start_sample: cur,
        end_sample: end,
        split_mid_thought: false,
    });
}

/// Finds the cut point for a window that starts at `cur` inside a region ending at `end`.
fn find_split(cur: usize, end: usize, features: &[FrameFeature]) -> (usize, bool) {
    let lo = cur + EARLIEST_SPLIT_SAMPLES;
    let hi = (cur + MAX_WINDOW_SAMPLES).min(end - 1);
    let first = lo / PLAN_FRAME_SAMPLES;
    let last = hi / PLAN_FRAME_SAMPLES;

    // Longest run of inactive frames (a pause) inside the search range.
    let mut best: Option<(usize, usize, f32)> = None; // (start, end_exclusive, min rms)
    let mut i = first;
    while i < last {
        if !features.get(i).is_some_and(is_inactive) {
            i += 1;
            continue;
        }
        let run_start = i;
        let mut min_rms = f32::MAX;
        while i < last && features.get(i).is_some_and(is_inactive) {
            min_rms = min_rms.min(features[i].rms_dbfs);
            i += 1;
        }
        let len = i - run_start;
        let better = match best {
            None => true,
            Some((bs, be, bmin)) => {
                let blen = be - bs;
                len > blen || (len == blen && min_rms <= bmin)
            }
        };
        if len >= MIN_PAUSE_FRAMES && better {
            best = Some((run_start, i, min_rms));
        }
    }
    if let Some((s, e, _)) = best {
        let mid = (s + e) / 2 * PLAN_FRAME_SAMPLES;
        return (mid.clamp(cur + 1, end - 1), false);
    }

    // No clean pause: cut at the quietest frame in the range.
    let quietest = (first..=last.min(features.len().saturating_sub(1)))
        .min_by(|&a, &b| features[a].rms_dbfs.total_cmp(&features[b].rms_dbfs))
        .unwrap_or(last);
    (
        (quietest * PLAN_FRAME_SAMPLES).clamp(cur + 1, end - 1),
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOUD: FrameFeature = FrameFeature {
        rms_dbfs: -20.0,
        vad_prob: 1.0,
    };
    const DEAD: FrameFeature = FrameFeature {
        rms_dbfs: -90.0,
        vad_prob: 0.0,
    };

    fn secs(s: f32) -> usize {
        (s * SAMPLE_RATE as f32) as usize
    }

    /// Builds features for `total` samples; `active` ranges are loud, the rest dead.
    fn features_with(total: usize, active: &[(usize, usize)]) -> Vec<FrameFeature> {
        let n = total.div_ceil(PLAN_FRAME_SAMPLES);
        (0..n)
            .map(|i| {
                let s = i * PLAN_FRAME_SAMPLES;
                if active
                    .iter()
                    .any(|&(a, b)| s < b && s + PLAN_FRAME_SAMPLES > a)
                {
                    LOUD
                } else {
                    DEAD
                }
            })
            .collect()
    }

    #[test]
    fn all_dead_air_plans_no_windows() {
        let total = secs(60.0);
        assert!(plan_decode_windows(&features_with(total, &[]), total).is_empty());
    }

    #[test]
    fn short_continuous_speech_is_one_window() {
        let total = secs(10.0);
        let w = plan_decode_windows(&features_with(total, &[(0, total)]), total);
        assert_eq!(
            w,
            vec![PlannedWindow {
                start_sample: 0,
                end_sample: total,
                split_mid_thought: false
            }]
        );
    }

    #[test]
    fn short_pause_is_not_skipped() {
        // 2 s pause inside a 6 s span: must stay in one window.
        let total = secs(6.0);
        let feats = features_with(total, &[(0, secs(2.0)), (secs(4.0), total)]);
        let w = plan_decode_windows(&feats, total);
        assert_eq!(w.len(), 1);
        assert_eq!(w[0].start_sample, 0);
        assert_eq!(w[0].end_sample, total);
    }

    #[test]
    fn sparse_file_keeps_padded_utterances_only() {
        let total = secs(600.0);
        let starts = [30.0f32, 150.0, 300.0, 420.0, 540.0];
        let active: Vec<(usize, usize)> =
            starts.iter().map(|&s| (secs(s), secs(s + 1.5))).collect();
        let windows = plan_decode_windows(&features_with(total, &active), total);
        assert!(windows.len() <= 6, "got {} windows", windows.len());
        for &(a, b) in &active {
            let inside = windows
                .iter()
                .any(|w| w.start_sample + PAD_SAMPLES <= a && b + PAD_SAMPLES <= w.end_sample);
            assert!(inside, "utterance {a}..{b} lacks 600 ms padding");
        }
        // No window may be longer than 25 s.
        assert!(
            windows
                .iter()
                .all(|w| w.end_sample - w.start_sample <= MAX_WINDOW_SAMPLES)
        );
    }

    #[test]
    fn long_speech_is_split_at_pauses_within_25_seconds() {
        // 60 s of speech with a 0.5 s pause every 10 s.
        let total = secs(60.0);
        let mut feats = features_with(total, &[(0, total)]);
        for k in 1..6 {
            let centre = secs(10.0 * k as f32);
            for f in feats
                .iter_mut()
                .skip(centre / PLAN_FRAME_SAMPLES - 8)
                .take(16)
            {
                *f = DEAD;
            }
        }
        let windows = plan_decode_windows(&feats, total);
        assert!(windows.len() >= 3);
        assert!(
            windows
                .iter()
                .all(|w| w.end_sample - w.start_sample <= MAX_WINDOW_SAMPLES)
        );
        assert_eq!(windows.first().map(|w| w.start_sample), Some(0));
        assert_eq!(windows.last().map(|w| w.end_sample), Some(total));
        for pair in windows.windows(2) {
            assert_eq!(pair[0].end_sample, pair[1].start_sample);
            assert!(!pair[0].split_mid_thought, "cut must land on a pause");
        }
    }

    #[test]
    fn continuous_speech_without_pauses_is_cut_mid_thought() {
        let total = secs(60.0);
        let windows = plan_decode_windows(&features_with(total, &[(0, total)]), total);
        assert!(windows.len() >= 2);
        assert!(windows[0].split_mid_thought);
        assert!(
            windows
                .iter()
                .all(|w| w.end_sample - w.start_sample <= MAX_WINDOW_SAMPLES)
        );
    }

    #[test]
    fn frame_features_marks_quiet_frames_as_inactive() {
        let loud = vec![0.5f32; PLAN_FRAME_SAMPLES];
        let quiet = vec![0.0001f32; PLAN_FRAME_SAMPLES];
        let feats = frame_features(&[loud, quiet].concat(), |_| false);
        assert_eq!(feats.len(), 2);
        assert!(feats[0].rms_dbfs > -10.0);
        assert!(is_inactive(&feats[1]));
        assert!(!is_inactive(&feats[0]));
    }
}
