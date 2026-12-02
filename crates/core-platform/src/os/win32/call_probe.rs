//! Lists processes that record from a microphone right now, for the compound
//! meeting detector. It only reads Windows audio-session state
//! (`IAudioSessionManager2` on every active capture endpoint); it never opens a
//! microphone stream itself.

use std::collections::{BTreeMap, BTreeSet};

use windows::Win32::Foundation::{HWND, LPARAM};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, IAudioSessionControl2, IAudioSessionManager2,
    IMMDeviceEnumerator, MMDeviceEnumerator, eCapture,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, Interface};

use super::focus_paste::{frontmost_window, process_exe_name, window_title};
use crate::meetings::MicUser;

/// PIDs with an active capture session on any active microphone.
fn active_capture_pids() -> BTreeSet<u32> {
    let mut pids = BTreeSet::new();
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return pids;
        };
        let Ok(devices) = enumerator.EnumAudioEndpoints(eCapture, DEVICE_STATE_ACTIVE) else {
            return pids;
        };
        let count = devices.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(device) = devices.Item(i) else {
                continue;
            };
            let Ok(manager) = device.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(sessions) = manager.GetSessionEnumerator() else {
                continue;
            };
            let n = sessions.GetCount().unwrap_or(0);
            for j in 0..n {
                let Ok(control) = sessions.GetSession(j) else {
                    continue;
                };
                if control.GetState().ok() != Some(AudioSessionStateActive) {
                    continue;
                }
                let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if let Ok(pid) = control2.GetProcessId()
                    && pid != 0
                    && pid != std::process::id()
                {
                    pids.insert(pid);
                }
            }
        }
    }
    pids
}

unsafe extern "system" fn collect_window(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let out = unsafe { &mut *(lparam.0 as *mut Vec<(u32, String)>) };
    if unsafe { IsWindowVisible(hwnd) }.as_bool()
        && let Some(title) = window_title(hwnd)
    {
        let mut pid = 0u32;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        out.push((pid, title));
    }
    BOOL(1)
}

/// Visible top-level window titles grouped by lowercase executable name.
fn titles_by_exe() -> BTreeMap<String, Vec<String>> {
    let mut windows: Vec<(u32, String)> = Vec::new();
    unsafe {
        let _ = EnumWindows(
            Some(collect_window),
            LPARAM(&mut windows as *mut Vec<(u32, String)> as isize),
        );
    }
    let mut names: BTreeMap<u32, Option<String>> = BTreeMap::new();
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (pid, title) in windows {
        let exe = names
            .entry(pid)
            .or_insert_with(|| process_exe_name(pid).map(|e| e.to_lowercase()))
            .clone();
        if let Some(exe) = exe {
            out.entry(exe).or_default().push(title);
        }
    }
    out
}

/// Current microphone users with the context the detector needs.
pub fn mic_users() -> Vec<MicUser> {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let pids = active_capture_pids();
    if initialized {
        unsafe { CoUninitialize() };
    }
    if pids.is_empty() {
        return Vec::new();
    }
    let titles = titles_by_exe();
    let front = frontmost_window();
    pids.into_iter()
        .filter_map(|pid| {
            let exe = process_exe_name(pid)?;
            let key = exe.to_lowercase();
            let domain = front
                .as_ref()
                .filter(|w| w.bundle_or_exe.eq_ignore_ascii_case(&exe))
                .and_then(|w| w.browser_domain.clone());
            Some(MicUser {
                pid,
                window_titles: titles.get(&key).cloned().unwrap_or_default(),
                exe,
                domain,
            })
        })
        .collect()
}
