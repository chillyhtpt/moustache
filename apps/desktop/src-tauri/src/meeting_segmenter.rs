//! Splits one continuous 16 kHz meeting stream into speech segments for live
//! transcription. It is fed 512-sample frames with a speech decision per frame
//! (Silero VAD, or an energy check when the VAD model is missing).

pub const FRAME: usize = 512;
const SAMPLE_RATE: usize = 16_000;
/// Audio kept before the first speech frame so the first word is not cut.
const PRE_ROLL_FRAMES: usize = 6; // ~190 ms
/// Silence that ends a segment.
const HANGOVER_FRAMES: usize = 22; // ~700 ms
/// Segments shorter than this are dropped (coughs, clicks).
const MIN_SPEECH_FRAMES: usize = 12; // ~380 ms
/// Long monologues are cut so the live transcript keeps moving.
const MAX_SEGMENT_FRAMES: usize = 625; // ~20 s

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
    start_frame: usize,
    speech_frames: usize,
    silence_run: usize,
    in_segment: bool,
}

fn frames_to_ms(frames: usize) -> i64 {
    (frames * FRAME * 1000 / SAMPLE_RATE) as i64
}

/// Energy-based speech decision, used when Silero VAD is unavailable.
pub fn energy_is_speech(frame: &[f32]) -> bool {
    if frame.is_empty() {
        return false;
    }
    let rms = (frame.iter().map(|s| s * s).sum::<f32>() / frame.len() as f32).sqrt();
    rms > 0.012
}

impl Segmenter {
    pub fn new() -> Self {
        Self::default()
    }

    fn finish(&mut self) -> Option<SpeechSegment> {
        let samples = std::mem::take(&mut self.current);
        let enough = self.speech_frames >= MIN_SPEECH_FRAMES;
        self.in_segment = false;
        self.speech_frames = 0;
        self.silence_run = 0;
        if !enough {
            return None;
        }
        // Trim the trailing silence of the hangover.
        let keep_frames = (samples.len() / FRAME).saturating_sub(self.trailing_trim());
        let end_frame = self.start_frame + keep_frames;
        let mut samples = samples;
        samples.truncate(keep_frames * FRAME);
        Some(SpeechSegment {
            start_ms: frames_to_ms(self.start_frame),
            end_ms: frames_to_ms(end_frame),
            samples,
        })
    }

    fn trailing_trim(&self) -> usize {
        // Keep ~190 ms of the silence tail for natural word endings.
        self.silence_run.saturating_sub(PRE_ROLL_FRAMES)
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
                    self.current.extend_from_slice(&f);
                }
                self.current.extend_from_slice(frame);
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
        if is_speech {
            self.speech_frames += 1;
            self.silence_run = 0;
        } else {
            self.silence_run += 1;
        }
        let length = self.current.len() / FRAME;
        if self.silence_run >= HANGOVER_FRAMES {
            let seg = self.finish();
            return seg;
        }
        if length >= MAX_SEGMENT_FRAMES {
            self.silence_run = 0;
            let seg = self.finish();
            return seg;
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
        // Starts ~190 ms before the first speech frame (frame 50).
        assert_eq!(segs[0].start_ms, frames_to_ms(44));
        assert!(segs[0].end_ms > frames_to_ms(90) && segs[0].end_ms <= frames_to_ms(112));
        assert_eq!(
            segs[0].samples.len() as i64,
            (segs[0].end_ms - segs[0].start_ms) * 16
        );
        // The last segment is returned by flush.
        assert!(segs[1].start_ms >= frames_to_ms(124));
    }

    #[test]
    fn drops_short_noise_and_cuts_long_monologues() {
        assert!(run(&[(true, 5), (false, 40)]).is_empty());
        let long = run(&[(true, 1400)]);
        assert!(long.len() >= 2);
        assert!(
            long.iter()
                .all(|s| s.samples.len() <= MAX_SEGMENT_FRAMES * FRAME)
        );
    }

    #[test]
    fn energy_check() {
        assert!(!energy_is_speech(&[0.0; FRAME]));
        assert!(energy_is_speech(&[0.1; FRAME]));
    }
}
