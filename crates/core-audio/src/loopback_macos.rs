//! macOS 14.2+ CoreAudio Process Tap loopback (`CATapDescription` excluding
//! Moustache's own PID) with ScreenCaptureKit availability check fallback.
//!
//! Real-time safety:
//! - The CoreAudio `AudioDeviceIOProc` callback ONLY copies float PCM frames
//!   into a preallocated lock-free SPSC `ringbuf` (ZERO allocations, ZERO locks).
//! - A dedicated worker thread (`moustache-meeting-loopback`) drains the SPSC
//!   ring, downmixes/resamples to 16 kHz mono via `StreamingResampler`, keeps
//!   wall-clock alignment with `SilenceClock`, and writes into the meeting ring.

use std::ffi::c_void;
use std::ptr::{NonNull, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use objc2::AnyThread;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject};
use objc2_core_audio::{
    AudioDeviceCreateIOProcID, AudioDeviceDestroyIOProcID, AudioDeviceIOProcID, AudioDeviceStart,
    AudioDeviceStop, AudioHardwareCreateAggregateDevice, AudioHardwareCreateProcessTap,
    AudioHardwareDestroyAggregateDevice, AudioHardwareDestroyProcessTap,
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, CATapDescription, CATapMuteBehavior,
    kAudioAggregateDeviceIsPrivateKey, kAudioAggregateDeviceNameKey,
    kAudioAggregateDeviceTapAutoStartKey, kAudioAggregateDeviceTapListKey,
    kAudioAggregateDeviceUIDKey, kAudioHardwarePropertyProcessObjectList,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
    kAudioProcessPropertyPID, kAudioSubTapUIDKey, kAudioTapPropertyFormat,
};
use objc2_core_audio_types::{AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp};
use objc2_core_foundation::CFDictionary;
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSString};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

use super::SilenceClock;
use crate::{AudioError, RingProducer, StreamingResampler};

const RAW_RING_SAMPLES: usize = 48_000 * 8;
const WORKER_TICK: Duration = Duration::from_millis(8);
const SILENCE_SLACK: Duration = Duration::from_millis(60);

struct IoTapState {
    prod: HeapProd<f32>,
    channels: usize,
}

fn find_own_process_object() -> Option<AudioObjectID> {
    let own_pid = std::process::id() as i32;
    let addr = AudioObjectPropertyAddress {
        mSelector: kAudioHardwarePropertyProcessObjectList,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let mut size: u32 = 0;
    let status = unsafe {
        AudioObjectGetPropertyDataSize(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&addr),
            0,
            std::ptr::null(),
            NonNull::from(&mut size),
        )
    };
    if status != 0 || size == 0 {
        return None;
    }
    let count = (size as usize) / std::mem::size_of::<AudioObjectID>();
    let mut objs = vec![0 as AudioObjectID; count];
    let mut actual = size;
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&addr),
            0,
            std::ptr::null(),
            NonNull::from(&mut actual),
            NonNull::new_unchecked(objs.as_mut_ptr().cast::<c_void>()),
        )
    };
    if status != 0 {
        return None;
    }
    for obj in objs {
        let mut pid: i32 = 0;
        let mut psize = std::mem::size_of::<i32>() as u32;
        let paddr = AudioObjectPropertyAddress {
            mSelector: kAudioProcessPropertyPID,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let ps = unsafe {
            AudioObjectGetPropertyData(
                obj,
                NonNull::from(&paddr),
                0,
                std::ptr::null(),
                NonNull::from(&mut psize),
                NonNull::new_unchecked(std::ptr::from_mut(&mut pid).cast::<c_void>()),
            )
        };
        if ps == 0 && pid == own_pid {
            return Some(obj);
        }
    }
    None
}

unsafe extern "C-unwind" fn io_proc(
    _in_device: AudioObjectID,
    _in_now: NonNull<AudioTimeStamp>,
    in_input_data: NonNull<AudioBufferList>,
    _in_input_time: NonNull<AudioTimeStamp>,
    _out_output_data: NonNull<AudioBufferList>,
    _in_output_time: NonNull<AudioTimeStamp>,
    in_client_data: *mut c_void,
) -> i32 {
    if in_client_data.is_null() {
        return 0;
    }
    let state = unsafe { &mut *(in_client_data as *mut IoTapState) };
    let abl = unsafe { in_input_data.as_ref() };
    let num_buffers = abl.mNumberBuffers as usize;
    if num_buffers == 0 {
        return 0;
    }
    let buffers = unsafe { std::slice::from_raw_parts(abl.mBuffers.as_ptr(), num_buffers) };
    if num_buffers == 1 {
        let b = &buffers[0];
        if !b.mData.is_null() && b.mDataByteSize > 0 {
            let n_floats = (b.mDataByteSize as usize) / std::mem::size_of::<f32>();
            let slice = unsafe { std::slice::from_raw_parts(b.mData.cast::<f32>(), n_floats) };
            let _ = state.prod.push_slice(slice);
        }
    } else if state.channels >= 2 && num_buffers >= 2 {
        // Non-interleaved buffers: interleave into `prod` using a small stack chunk.
        let frames = (buffers[0].mDataByteSize as usize) / std::mem::size_of::<f32>();
        let ch0 = if buffers[0].mData.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(buffers[0].mData.cast::<f32>(), frames) }
        };
        let ch1 = if buffers[1].mData.is_null() {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(buffers[1].mData.cast::<f32>(), frames) }
        };
        let n = ch0.len().min(ch1.len());
        let mut tmp = [0.0f32; 256];
        let mut i = 0;
        while i < n {
            let chunk = (n - i).min(128);
            for j in 0..chunk {
                tmp[j * 2] = ch0[i + j];
                tmp[j * 2 + 1] = ch1[i + j];
            }
            let _ = state.prod.push_slice(&tmp[..chunk * 2]);
            i += chunk;
        }
    }
    0
}

fn cstr_to_nsstring(s: &std::ffi::CStr) -> Retained<NSString> {
    NSString::from_str(&s.to_string_lossy())
}

fn has_screencapturekit_fallback() -> bool {
    AnyClass::get(c"SCStream").is_some()
}

struct TapCleanup {
    tap_id: AudioObjectID,
    agg_id: AudioObjectID,
    io_proc_id: AudioDeviceIOProcID,
    state_ptr: *mut IoTapState,
}

impl Drop for TapCleanup {
    fn drop(&mut self) {
        unsafe {
            if self.io_proc_id.is_some() {
                let _ = AudioDeviceStop(self.agg_id, self.io_proc_id);
                let _ = AudioDeviceDestroyIOProcID(self.agg_id, self.io_proc_id);
            }
            if self.agg_id != 0 {
                let _ = AudioHardwareDestroyAggregateDevice(self.agg_id);
            }
            if self.tap_id != 0 {
                let _ = AudioHardwareDestroyProcessTap(self.tap_id);
            }
            if !self.state_ptr.is_null() {
                drop(Box::from_raw(self.state_ptr));
            }
        }
    }
}

pub(crate) fn spawn_process_loopback(
    prod: RingProducer,
    stop: Arc<AtomicBool>,
    _remote_segments: Arc<AtomicU64>,
    _signal: Arc<crate::device_events::DeviceChangeSignal>,
) -> Result<JoinHandle<()>, AudioError> {
    let (ready_tx, ready_rx) = mpsc::channel::<Result<(), AudioError>>();
    let handle = std::thread::Builder::new()
        .name("moustache-meeting-loopback".into())
        .spawn(move || loopback_thread(prod, &stop, &ready_tx))
        .map_err(|e| AudioError::StreamOpen(format!("macOS loopback spawn failed: {e}")))?;

    match ready_rx.recv() {
        Ok(Ok(())) => Ok(handle),
        Ok(Err(err)) => {
            let _ = handle.join();
            Err(err)
        }
        Err(_) => {
            let _ = handle.join();
            Err(AudioError::StreamOpen(
                "macOS loopback thread exited before start".into(),
            ))
        }
    }
}

fn open_coreaudio_tap() -> Result<(TapCleanup, HeapCons<f32>, u32, usize), AudioError> {
    let exclude: Retained<NSArray<NSNumber>> = match find_own_process_object() {
        Some(obj) => {
            let num = NSNumber::new_u32(obj);
            NSArray::from_slice(&[&*num])
        }
        None => NSArray::new(),
    };

    let desc = unsafe {
        CATapDescription::initStereoGlobalTapButExcludeProcesses(
            CATapDescription::alloc(),
            &exclude,
        )
    };
    unsafe {
        desc.setMuteBehavior(CATapMuteBehavior::Unmuted);
        desc.setPrivate(true);
    }

    let mut tap_id: AudioObjectID = 0;
    let status = unsafe { AudioHardwareCreateProcessTap(Some(&desc), &mut tap_id) };
    if status != 0 || tap_id == 0 {
        let sck_note = if has_screencapturekit_fallback() {
            " (ScreenCaptureKit is available on this Mac; check System Settings > Privacy & Security > System Audio Recording Only)"
        } else {
            ""
        };
        return Err(AudioError::StreamOpen(format!(
            "macOS system audio capture requires macOS 14.2+ and System Audio Recording permission (CoreAudio tap error {status}){sck_note}"
        )));
    }

    let mut asbd: AudioStreamBasicDescription = unsafe { std::mem::zeroed() };
    let mut asbd_size = std::mem::size_of::<AudioStreamBasicDescription>() as u32;
    let fmt_addr = AudioObjectPropertyAddress {
        mSelector: kAudioTapPropertyFormat,
        mScope: kAudioObjectPropertyScopeGlobal,
        mElement: kAudioObjectPropertyElementMain,
    };
    let fmt_status = unsafe {
        AudioObjectGetPropertyData(
            tap_id,
            NonNull::from(&fmt_addr),
            0,
            std::ptr::null(),
            NonNull::from(&mut asbd_size),
            NonNull::new_unchecked(std::ptr::from_mut(&mut asbd).cast::<c_void>()),
        )
    };
    let sample_rate = if fmt_status == 0 && asbd.mSampleRate >= 8_000.0 {
        asbd.mSampleRate.round() as u32
    } else {
        48_000
    };
    let channels = if fmt_status == 0 && asbd.mChannelsPerFrame > 0 {
        asbd.mChannelsPerFrame as usize
    } else {
        2
    };

    let tap_uid = unsafe { desc.UUID().UUIDString() };
    let sub_tap_key = cstr_to_nsstring(kAudioSubTapUIDKey);
    let sub_tap_obj: &AnyObject = &tap_uid;
    let sub_tap_dict: Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_slices(&[&*sub_tap_key as &NSString], &[sub_tap_obj]);
    let tap_list_entry: &AnyObject = &sub_tap_dict;
    let tap_list = NSArray::from_slice(&[tap_list_entry]);

    let agg_uid = NSString::from_str(&format!("com.moustache.desktop.tap.{}", std::process::id()));
    let agg_name = NSString::from_str("Moustache Meeting Tap");
    let bool_yes = NSNumber::new_bool(true);

    let k_uid = cstr_to_nsstring(kAudioAggregateDeviceUIDKey);
    let k_name = cstr_to_nsstring(kAudioAggregateDeviceNameKey);
    let k_private = cstr_to_nsstring(kAudioAggregateDeviceIsPrivateKey);
    let k_autostart = cstr_to_nsstring(kAudioAggregateDeviceTapAutoStartKey);
    let k_taps = cstr_to_nsstring(kAudioAggregateDeviceTapListKey);

    let keys: [&NSString; 5] = [&k_uid, &k_name, &k_private, &k_autostart, &k_taps];
    let vals: [&AnyObject; 5] = [&agg_uid, &agg_name, &bool_yes, &bool_yes, &tap_list];
    let agg_dict: Retained<NSDictionary<NSString, AnyObject>> =
        NSDictionary::from_slices(&keys, &vals);
    let cf_dict: &CFDictionary = unsafe { &*Retained::as_ptr(&agg_dict).cast::<CFDictionary>() };

    let mut agg_id: AudioObjectID = 0;
    let agg_status =
        unsafe { AudioHardwareCreateAggregateDevice(cf_dict, NonNull::from(&mut agg_id)) };
    if agg_status != 0 || agg_id == 0 {
        unsafe {
            let _ = AudioHardwareDestroyProcessTap(tap_id);
        }
        return Err(AudioError::StreamOpen(format!(
            "AudioHardwareCreateAggregateDevice failed ({agg_status})"
        )));
    }

    let (io_prod, io_cons) = HeapRb::<f32>::new(RAW_RING_SAMPLES).split();
    let state_ptr = Box::into_raw(Box::new(IoTapState {
        prod: io_prod,
        channels,
    }));
    let mut io_proc_id: AudioDeviceIOProcID = None;
    let io_status = unsafe {
        AudioDeviceCreateIOProcID(
            agg_id,
            Some(io_proc),
            state_ptr.cast::<c_void>(),
            NonNull::from(&mut io_proc_id),
        )
    };
    if io_status != 0 || io_proc_id.is_none() {
        let _cleanup = TapCleanup {
            tap_id,
            agg_id,
            io_proc_id: None,
            state_ptr,
        };
        return Err(AudioError::StreamOpen(format!(
            "AudioDeviceCreateIOProcID failed ({io_status})"
        )));
    }

    let start_status = unsafe { AudioDeviceStart(agg_id, io_proc_id) };
    if start_status != 0 {
        let _cleanup = TapCleanup {
            tap_id,
            agg_id,
            io_proc_id,
            state_ptr,
        };
        return Err(AudioError::StreamOpen(format!(
            "AudioDeviceStart failed ({start_status})"
        )));
    }

    Ok((
        TapCleanup {
            tap_id,
            agg_id,
            io_proc_id,
            state_ptr,
        },
        io_cons,
        sample_rate,
        channels,
    ))
}

fn loopback_thread(
    mut prod: RingProducer,
    stop: &AtomicBool,
    ready: &Sender<Result<(), AudioError>>,
) {
    let (_guard, mut io_cons, sample_rate, channels) = match open_coreaudio_tap() {
        Ok(opened) => opened,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };

    let mut resampler = match StreamingResampler::new(sample_rate, channels) {
        Ok(r) => r,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let _ = ready.send(Ok(()));
    tracing::info!(
        sample_rate,
        channels,
        "macOS CoreAudio process tap started (excluding own PID)"
    );

    let started = Instant::now();
    let mut clock = SilenceClock::new(sample_rate, SILENCE_SLACK);
    let mut raw = vec![0.0f32; 4_096 * channels.max(1)];
    let mut out_16k = Vec::with_capacity(16_000);

    while !stop.load(Ordering::Acquire) {
        let n = io_cons.pop_slice(&mut raw);
        if n > 0 {
            let frames = (n / channels.max(1)) as u64;
            clock.record(frames);
            out_16k.clear();
            resampler.downmix_and_resample(&raw[..n], &mut out_16k);
            prod.push_mono_slice(&out_16k);
        } else {
            let due_frames = clock.zero_frames_due(started.elapsed());
            if due_frames > 0 {
                let due_samples = (due_frames as usize) * channels;
                let mut rem = due_samples;
                let zeros = [0.0f32; 2_048];
                while rem > 0 {
                    let chunk = rem.min(zeros.len());
                    out_16k.clear();
                    resampler.downmix_and_resample(&zeros[..chunk], &mut out_16k);
                    prod.push_mono_slice(&out_16k);
                    rem -= chunk;
                }
            }
            std::thread::sleep(WORKER_TICK);
        }
    }
    let _ = null_mut::<c_void>();
}
