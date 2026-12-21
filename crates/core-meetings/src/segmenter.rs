//! Splits one continuous 16 kHz meeting stream into speech segments for live
//! transcription. It is fed 512-sample frames with a speech decision per frame
//! (Silero VAD, or an energy check when the VAD model is missing).

pub const FRAME: usize = 512;
const SAMPLE_RATE: usize = 16_000;
/// Audio kept before the first speech frame so the first word is not cut.
const PRE_ROLL_FRAMES: usize = 10; // ~320 ms
/// Silence kept after the last speech frame so the last word is not cut.
const TAIL_KEEP_FRAMES: usize = 10; // ~320 ms
/// Silence that ends a segment.
const HANGOVER_FRAMES: usize = 22; // ~700 ms
/// Segments with less speech than this are dropped (coughs, clicks). Short
/// replies such as "yes" or "okay" stay above it.
const MIN_SPEECH_FRAMES: usize = 8; // ~256 ms
/// After this length a segment ends at the first non-speech frame (a gap between
/// words), so the live transcript keeps moving without a cut inside a word.
const SOFT_MAX_SEGMENT_FRAMES: usize = 469; // ~15 s
/// Without any non-speech frame a segment is cut at this length, at the quietest
/// frame of the last [`CUT_SEARCH_FRAMES`]. The audio after the cut starts the next segment.
const HARD_MAX_SEGMENT_FRAMES: usize = 938; // ~30 s
const CUT_SEARCH_FRAMES: usize = 47; // ~1.5 s

#[derive(Debug, Clone, PartialEq)]
pub struct SpeechSegment {
    pub start_ms: i64,
    pub end_ms: i64,
    pub samples: Vec<f32>,
}

#[derive(Debug, Default)]
pub struct Segmenter {
    /// Frames since the stream started.
    frame_index: usize,
    pre_roll: std::collections::VecDeque<Vec<f32>>,
    current: Vec<f32>,
    /// Speech decision and energy of every frame in `current`.
    flags: Vec<bool>,
    energies: Vec<f32>,
    start_frame: usize,
    speech_frames: usize,
    silence_run: usize,
    in_segment: bool,
}

fn frames_to_ms(frames: usize) -> i64 {
    (frames * FRAME * 1000 / SAMPLE_RATE) as i64
}

fn frame_energy(frame: &[f32]) -> f32 {
    if frame.is_empty() {
        return 0.0;
    }
    frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32
}

/// Energy-based speech decision, used when Silero VAD is unavailable.
pub fn energy_is_speech(frame: &[f32]) -> bool {
    if frame.is_empty() {
        return false;
    }
    frame_energy(frame).sqrt() > 0.012
}

impl Segmenter {
    pub fn new() -> Self {
        Self::default()
    }

    fn reset_segment(&mut self) {
        self.current.clear();
        self.flags.clear();
        self.energies.clear();
        self.in_segment = false;
        self.speech_frames = 0;
        self.silence_run = 0;
    }

    /// Ends the open segment. Trailing silence beyond [`TAIL_KEEP_FRAMES`] is trimmed.
    fn finish(&mut self) -> Option<SpeechSegment> {
        let enough = self.speech_frames >= MIN_SPEECH_FRAMES;
        let frames = self.flags.len();
        let keep_frames = frames.saturating_sub(self.silence_run.saturating_sub(TAIL_KEEP_FRAMES));
        let mut samples = std::mem::take(&mut self.current);
        let start = self.start_frame;
        self.reset_segment();
        if !enough {
            return None;
        }
        samples.truncate(keep_frames * FRAME);
        Some(SpeechSegment {
            start_ms: frames_to_ms(start),
            end_ms: frames_to_ms(start + keep_frames),
            samples,
        })
    }

    /// Cuts the open segment after frame `cut` (index into the segment) and keeps
    /// the frames after it as the start of the next segment.
    fn split_at(&mut self, cut: usize) -> Option<SpeechSegment> {
        let head_frames = cut + 1;
        let tail_samples = self.current.split_off(head_frames * FRAME);
        let tail_flags = self.flags.split_off(head_frames);
        let tail_energies = self.energies.split_off(head_frames);
        let head_speech = self.flags.iter().filter(|f| **f).count();
        let samples = std::mem::take(&mut self.current);
        let start = self.start_frame;

        self.current = tail_samples;
        self.speech_frames = tail_flags.iter().filter(|f| **f).count();
        self.silence_run = tail_flags.iter().rev().take_while(|f| !**f).count();
        self.flags = tail_flags;
        self.energies = tail_energies;
        self.start_frame = start + head_frames;
        self.in_segment = !self.flags.is_empty();

        (head_speech >= MIN_SPEECH_FRAMES).then(|| SpeechSegment {
            start_ms: frames_to_ms(start),
            end_ms: frames_to_ms(start + head_frames),
            samples,
        })
    }

    /// Index of the quietest frame in the last [`CUT_SEARCH_FRAMES`] of the segment.
    fn quietest_recent_frame(&self) -> usize {
        let n = self.energies.len();
        let from = n.saturating_sub(CUT_SEARCH_FRAMES);
        (from..n)
            .min_by(|a, b| self.energies[*a].total_cmp(&self.energies[*b]))
            .unwrap_or(n.saturating_sub(1))
    }

    /// Feeds one 512-sample frame. Returns a finished segment when one ends.
    pub fn push(&mut self, frame: &[f32], is_speech: bool) -> Option<SpeechSegment> {
        let index = self.frame_index;
        self.frame_index += 1;
        if !self.in_segment {
            if is_speech {
                self.in_segment = true;
                self.start_frame = index - self.pre_roll.len();
                for f in self.pre_roll.drain(..) {
                    self.energies.push(frame_energy(&f));
                    self.flags.push(false);
                    self.current.extend_from_slice(&f);
                }
                self.current.extend_from_slice(frame);
                self.flags.push(true);
                self.energies.push(frame_energy(frame));
                self.speech_frames = 1;
                self.silence_run = 0;
            } else {
                self.pre_roll.push_back(frame.to_vec());
                if self.pre_roll.len() > PRE_ROLL_FRAMES {
                    self.pre_roll.pop_front();
                }
            }
            return None;
        }
        self.current.extend_from_slice(frame);
        self.flags.push(is_speech);
        self.energies.push(frame_energy(frame));
        if is_speech {
            self.speech_frames += 1;
            self.silence_run = 0;
        } else {
            self.silence_run += 1;
        }
        let length = self.flags.len();
        if self.silence_run >= HANGOVER_FRAMES {
            return self.finish();
        }
        if length >= SOFT_MAX_SEGMENT_FRAMES && !is_speech {
            // A gap between words: end here and keep this frame as the tail.
            return self.finish();
        }
        if length >= HARD_MAX_SEGMENT_FRAMES {
            let cut = self.quietest_recent_frame();
            return self.split_at(cut);
        }
        None
    }

    /// Ends the stream and returns the open segment, if it has enough speech.
    pub fn flush(&mut self) -> Option<SpeechSegment> {
        if self.in_segment { self.finish() } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(pattern: &[(bool, usize)]) -> Vec<SpeechSegment> {
        let mut seg = Segmenter::new();
        let mut out = Vec::new();
        for (speech, frames) in pattern {
            for _ in 0..*frames {
                let frame = vec![if *speech { 0.1 } else { 0.0 }; FRAME];
                if let Some(s) = seg.push(&frame, *speech) {
                    out.push(s);
                }
            }
        }
        out.extend(seg.flush());
        out
    }

    #[test]
    fn splits_on_pauses_with_pre_roll_and_timestamps() {
        let segs = run(&[(false, 50), (true, 40), (false, 40), (true, 30), (false, 5)]);
        assert_eq!(segs.len(), 2);
        // Starts ~320 ms before the first speech frame (frame 50).
        assert_eq!(segs[0].start_ms, frames_to_ms(40));
        assert!(segs[0].end_ms > frames_to_ms(90) && segs[0].end_ms <= frames_to_ms(112));
        assert_eq!(
            segs[0].samples.len() as i64,
            (segs[0].end_ms - segs[0].start_ms) * 16
        );
        // The last segment is returned by flush.
        assert_eq!(segs[1].start_ms, frames_to_ms(120));
    }

    #[test]
    fn drops_short_noise_and_cuts_long_monologues() {
        assert!(run(&[(true, 5), (false, 40)]).is_empty());
        let long = run(&[(true, 1400)]);
        assert!(long.len() >= 2);
        assert!(
            long.iter()
                .all(|s| s.samples.len() <= HARD_MAX_SEGMENT_FRAMES * FRAME)
        );
    }

    #[test]
    fn keeps_short_replies() {
        // "Yes" is about 300 ms of speech.
        let segs = run(&[(false, 20), (true, 9), (false, 40)]);
        assert_eq!(segs.len(), 1);
    }

    #[test]
    fn long_speech_ends_at_a_word_gap_after_the_soft_limit() {
        // Words of 20 frames with 1-frame gaps: no pause long enough for the hangover.
        let mut pattern = Vec::new();
        for _ in 0..40 {
            pattern.push((true, 20));
            pattern.push((false, 1));
        }
        let segs = run(&pattern);
        assert!(segs.len() >= 2);
        let first = &segs[0];
        let frames = first.samples.len() / FRAME;
        assert!((SOFT_MAX_SEGMENT_FRAMES..SOFT_MAX_SEGMENT_FRAMES + 21).contains(&frames));
        // The cut is on a gap frame: the last frame of the segment is silent.
        assert!(
            first.samples[first.samples.len() - FRAME..]
                .iter()
                .all(|s| *s == 0.0)
        );
    }

    #[test]
    fn hard_cut_keeps_every_sample_and_cuts_at_the_quietest_frame() {
        let mut seg = Segmenter::new();
        let mut out = Vec::new();
        let total = 2_000;
        for i in 0..total {
            // Constant loud speech with one quieter frame near the hard limit.
            let level = if i == HARD_MAX_SEGMENT_FRAMES - 10 {
                0.01
            } else {
                0.1
            };
            if let Some(s) = seg.push(&vec![level; FRAME], true) {
                out.push(s);
            }
        }
        out.extend(seg.flush());
        assert_eq!(out[0].samples.len() / FRAME, HARD_MAX_SEGMENT_FRAMES - 9);
        let sum: usize = out.iter().map(|s| s.samples.len()).sum();
        assert_eq!(sum, total * FRAME, "no audio lost across hard cuts");
        for w in out.windows(2) {
            assert_eq!(w[0].end_ms, w[1].start_ms);
        }
    }

    #[test]
    fn energy_check() {
        assert!(!energy_is_speech(&[0.0; FRAME]));
        assert!(energy_is_speech(&[0.1; FRAME]));
    }
}
