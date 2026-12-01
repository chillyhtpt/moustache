//! Zero-FFmpeg audio/video file decoder for "Import recording".
//!
//! - Pure Rust `symphonia` 0.6 (MPL-2.0): WAV, MP3, M4A/MP4 (AAC), AAC (ADTS),
//!   FLAC, Ogg Vorbis, MKV and WebM with Vorbis audio.
//! - On Windows, files `symphonia` cannot open (MOV, WMA, Opus, ...) fall back
//!   to the built-in Media Foundation `IMFSourceReader` (feature
//!   `media-foundation`). No `ffmpeg.exe` is bundled.
//!
//! Memory stays bounded for 1-3 hour recordings: packets are decoded, downmixed
//! and resampled in a stream, and the 16 kHz mono result goes to a scratch file
//! as 16-bit PCM (about 115 MB per hour). Nothing multi-channel or 48 kHz is
//! kept in RAM. The caller deletes the scratch file ([`ScratchPcm`] does it on drop).

use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::{AudioError, StreamingResampler, TARGET_SAMPLE_RATE};

/// File extensions the import dialog offers.
pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "wav", "mp3", "m4a", "mp4", "aac", "flac", "ogg", "oga", "opus", "mkv", "webm", "mov", "wma",
];

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    /// Total duration when the container states it.
    pub duration_seconds: Option<f64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<usize>,
    /// "symphonia" or "media-foundation".
    pub backend: &'static str,
}

/// A 16 kHz mono 16-bit PCM scratch file. Deleted on drop unless kept.
#[derive(Debug)]
pub struct ScratchPcm {
    path: PathBuf,
    samples: u64,
    keep: bool,
}

impl ScratchPcm {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn samples(&self) -> u64 {
        self.samples
    }

    pub fn duration_seconds(&self) -> f64 {
        self.samples as f64 / f64::from(TARGET_SAMPLE_RATE)
    }

    /// Reads `len` samples starting at `start` (clamped to the file).
    pub fn read_range(&self, start: u64, len: usize) -> Result<Vec<f32>, AudioError> {
        let start = start.min(self.samples);
        let len = (len as u64).min(self.samples - start) as usize;
        let mut file = File::open(&self.path).map_err(|e| AudioError::Decode(e.to_string()))?;
        file.seek(SeekFrom::Start(start * 2))
            .map_err(|e| AudioError::Decode(e.to_string()))?;
        let mut bytes = vec![0u8; len * 2];
        file.read_exact(&mut bytes)
            .map_err(|e| AudioError::Decode(e.to_string()))?;
        Ok(pcm16_to_f32(&bytes))
    }

    /// Reads the whole file (callers check the length first).
    pub fn read_all(&self) -> Result<Vec<f32>, AudioError> {
        self.read_range(0, self.samples as usize)
    }

    /// Keeps the file on disk after drop (tests only).
    #[doc(hidden)]
    pub fn keep(&mut self) {
        self.keep = true;
    }
}

impl Drop for ScratchPcm {
    fn drop(&mut self) {
        if !self.keep {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

fn pcm16_to_f32(bytes: &[u8]) -> Vec<f32> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
        .collect()
}

/// Streams 16 kHz mono samples into a scratch file.
struct PcmSink {
    out: BufWriter<File>,
    samples: u64,
}

impl PcmSink {
    fn push(&mut self, samples: &[f32]) -> Result<(), AudioError> {
        let mut bytes = Vec::with_capacity(samples.len() * 2);
        for s in samples {
            bytes.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32_767.0) as i16).to_le_bytes());
        }
        self.out
            .write_all(&bytes)
            .map_err(|e| AudioError::Decode(format!("scratch write failed: {e}")))?;
        self.samples += samples.len() as u64;
        Ok(())
    }
}

fn hint_for(path: &Path) -> Hint {
    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }
    hint
}

pub(crate) fn open_symphonia(path: &Path) -> Result<Box<dyn FormatReader>, AudioError> {
    let file = File::open(path).map_err(|e| AudioError::Decode(e.to_string()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());
    symphonia::default::get_probe()
        .probe(
            &hint_for(path),
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| AudioError::Decode(format!("unsupported file: {e}")))
}

pub(crate) fn track_info(format: &dyn FormatReader) -> Result<(u32, MediaInfo), AudioError> {
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| AudioError::Decode("the file has no audio track".into()))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| AudioError::Decode("unsupported audio codec".into()))?;
    let rate = params.sample_rate;
    let duration = match (track.num_frames, rate) {
        (Some(frames), Some(r)) if r > 0 && frames > 0 => Some(frames as f64 / f64::from(r)),
        _ => match (track.duration, track.time_base) {
            (Some(d), Some(tb)) => {
                Some(d.get() as f64 * f64::from(tb.numer.get()) / f64::from(tb.denom.get()))
            }
            _ => None,
        },
    };
    Ok((
        track.id,
        MediaInfo {
            duration_seconds: duration.filter(|d| d.is_finite() && *d > 0.0),
            sample_rate: rate,
            channels: params.channels.as_ref().map(|c| c.count()),
            backend: "symphonia",
        },
    ))
}

/// Reads duration and format without decoding the audio.
pub fn probe_media(path: &Path) -> Result<MediaInfo, AudioError> {
    let result = open_symphonia(path).and_then(|f| track_info(f.as_ref()).map(|(_, i)| i));
    #[cfg(all(windows, feature = "media-foundation"))]
    if result.is_err()
        && let Ok(info) = crate::file_decode_mf::probe(path)
    {
        return Ok(info);
    }
    result
}

/// Decodes `input` to 16 kHz mono PCM in `scratch_dir`.
///
/// `on_progress` receives 0.0..=1.0 (based on the stated duration, or on the
/// file position when there is none). `cancel` is checked between packets; a
/// cancelled decode removes its scratch file and returns [`AudioError::Cancelled`].
pub fn decode_to_16k_mono(
    input: &Path,
    scratch_dir: &Path,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f32),
) -> Result<ScratchPcm, AudioError> {
    std::fs::create_dir_all(scratch_dir).map_err(|e| AudioError::Decode(e.to_string()))?;
    let path = scratch_dir.join(format!(
        "decode-{}-{}.pcm",
        std::process::id(),
        SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let mut scratch = ScratchPcm {
        path: path.clone(),
        samples: 0,
        keep: false,
    };
    let file = File::create(&path).map_err(|e| AudioError::Decode(e.to_string()))?;
    let mut sink = PcmSink {
        out: BufWriter::with_capacity(1 << 20, file),
        samples: 0,
    };

    let result = match open_symphonia(input) {
        Ok(format) => decode_symphonia(format, &mut sink, cancel, on_progress),
        Err(err) => {
            #[cfg(all(windows, feature = "media-foundation"))]
            {
                crate::file_decode_mf::decode(
                    input,
                    &mut |chunk| sink.push(chunk),
                    cancel,
                    on_progress,
                )
                .map_err(|mf| AudioError::Decode(format!("{err}; Media Foundation: {mf}")))
            }
            #[cfg(not(all(windows, feature = "media-foundation")))]
            {
                Err(err)
            }
        }
    };
    // `scratch` removes the file on every error path when it drops.
    result?;
    sink.out
        .flush()
        .map_err(|e| AudioError::Decode(e.to_string()))?;
    scratch.samples = sink.samples;
    if scratch.samples == 0 {
        return Err(AudioError::Decode("the file contains no audio".into()));
    }
    on_progress(1.0);
    Ok(scratch)
}

static SCRATCH_COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn decode_symphonia(
    mut format: Box<dyn FormatReader>,
    sink: &mut PcmSink,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f32),
) -> Result<(), AudioError> {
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

    let total_frames = info
        .duration_seconds
        .zip(info.sample_rate)
        .map(|(d, r)| d * f64::from(r));
    let mut resampler: Option<(u32, usize, StreamingResampler)> = None;
    let mut interleaved: Vec<f32> = Vec::new();
    let mut out: Vec<f32> = Vec::with_capacity(16_384);
    let mut decoded_frames: u64 = 0;
    let mut last_report = -1.0f32;
    let mut decode_errors = 0u32;

    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(AudioError::Cancelled);
        }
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
            Err(SymphoniaError::DecodeError(_)) => {
                // Skip one damaged packet, as players do; give up on a broken file.
                decode_errors += 1;
                if decode_errors > 500 {
                    return Err(AudioError::Decode("too many damaged audio packets".into()));
                }
                continue;
            }
            Err(e) => return Err(AudioError::Decode(e.to_string())),
        };
        let rate = buf.spec().rate();
        let channels = buf.spec().channels().count().max(1);
        let frames = buf.frames();
        if frames == 0 {
            continue;
        }
        // A new resampler when the stream format changes mid-file.
        if resampler
            .as_ref()
            .is_none_or(|(r, c, _)| *r != rate || *c != channels)
        {
            if let Some((_, _, mut old)) = resampler.take() {
                old.flush(&mut out);
            }
            resampler = Some((rate, channels, StreamingResampler::new(rate, channels)?));
        }
        interleaved.resize(buf.samples_interleaved(), 0.0);
        buf.copy_to_slice_interleaved(&mut interleaved);
        if let Some((_, _, rs)) = resampler.as_mut() {
            rs.downmix_and_resample(&interleaved, &mut out);
        }
        if out.len() >= 16_384 {
            sink.push(&out)?;
            out.clear();
        }

        decoded_frames += frames as u64;
        if let Some(total) = total_frames {
            let p = ((decoded_frames as f64 / total) as f32).clamp(0.0, 0.99);
            if p - last_report >= 0.005 {
                last_report = p;
                on_progress(p);
            }
        }
    }
    if let Some((_, _, mut rs)) = resampler {
        rs.flush(&mut out);
    }
    sink.push(&out)?;
    Ok(())
}

/// Reads a 16 kHz mono PCM scratch file into memory in pieces of `chunk` samples.
pub fn for_each_chunk(
    scratch: &ScratchPcm,
    chunk: usize,
    mut f: impl FnMut(u64, &[f32]) -> bool,
) -> Result<(), AudioError> {
    let file = File::open(scratch.path()).map_err(|e| AudioError::Decode(e.to_string()))?;
    let mut reader = BufReader::with_capacity(1 << 20, file);
    let mut bytes = vec![0u8; chunk * 2];
    let mut offset = 0u64;
    loop {
        let mut filled = 0;
        while filled < bytes.len() {
            let n = reader
                .read(&mut bytes[filled..])
                .map_err(|e| AudioError::Decode(e.to_string()))?;
            if n == 0 {
                break;
            }
            filled += n;
        }
        if filled < 2 {
            return Ok(());
        }
        let samples = pcm16_to_f32(&bytes[..filled - filled % 2]);
        if !f(offset, &samples) {
            return Ok(());
        }
        offset += samples.len() as u64;
        if filled < bytes.len() {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests")
            .join("fixtures")
            .join(name)
    }

    /// Dominant frequency estimate by zero crossings.
    fn zero_cross_hz(samples: &[f32]) -> f32 {
        let crossings = samples
            .windows(2)
            .filter(|w| (w[0] < 0.0) != (w[1] < 0.0))
            .count();
        crossings as f32 / 2.0 / (samples.len() as f32 / 16_000.0)
    }

    #[test]
    fn decodes_all_fixture_formats_to_16k_mono() {
        let dir = tempfile::tempdir().expect("dir");
        for name in [
            "tone.wav",
            "tone.mp3",
            "tone.ogg",
            "tone.flac",
            "tone.m4a",
            "tone.webm",
        ] {
            let path = fixture(name);
            let info = probe_media(&path).expect(name);
            // WebM/MKV often states no duration; the decode below still measures it.
            if let Some(stated) = info.duration_seconds {
                assert!((stated - 2.0).abs() < 0.15, "{name}: stated {stated}");
            } else {
                assert!(name.ends_with(".webm"), "{name}: duration missing");
            }
            assert_eq!(info.channels, Some(2), "{name}");

            let mut progress = Vec::new();
            let pcm = decode_to_16k_mono(&path, dir.path(), &AtomicBool::new(false), &mut |p| {
                progress.push(p)
            })
            .expect(name);
            let secs = pcm.duration_seconds();
            assert!((secs - 2.0).abs() < 0.15, "{name}: decoded {secs} s");
            assert_eq!(progress.last().copied(), Some(1.0), "{name}");
            assert!(
                progress.windows(2).all(|w| w[0] <= w[1]),
                "{name}: progress goes up"
            );

            // The 440 Hz + 660 Hz stereo pair is downmixed, not dropped: the
            // mix has energy and a zero-crossing rate between both tones.
            let audio = pcm.read_range(1_600, 16_000).expect("read");
            let rms = (audio.iter().map(|s| s * s).sum::<f32>() / audio.len() as f32).sqrt();
            assert!(rms > 0.03, "{name}: rms {rms}");
            let hz = zero_cross_hz(&audio);
            assert!((380.0..=720.0).contains(&hz), "{name}: {hz} Hz");

            let scratch_path = pcm.path().to_path_buf();
            drop(pcm);
            assert!(
                !scratch_path.exists(),
                "{name}: scratch file removed on drop"
            );
        }
    }

    #[test]
    fn cancel_stops_and_removes_scratch() {
        let dir = tempfile::tempdir().expect("dir");
        let cancel = AtomicBool::new(true);
        let res = decode_to_16k_mono(&fixture("tone.flac"), dir.path(), &cancel, &mut |_| {});
        assert!(matches!(res, Err(AudioError::Cancelled)));
        assert_eq!(std::fs::read_dir(dir.path()).expect("ls").count(), 0);

        // Cancel half-way through, from the progress callback.
        let cancel = AtomicBool::new(false);
        let res = decode_to_16k_mono(&fixture("tone.mp3"), dir.path(), &cancel, &mut |p| {
            if p > 0.3 {
                cancel.store(true, Ordering::Relaxed);
            }
        });
        assert!(matches!(res, Err(AudioError::Cancelled)));
        assert_eq!(std::fs::read_dir(dir.path()).expect("ls").count(), 0);
    }

    #[test]
    fn rejects_non_audio_without_leaving_files() {
        let dir = tempfile::tempdir().expect("dir");
        let bogus = dir.path().join("notes.mp3");
        std::fs::write(&bogus, b"this is not audio at all").expect("write");
        let scratch = dir.path().join("scratch");
        assert!(probe_media(&bogus).is_err());
        assert!(
            decode_to_16k_mono(&bogus, &scratch, &AtomicBool::new(false), &mut |_| {}).is_err()
        );
        assert_eq!(std::fs::read_dir(&scratch).expect("ls").count(), 0);
    }

    #[test]
    fn chunked_reader_covers_the_file() {
        let dir = tempfile::tempdir().expect("dir");
        let pcm = decode_to_16k_mono(
            &fixture("tone.wav"),
            dir.path(),
            &AtomicBool::new(false),
            &mut |_| {},
        )
        .expect("wav");
        let mut total = 0u64;
        let mut offsets = Vec::new();
        for_each_chunk(&pcm, 5_000, |off, s| {
            offsets.push(off);
            total += s.len() as u64;
            true
        })
        .expect("chunks");
        assert_eq!(total, pcm.samples());
        assert_eq!(offsets[1], 5_000);
    }
}
