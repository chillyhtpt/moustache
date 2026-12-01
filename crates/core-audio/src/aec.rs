//! WebRTC AEC3 echo canceller backed by pure-Rust `sonora` 0.3 (BSD-3-Clause).

use sonora::config::EchoCanceller;
use sonora::{AudioProcessing, Config, StreamConfig};

use crate::{AecProcessor, AudioError, TARGET_SAMPLE_RATE};

/// Samples in one 10 ms frame at [`TARGET_SAMPLE_RATE`].
pub const AEC_FRAME_SAMPLES: usize = (TARGET_SAMPLE_RATE / 100) as usize;

/// [`AecProcessor`] that runs `sonora` AEC3 at 16 kHz mono.
///
/// Only the echo canceller (with its enforced high-pass filter) is enabled.
/// Noise suppression and gain control stay off so the speech models get the
/// unprocessed level. AEC3 estimates the render-to-capture delay itself.
pub struct SonoraAec {
    apm: AudioProcessing,
    render_out: Vec<f32>,
    capture_in: Vec<f32>,
}

impl SonoraAec {
    pub fn new() -> Result<Self, AudioError> {
        let stream = StreamConfig::new(TARGET_SAMPLE_RATE, 1);
        if stream.num_frames() != AEC_FRAME_SAMPLES {
            return Err(AudioError::Aec(format!(
                "unexpected AEC frame size {}",
                stream.num_frames()
            )));
        }
        let config = Config {
            echo_canceller: Some(EchoCanceller::default()),
            ..Default::default()
        };
        let apm = AudioProcessing::builder()
            .config(config)
            .capture_config(stream)
            .render_config(stream)
            .build();
        Ok(Self {
            apm,
            render_out: vec![0.0; AEC_FRAME_SAMPLES],
            capture_in: vec![0.0; AEC_FRAME_SAMPLES],
        })
    }
}

impl AecProcessor for SonoraAec {
    fn process_10ms_frame(
        &mut self,
        render_loopback: &[f32],
        capture_mic: &mut [f32],
    ) -> Result<(), AudioError> {
        if render_loopback.len() != AEC_FRAME_SAMPLES || capture_mic.len() != AEC_FRAME_SAMPLES {
            return Err(AudioError::Aec(format!(
                "AEC needs {AEC_FRAME_SAMPLES}-sample frames, got render {} and capture {}",
                render_loopback.len(),
                capture_mic.len()
            )));
        }
        self.apm
            .process_render_f32(&[render_loopback], &mut [&mut self.render_out[..]])
            .map_err(|e| AudioError::Aec(format!("render: {e}")))?;
        self.capture_in.copy_from_slice(capture_mic);
        self.apm
            .process_capture_f32(&[&self.capture_in[..]], &mut [capture_mic])
            .map_err(|e| AudioError::Aec(format!("capture: {e}")))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic white-ish noise in `[-amp, amp]`.
    fn noise(len: usize, seed: u32, amp: f32) -> Vec<f32> {
        let mut state = seed;
        (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((state >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0) * amp
            })
            .collect()
    }

    fn energy(s: &[f32]) -> f32 {
        s.iter().map(|x| x * x).sum()
    }

    #[test]
    fn rejects_wrong_frame_size() {
        let mut aec = SonoraAec::new().expect("aec");
        let render = vec![0.0f32; 100];
        let mut capture = vec![0.0f32; 160];
        assert!(aec.process_10ms_frame(&render, &mut capture).is_err());
    }

    #[test]
    fn processes_silent_frames() {
        let mut aec = SonoraAec::new().expect("aec");
        let render = vec![0.0f32; AEC_FRAME_SAMPLES];
        let mut capture = vec![0.0f32; AEC_FRAME_SAMPLES];
        for _ in 0..20 {
            aec.process_10ms_frame(&render, &mut capture)
                .expect("frame");
            assert_eq!(capture.len(), AEC_FRAME_SAMPLES);
        }
    }

    #[test]
    fn cancels_delayed_echo_after_convergence() {
        const FRAMES: usize = 600; // 6 s
        const DELAY: usize = 48; // 3 ms acoustic path
        let total = FRAMES * AEC_FRAME_SAMPLES;
        let render = noise(total + DELAY, 7, 0.3);
        // Echo only: the mic hears the speaker signal, delayed and attenuated.
        let capture: Vec<f32> = (0..total)
            .map(|i| {
                if i >= DELAY {
                    render[i - DELAY] * 0.5
                } else {
                    0.0
                }
            })
            .collect();

        let mut aec = SonoraAec::new().expect("aec");
        let mut in_tail = 0.0f32;
        let mut out_tail = 0.0f32;
        for f in 0..FRAMES {
            let range = f * AEC_FRAME_SAMPLES..(f + 1) * AEC_FRAME_SAMPLES;
            let mut mic = capture[range.clone()].to_vec();
            aec.process_10ms_frame(&render[range.clone()], &mut mic)
                .expect("frame");
            if f >= FRAMES - 100 {
                in_tail += energy(&capture[range]);
                out_tail += energy(&mic);
            }
        }
        assert!(in_tail > 0.0);
        // Require at least 10 dB echo reduction over the last second.
        assert!(
            out_tail < in_tail * 0.1,
            "echo not reduced: in {in_tail}, out {out_tail}"
        );
    }
}
