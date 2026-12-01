//! Fast audio quality check for a recording ("is this worth a long transcription?").
//!
//! Measures on the original decoded samples (before downmix and resampling):
//! average RMS and peak level in dBFS, the share of clipped samples, and the
//! share of 30 ms frames with sound above a fixed level (speech/silence ratio,
//! energy based). Files that only Media Foundation can open are measured on
//! its 16 kHz mono output instead.

use std::path::Path;

use serde::{Deserialize, Serialize};
use specta::Type;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::TrackType;

use crate::AudioError;
use crate::file_decode::{open_symphonia, track_info};

/// A sample at or above this magnitude counts as clipped.
const CLIP_LEVEL: f32 = 0.999;
/// A 30 ms frame louder than this counts as sound, not silence.
const ACTIVE_FRAME_DBFS: f32 = -45.0;
const FRAME_SECONDS: f64 = 0.03;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AudioReport {
    /// Container, for example "wave", "isomp4", "ogg", "mkv".
    pub container: String,
    /// Codec, for example "pcm_s16le", "mp3", "aac", "vorbis".
    pub codec: String,
    pub duration_seconds: f64,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    pub rms_dbfs: f32,
    pub peak_dbfs: f32,
    /// Percentage (0-100) of samples at full scale.
    pub clipped_percent: f32,
    /// Percentage (0-100) of 30 ms frames with sound (energy based).
    pub speech_percent: f32,
    /// Plain-language warnings, empty when the audio looks fine.
    pub warnings: Vec<String>,
    /// "symphonia" or "media-foundation".
    pub backend: String,
}

impl AudioReport {
    /// One short line for the import dialog and `moustache-cli inspect`.
    pub fn health_line(&self) -> String {
        if self.warnings.is_empty() {
            format!(
                "Good audio: level {:.0} dBFS, peak {:.1} dBFS, sound in {:.0}% of the recording.",
                self.rms_dbfs, self.peak_dbfs, self.speech_percent
            )
        } else {
            self.warnings.join(" ")
        }
    }
}

#[derive(Default)]
struct Stats {
    sum_sq: f64,
    samples: u64,
    peak: f32,
    clipped: u64,
    frame_sum_sq: f64,
    frame_len: usize,
    frame_target: usize,
    frames: u64,
    active_frames: u64,
    mono_frames: u64,
}

fn dbfs(level: f64) -> f32 {
    if level <= 1e-9 {
        -120.0
    } else {
        (20.0 * level.log10()) as f32
    }
}

impl Stats {
    fn new(rate: u32) -> Self {
        Self {
            frame_target: ((f64::from(rate.max(1)) * FRAME_SECONDS) as usize).max(1),
            ..Self::default()
        }
    }

    fn close_frame(&mut self) {
        if self.frame_len == 0 {
            return;
        }
        let rms = (self.frame_sum_sq / self.frame_len as f64).sqrt();
        self.frames += 1;
        if dbfs(rms) > ACTIVE_FRAME_DBFS {
            self.active_frames += 1;
        }
        self.frame_sum_sq = 0.0;
        self.frame_len = 0;
    }

    /// Adds interleaved samples with `channels` channels.
    fn push(&mut self, interleaved: &[f32], channels: usize) {
        let channels = channels.max(1);
        for frame in interleaved.chunks_exact(channels) {
            let mut mono = 0.0f32;
            for &s in frame {
                let a = s.abs();
                self.sum_sq += f64::from(s) * f64::from(s);
                self.samples += 1;
                if a > self.peak {
                    self.peak = a;
                }
                if a >= CLIP_LEVEL {
                    self.clipped += 1;
                }
                mono += s;
            }
            mono /= channels as f32;
            self.frame_sum_sq += f64::from(mono) * f64::from(mono);
            self.frame_len += 1;
            self.mono_frames += 1;
            if self.frame_len >= self.frame_target {
                self.close_frame();
            }
        }
    }

    fn finish(mut self, rate: u32) -> (f64, f32, f32, f32, f32) {
        self.close_frame();
        let duration = self.mono_frames as f64 / f64::from(rate.max(1));
        let rms = if self.samples == 0 {
            0.0
        } else {
            (self.sum_sq / self.samples as f64).sqrt()
        };
        let clipped = if self.samples == 0 {
            0.0
        } else {
            (self.clipped as f64 * 100.0 / self.samples as f64) as f32
        };
        let speech = if self.frames == 0 {
            0.0
        } else {
            (self.active_frames as f64 * 100.0 / self.frames as f64) as f32
        };
        (
            duration,
            dbfs(rms),
            dbfs(f64::from(self.peak)),
            clipped,
            speech,
        )
    }
}

fn warnings(
    rms_dbfs: f32,
    peak_dbfs: f32,
    clipped: f32,
    speech: f32,
    duration: f64,
) -> Vec<String> {
    let mut out = Vec::new();
    if duration < 1.0 {
        out.push("The recording is shorter than one second.".to_owned());
    }
    if rms_dbfs <= -60.0 || speech < 2.0 {
        out.push("The recording is almost silent. Check that this is the right file.".to_owned());
    } else if rms_dbfs < -42.0 || peak_dbfs < -24.0 {
        out.push("The recording is very quiet. Some words may be missed.".to_owned());
    }
    if clipped >= 0.5 {
        out.push(format!(
            "Heavy clipping ({clipped:.1}% of samples are distorted). Words may be wrong."
        ));
    } else if clipped >= 0.05 {
        out.push(format!("Some clipping ({clipped:.2}% of samples)."));
    }
    if (2.0..15.0).contains(&speech) {
        out.push(format!("Only {speech:.0}% of the recording has sound."));
    }
    out
}

/// Inspects `path` and returns its quality report. Reads the whole file once.
pub fn inspect_audio(path: &Path) -> Result<AudioReport, AudioError> {
    inspect_audio_limited(path, None)
}

/// Like [`inspect_audio`], but measures only the first `max_seconds` of a long
/// file (the duration still comes from the file header when it states one).
pub fn inspect_audio_limited(
    path: &Path,
    max_seconds: Option<f64>,
) -> Result<AudioReport, AudioError> {
    let result = inspect_symphonia(path, max_seconds);
    #[cfg(all(windows, feature = "media-foundation"))]
    if result.is_err()
        && let Ok(r) = inspect_media_foundation(path)
    {
        return Ok(r);
    }
    result
}

fn inspect_symphonia(path: &Path, max_seconds: Option<f64>) -> Result<AudioReport, AudioError> {
    let mut format = open_symphonia(path)?;
    let container = format.format_info().short_name.to_owned();
    let (track_id, info) = track_info(format.as_ref())?;
    let params = format
        .default_track(TrackType::Audio)
        .and_then(|t| t.codec_params.as_ref())
        .and_then(|p| p.audio())
        .cloned()
        .ok_or_else(|| AudioError::Decode("unsupported audio codec".into()))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())
        .map_err(|e| AudioError::Decode(format!("unsupported audio codec: {e}")))?;
    let codec = decoder.codec_info().short_name.to_owned();

    let mut rate = info.sample_rate.unwrap_or(0);
    let mut channels = info.channels.unwrap_or(0);
    let mut stats: Option<Stats> = None;
    let mut interleaved = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(SymphoniaError::ResetRequired) => {
                decoder.reset();
                continue;
            }
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(e) => return Err(AudioError::Decode(e.to_string())),
        };
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            Err(SymphoniaError::DecodeError(_)) => continue,
            Err(e) => return Err(AudioError::Decode(e.to_string())),
        };
        if buf.frames() == 0 {
            continue;
        }
        rate = buf.spec().rate();
        channels = buf.spec().channels().count().max(1);
        interleaved.resize(buf.samples_interleaved(), 0.0);
        buf.copy_to_slice_interleaved(&mut interleaved);
        let st = stats.get_or_insert_with(|| Stats::new(rate));
        st.push(&interleaved, channels);
        if max_seconds.is_some_and(|m| st.mono_frames as f64 >= m * f64::from(rate.max(1))) {
            break;
        }
    }
    let stats = stats.ok_or_else(|| AudioError::Decode("the file contains no audio".into()))?;
    let (measured, rms, peak, clipped, speech) = stats.finish(rate);
    let duration = match (max_seconds, info.duration_seconds) {
        (Some(_), Some(stated)) => stated,
        _ => measured,
    };
    Ok(AudioReport {
        container,
        codec,
        duration_seconds: duration,
        sample_rate: (rate > 0).then_some(rate),
        channels: (channels > 0).then_some(channels as u32),
        rms_dbfs: rms,
        peak_dbfs: peak,
        clipped_percent: clipped,
        speech_percent: speech,
        warnings: warnings(rms, peak, clipped, speech, duration),
        backend: "symphonia".into(),
    })
}

#[cfg(all(windows, feature = "media-foundation"))]
fn inspect_media_foundation(path: &Path) -> Result<AudioReport, AudioError> {
    let mut stats = Stats::new(crate::TARGET_SAMPLE_RATE);
    crate::file_decode_mf::decode(
        path,
        &mut |chunk| {
            stats.push(chunk, 1);
            Ok(())
        },
        &std::sync::atomic::AtomicBool::new(false),
        &mut |_| {},
    )
    .map_err(AudioError::Decode)?;
    let (duration, rms, peak, clipped, speech) = stats.finish(crate::TARGET_SAMPLE_RATE);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("unknown")
        .to_lowercase();
    Ok(AudioReport {
        container: ext,
        codec: "windows-decoder".into(),
        duration_seconds: duration,
        sample_rate: None,
        channels: None,
        rms_dbfs: rms,
        peak_dbfs: peak,
        clipped_percent: clipped,
        speech_percent: speech,
        warnings: warnings(rms, peak, clipped, speech, duration),
        backend: "media-foundation".into(),
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Writes a 16-bit PCM WAV file.
    pub(crate) fn write_wav(path: &Path, rate: u32, channels: u16, samples: &[f32]) {
        let data: Vec<u8> = samples
            .iter()
            .flat_map(|s| ((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes())
            .collect();
        let mut out = Vec::with_capacity(44 + data.len());
        out.extend_from_slice(b"RIFF");
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
        out.extend_from_slice(&(channels * 2).to_le_bytes());
        out.extend_from_slice(&16u16.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        std::fs::write(path, out).expect("write wav");
    }

    fn sine(rate: u32, secs: f32, hz: f32, amp: f32) -> Vec<f32> {
        (0..(rate as f32 * secs) as usize)
            .map(|i| amp * (std::f32::consts::TAU * hz * i as f32 / rate as f32).sin())
            .collect()
    }

    #[test]
    fn normal_signal_is_healthy() {
        let dir = tempfile::tempdir().expect("dir");
        let p = dir.path().join("normal.wav");
        write_wav(&p, 48_000, 1, &sine(48_000, 3.0, 220.0, 0.3));
        let r = inspect_audio(&p).expect("inspect");
        assert_eq!(r.container, "wave");
        assert_eq!(r.sample_rate, Some(48_000));
        assert_eq!(r.channels, Some(1));
        assert!((r.duration_seconds - 3.0).abs() < 0.01);
        // 0.3 amplitude sine: RMS = 0.212 (-13.5 dBFS), peak -10.5 dBFS.
        assert!((r.rms_dbfs + 13.5).abs() < 0.3, "{}", r.rms_dbfs);
        assert!((r.peak_dbfs + 10.5).abs() < 0.3, "{}", r.peak_dbfs);
        assert_eq!(r.clipped_percent, 0.0);
        assert!(r.speech_percent > 95.0);
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(r.health_line().starts_with("Good audio"));
    }

    #[test]
    fn clipped_signal_is_flagged() {
        let dir = tempfile::tempdir().expect("dir");
        let p = dir.path().join("clipped.wav");
        // Sine at 3x full scale, hard-clipped by the WAV writer.
        write_wav(&p, 16_000, 2, &sine(16_000, 4.0, 300.0, 3.0));
        let r = inspect_audio(&p).expect("inspect");
        assert_eq!(r.channels, Some(2));
        assert!(r.clipped_percent > 50.0, "{}", r.clipped_percent);
        assert!(r.peak_dbfs > -0.1);
        assert!(
            r.warnings.iter().any(|w| w.contains("Heavy clipping")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn silence_is_flagged() {
        let dir = tempfile::tempdir().expect("dir");
        let p = dir.path().join("silence.wav");
        write_wav(&p, 16_000, 1, &vec![0.0; 16_000 * 2]);
        let r = inspect_audio(&p).expect("inspect");
        assert!(r.rms_dbfs <= -100.0);
        assert_eq!(r.speech_percent, 0.0);
        assert!(
            r.warnings.iter().any(|w| w.contains("almost silent")),
            "{:?}",
            r.warnings
        );
    }

    #[test]
    fn mixed_speech_and_pauses_ratio() {
        let dir = tempfile::tempdir().expect("dir");
        let p = dir.path().join("mixed.wav");
        let mut s = sine(16_000, 1.0, 200.0, 0.2);
        s.extend(vec![0.0; 16_000 * 3]);
        write_wav(&p, 16_000, 1, &s);
        let r = inspect_audio(&p).expect("inspect");
        assert!(
            (r.speech_percent - 25.0).abs() < 2.0,
            "{}",
            r.speech_percent
        );
    }

    #[test]
    fn limited_inspection_keeps_header_duration() {
        let dir = tempfile::tempdir().expect("dir");
        let p = dir.path().join("long.wav");
        write_wav(&p, 16_000, 1, &sine(16_000, 6.0, 200.0, 0.3));
        let r = inspect_audio_limited(&p, Some(1.0)).expect("inspect");
        assert!((r.duration_seconds - 6.0).abs() < 0.01);
        assert!(r.warnings.is_empty());
    }

    #[test]
    fn compressed_fixture_reports_codec() {
        let p =
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tone.mp3");
        let r = inspect_audio(&p).expect("mp3");
        assert_eq!(r.codec, "mp3");
        assert_eq!(r.sample_rate, Some(44_100));
        assert!((r.duration_seconds - 2.0).abs() < 0.1);
    }
}
