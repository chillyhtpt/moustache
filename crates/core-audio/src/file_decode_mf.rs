//! Windows Media Foundation fallback (`IMFSourceReader`) for recordings that
//! `symphonia` cannot open, such as MOV, WMA or WebM/Ogg with Opus audio.
//! Media Foundation does the decoding, downmix and resampling itself: the
//! reader is asked for 16 kHz mono 16-bit PCM. Uses only codecs that ship
//! with Windows (or Windows media extensions); no `ffmpeg.exe`.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Media::MediaFoundation::{
    IMFAttributes, IMFMediaType, IMFSourceReader, MF_MT_AUDIO_AVG_BYTES_PER_SECOND,
    MF_MT_AUDIO_BITS_PER_SAMPLE, MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS,
    MF_MT_AUDIO_SAMPLES_PER_SECOND, MF_MT_MAJOR_TYPE, MF_MT_SUBTYPE, MF_PD_DURATION,
    MF_SOURCE_READER_ALL_STREAMS, MF_SOURCE_READER_FIRST_AUDIO_STREAM,
    MF_SOURCE_READER_MEDIASOURCE, MF_SOURCE_READERF_ENDOFSTREAM, MFAudioFormat_PCM,
    MFCreateAttributes, MFCreateMediaType, MFCreateSourceReaderFromURL, MFMediaType_Audio,
    MFSTARTUP_NOSOCKET, MFShutdown, MFStartup,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};
use windows::core::HSTRING;

use crate::MediaInfo;

/// `MF_VERSION` (`MF_SDK_VERSION << 16 | MF_API_VERSION`).
const MF_VERSION: u32 = 0x0002_0070;
const FIRST_AUDIO: u32 = MF_SOURCE_READER_FIRST_AUDIO_STREAM.0 as u32;

/// COM + Media Foundation for the current thread, released on drop.
struct MfSession {
    com: bool,
}

impl MfSession {
    fn start() -> Result<Self, String> {
        let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
        if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) } {
            if com {
                unsafe { CoUninitialize() };
            }
            return Err(format!("MFStartup failed: {e}"));
        }
        Ok(Self { com })
    }
}

impl Drop for MfSession {
    fn drop(&mut self) {
        unsafe {
            let _ = MFShutdown();
            if self.com {
                CoUninitialize();
            }
        }
    }
}

fn open_reader(path: &Path) -> Result<IMFSourceReader, String> {
    unsafe {
        // The Source Reader converts compressed audio to PCM and resamples it
        // to the requested rate and channel count by itself.
        let mut attrs: Option<IMFAttributes> = None;
        MFCreateAttributes(&mut attrs, 1).map_err(|e| e.to_string())?;
        let attrs = attrs.ok_or("MFCreateAttributes returned nothing")?;
        let url = HSTRING::from(path.as_os_str());
        let reader = MFCreateSourceReaderFromURL(&url, &attrs)
            .map_err(|e| format!("Windows cannot open this file: {e}"))?;
        reader
            .SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)
            .map_err(|e| e.to_string())?;
        reader
            .SetStreamSelection(FIRST_AUDIO, true)
            .map_err(|_| "the file has no audio track".to_owned())?;
        let mt: IMFMediaType = MFCreateMediaType().map_err(|e| e.to_string())?;
        mt.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
            .map_err(|e| e.to_string())?;
        mt.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)
            .map_err(|e| e.to_string())?;
        for (key, value) in [
            (&MF_MT_AUDIO_NUM_CHANNELS, 1u32),
            (&MF_MT_AUDIO_SAMPLES_PER_SECOND, 16_000),
            (&MF_MT_AUDIO_BITS_PER_SAMPLE, 16),
            (&MF_MT_AUDIO_BLOCK_ALIGNMENT, 2),
            (&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 32_000),
        ] {
            mt.SetUINT32(key, value).map_err(|e| e.to_string())?;
        }
        reader
            .SetCurrentMediaType(FIRST_AUDIO, None, &mt)
            .map_err(|e| format!("Windows has no decoder for this audio: {e}"))?;
        Ok(reader)
    }
}

/// Duration in seconds from `MF_PD_DURATION` (100 ns units).
fn duration_seconds(reader: &IMFSourceReader) -> Option<f64> {
    let value = unsafe {
        reader.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
    }
    .ok()?;
    let ticks = u64::try_from(&value).ok()?;
    (ticks > 0).then(|| ticks as f64 / 10_000_000.0)
}

pub fn probe(path: &Path) -> Result<MediaInfo, String> {
    let _mf = MfSession::start()?;
    let reader = open_reader(path)?;
    Ok(MediaInfo {
        duration_seconds: duration_seconds(&reader),
        sample_rate: None,
        channels: None,
        backend: "media-foundation",
    })
}

/// Decodes to 16 kHz mono and hands each chunk to `sink`.
pub fn decode(
    path: &Path,
    sink: &mut dyn FnMut(&[f32]) -> Result<(), crate::AudioError>,
    cancel: &AtomicBool,
    on_progress: &mut dyn FnMut(f32),
) -> Result<(), String> {
    let _mf = MfSession::start()?;
    let reader = open_reader(path)?;
    let total = duration_seconds(&reader);
    let mut decoded_samples = 0u64;
    let mut last_report = -1.0f32;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err("cancelled".into());
        }
        let mut flags = 0u32;
        let mut sample = None;
        unsafe {
            reader
                .ReadSample(
                    FIRST_AUDIO,
                    0,
                    None,
                    Some(&mut flags),
                    None,
                    Some(&mut sample),
                )
                .map_err(|e| format!("decode failed: {e}"))?;
        }
        if flags & (MF_SOURCE_READERF_ENDOFSTREAM.0 as u32) != 0 {
            break;
        }
        let Some(sample) = sample else { continue };
        let buffer = unsafe { sample.ConvertToContiguousBuffer() }.map_err(|e| e.to_string())?;
        let mut ptr = std::ptr::null_mut();
        let mut len = 0u32;
        unsafe { buffer.Lock(&mut ptr, None, Some(&mut len)) }.map_err(|e| e.to_string())?;
        let bytes = unsafe { std::slice::from_raw_parts(ptr, len as usize) };
        let samples: Vec<f32> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_768.0)
            .collect();
        unsafe {
            let _ = buffer.Unlock();
        }
        sink(&samples).map_err(|e| e.to_string())?;
        decoded_samples += samples.len() as u64;
        if let Some(t) = total {
            let p = ((decoded_samples as f64 / 16_000.0 / t) as f32).clamp(0.0, 0.99);
            if p - last_report >= 0.005 {
                last_report = p;
                on_progress(p);
            }
        }
    }
    Ok(())
}
