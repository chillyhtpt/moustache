//! Pre-allocated streaming mono resampler targeting 16 kHz (`rubato` 5.1 SIMD FFT).

use rubato::audioadapter_buffers::direct::SequentialSliceOfVecs;
use rubato::{Fft, FixedSync, Resampler};

use crate::{AudioError, TARGET_SAMPLE_RATE};

pub struct StreamingResampler {
    source_rate: u32,
    channels: usize,
    fft: Option<Fft<f32>>,
    pending_mono: Vec<f32>,
    chunk_in_frames: usize,
    in_buf: Vec<Vec<f32>>,
    out_buf: Vec<Vec<f32>>,
}

impl StreamingResampler {
    pub fn new(source_rate: u32, channels: usize) -> Result<Self, AudioError> {
        if source_rate == 0 || channels == 0 {
            return Err(AudioError::Resample(
                "sample rate and channel count must be non-zero".into(),
            ));
        }

        if source_rate == TARGET_SAMPLE_RATE {
            return Ok(Self {
                source_rate,
                channels,
                fft: None,
                pending_mono: Vec::with_capacity(4096),
                chunk_in_frames: 1024,
                in_buf: Vec::new(),
                out_buf: Vec::new(),
            });
        }

        let resampler = Fft::<f32>::new(
            source_rate as usize,
            TARGET_SAMPLE_RATE as usize,
            1024,
            1,
            FixedSync::Input,
        )
        .map_err(|e| AudioError::Resample(e.to_string()))?;

        let chunk_in_frames = resampler.input_frames_next();
        let max_out = resampler.output_frames_max();
        Ok(Self {
            source_rate,
            channels,
            fft: Some(resampler),
            pending_mono: Vec::with_capacity(chunk_in_frames * 2),
            chunk_in_frames,
            in_buf: vec![vec![0.0; chunk_in_frames]],
            out_buf: vec![vec![0.0; max_out]],
        })
    }

    pub fn target_rate(&self) -> u32 {
        TARGET_SAMPLE_RATE
    }

    pub fn source_rate(&self) -> u32 {
        self.source_rate
    }

    /// Downmixes interleaved samples to mono and pushes complete FFT blocks into `out_16k`.
    pub fn downmix_and_resample(&mut self, interleaved: &[f32], out_16k: &mut Vec<f32>) {
        if self.channels == 1 {
            self.pending_mono.extend_from_slice(interleaved);
        } else {
            let inv = 1.0 / (self.channels as f32);
            for frame in interleaved.chunks_exact(self.channels) {
                let sum: f32 = frame.iter().copied().sum();
                self.pending_mono.push(sum * inv);
            }
        }

        let Some(fft) = self.fft.as_mut() else {
            out_16k.append(&mut self.pending_mono);
            return;
        };

        while self.pending_mono.len() >= self.chunk_in_frames {
            self.in_buf[0].copy_from_slice(&self.pending_mono[..self.chunk_in_frames]);
            self.pending_mono.drain(..self.chunk_in_frames);
            let Ok(in_adapter) = SequentialSliceOfVecs::new(&self.in_buf, 1, self.chunk_in_frames)
            else {
                break;
            };
            let out_cap = self.out_buf[0].len();
            let Ok(mut out_adapter) = SequentialSliceOfVecs::new_mut(&mut self.out_buf, 1, out_cap)
            else {
                break;
            };
            if let Ok((_, produced)) = fft.process_into_buffer(&in_adapter, &mut out_adapter, None)
            {
                out_16k.extend_from_slice(&self.out_buf[0][..produced]);
            }
        }
    }

    /// Flushes any trailing partial block at stop by zero-padding cleanly.
    pub fn flush(&mut self, out_16k: &mut Vec<f32>) {
        let Some(fft) = self.fft.as_mut() else {
            out_16k.append(&mut self.pending_mono);
            return;
        };
        if self.pending_mono.is_empty() {
            return;
        }
        let valid = self.pending_mono.len().min(self.chunk_in_frames);
        self.in_buf[0].fill(0.0);
        self.in_buf[0][..valid].copy_from_slice(&self.pending_mono[..valid]);
        self.pending_mono.clear();

        let out_cap = self.out_buf[0].len();
        if let (Ok(in_adapter), Ok(mut out_adapter)) = (
            SequentialSliceOfVecs::new(&self.in_buf, 1, self.chunk_in_frames),
            SequentialSliceOfVecs::new_mut(&mut self.out_buf, 1, out_cap),
        ) && let Ok((_, produced)) = fft.process_into_buffer(&in_adapter, &mut out_adapter, None)
        {
            let expected = ((valid as f64) * f64::from(TARGET_SAMPLE_RATE)
                / f64::from(self.source_rate))
            .round() as usize;
            out_16k.extend_from_slice(&self.out_buf[0][..produced.min(expected)]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resamples_48khz_stereo_to_16khz_mono() {
        let mut r = StreamingResampler::new(48_000, 2).expect("init");
        // 0.1s of 48kHz stereo = 4800 frames = 9600 samples -> ~1600 mono 16kHz frames.
        let input = vec![0.25f32; 4800 * 2];
        let mut out = Vec::new();
        r.downmix_and_resample(&input, &mut out);
        r.flush(&mut out);
        assert!(
            out.len() > 1400 && out.len() <= 1700,
            "got {} samples",
            out.len()
        );
    }
}
