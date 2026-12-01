//! Lists macOS processes that currently record from a microphone, without
//! ever opening a microphone stream from Moustache itself.
//!
//! Uses CoreAudio `kAudioHardwarePropertyProcessObjectList` +
//! `kAudioProcessPropertyIsRunningInput` + `NSWorkspace::runningApplications`.

use std::collections::BTreeSet;
use std::ffi::c_void;
use std::ptr::NonNull;

use objc2_app_kit::NSWorkspace;
use objc2_core_audio::{
    AudioObjectGetPropertyData, AudioObjectGetPropertyDataSize, AudioObjectID,
    AudioObjectPropertyAddress, kAudioHardwarePropertyProcessObjectList,
    kAudioObjectPropertyElementMain, kAudioObjectPropertyScopeGlobal, kAudioObjectSystemObject,
    kAudioProcessPropertyIsRunningInput, kAudioProcessPropertyPID,
};

use crate::meetings::MicUser;

fn active_input_pids() -> BTreeSet<u32> {
    let mut pids = BTreeSet::new();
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
        return pids;
    }
    let count = (size as usize) / std::mem::size_of::<AudioObjectID>();
    let mut objects = vec![0 as AudioObjectID; count];
    let mut actual_size = size;
    let status = unsafe {
        AudioObjectGetPropertyData(
            kAudioObjectSystemObject as AudioObjectID,
            NonNull::from(&addr),
            0,
            std::ptr::null(),
            NonNull::from(&mut actual_size),
            NonNull::new_unchecked(objects.as_mut_ptr().cast::<c_void>()),
        )
    };
    if status != 0 {
        return pids;
    }

    for obj in objects {
        let mut running: u32 = 0;
        let mut rsize = std::mem::size_of::<u32>() as u32;
        let raddr = AudioObjectPropertyAddress {
            mSelector: kAudioProcessPropertyIsRunningInput,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMain,
        };
        let rs = unsafe {
            AudioObjectGetPropertyData(
                obj,
                NonNull::from(&raddr),
                0,
                std::ptr::null(),
                NonNull::from(&mut rsize),
                NonNull::new_unchecked(std::ptr::from_mut(&mut running).cast::<c_void>()),
            )
        };
        if rs != 0 || running == 0 {
            continue;
        }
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
        if ps == 0 && pid > 0 {
            pids.insert(pid as u32);
        }
    }
    pids
}

pub fn mic_users() -> Vec<MicUser> {
    let pids = active_input_pids();
    if pids.is_empty() {
        return Vec::new();
    }
    let ws = NSWorkspace::sharedWorkspace();
    let running = ws.runningApplications();
    let front = super::focus_paste::frontmost_window();
    let mut out = Vec::new();

    for app in running.iter() {
        let pid = app.processIdentifier();
        if pid <= 0 || !pids.contains(&(pid as u32)) {
            continue;
        }
        let bundle = app
            .bundleIdentifier()
            .map(|s| s.to_string())
            .or_else(|| app.localizedName().map(|s| s.to_string()))
            .unwrap_or_default();
        if bundle.is_empty() {
            continue;
        }
        let mut titles = Vec::new();
        let mut domain = None;
        if let Some(f) = &front
            && f.pid == pid as u32
        {
            if let Some(t) = &f.window_title {
                titles.push(t.clone());
            }
            domain = f.browser_domain.clone();
        }
        out.push(MicUser {
            pid: pid as u32,
            exe: bundle,
            window_titles: titles,
            domain,
        });
    }
    out
}
