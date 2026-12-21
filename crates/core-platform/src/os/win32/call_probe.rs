//! Lists processes that record from a microphone right now, for the compound
//! meeting detector, and the audio-session state of a call app for the
//! call-end detector. It only reads Windows audio-session state
//! (`IAudioSessionManager2` on every active endpoint); it never opens a
//! microphone stream itself.
//!
//! Process tree: New Teams records and plays call audio from
//! `msedgewebview2.exe` children of `ms-teams.exe`. Every session process is
//! resolved through its parent chain (Toolhelp snapshot, up to 8 levels) to the
//! first known call-app executable. PIDs can be reused after a parent exits;
//! the chain then may name the wrong parent, which only matters if that parent
//! is a call app too.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2,
    IAudioSessionManager2, IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eRender,
};
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, IsWindowVisible,
};
use windows::core::{BOOL, Interface};

use super::focus_paste::{frontmost_window, process_exe_name, window_title};
use crate::meetings::{
    AudioSessionInfo, MicUser, call_app_exes, is_browser_exe, resolve_call_app_exe,
};

/// Most parents followed when a session process is mapped to its call app.
const MAX_CHAIN: usize = 8;

/// Parent PID and executable name of every running process.
fn process_table() -> HashMap<u32, (u32, String)> {
    let mut out = HashMap::new();
    // SAFETY: the snapshot handle is used only inside this function and closed before return.
    let Ok(snapshot) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return out;
    };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry` is initialised with the correct `dwSize` and lives for each call.
    let mut has_entry = unsafe { Process32FirstW(snapshot, &mut entry) }.is_ok();
    while has_entry {
        let len = entry
            .szExeFile
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.szExeFile.len());
        let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
        out.insert(entry.th32ProcessID, (entry.th32ParentProcessID, name));
        // SAFETY: same snapshot and entry buffer as the call above.
        has_entry = unsafe { Process32NextW(snapshot, &mut entry) }.is_ok();
    }
    // SAFETY: the snapshot handle was returned by CreateToolhelp32Snapshot above.
    let _ = unsafe { CloseHandle(snapshot) };
    out
}

/// Executable names of `pid` and its parents (closest first).
fn exe_chain(table: &HashMap<u32, (u32, String)>, pid: u32) -> Vec<String> {
    let mut chain = Vec::new();
    let mut seen = BTreeSet::new();
    let mut cur = pid;
    while chain.len() < MAX_CHAIN && cur != 0 && seen.insert(cur) {
        let Some((parent, exe)) = table.get(&cur) else {
            break;
        };
        chain.push(exe.clone());
        cur = *parent;
    }
    chain
}

/// `(pid, is_active)` of every audio session on the active endpoints of `flow`.
fn sessions_on(flow: EDataFlow) -> Vec<(u32, bool)> {
    let mut out = Vec::new();
    unsafe {
        let Ok(enumerator) =
            CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return out;
        };
        let Ok(devices) = enumerator.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE) else {
            return out;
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
                let active = control.GetState().ok() == Some(AudioSessionStateActive);
                let Ok(control2) = control.cast::<IAudioSessionControl2>() else {
                    continue;
                };
                if let Ok(pid) = control2.GetProcessId()
                    && pid != 0
                    && pid != std::process::id()
                {
                    out.push((pid, active));
                }
            }
        }
    }
    out
}

/// Audio sessions (capture and render, every active endpoint, so also the
/// communications device) with the call app of each process tree, plus the
/// visible window titles of `app` and of the browsers.
pub fn call_app_state(app: &str) -> (Vec<AudioSessionInfo>, Vec<String>) {
    let initialized = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let capture = sessions_on(eCapture);
    let render = sessions_on(eRender);
    if initialized {
        unsafe { CoUninitialize() };
    }
    let table = process_table();
    let mut sessions = Vec::new();
    for (flow_capture, list) in [(true, capture), (false, render)] {
        for (pid, active) in list {
            let chain = exe_chain(&table, pid);
            let Some(exe) = chain.first().cloned() else {
                continue;
            };
            sessions.push(AudioSessionInfo {
                pid,
                exe,
                call_app_exe: resolve_call_app_exe(&chain).map(str::to_owned),
                capture: flow_capture,
                active,
            });
        }
    }
    let exes = call_app_exes(app);
    let titles = titles_by_exe()
        .into_iter()
        .filter(|(exe, _)| exes.contains(&exe.as_str()) || is_browser_exe(exe))
        .flat_map(|(_, t)| t)
        .collect();
    (sessions, titles)
}

/// PIDs with an active capture session on any active microphone.
fn active_capture_pids() -> BTreeSet<u32> {
    sessions_on(eCapture)
        .into_iter()
        .filter(|(_, active)| *active)
        .map(|(pid, _)| pid)
        .collect()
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
    let table = process_table();
    pids.into_iter()
        .filter_map(|pid| {
            let own = process_exe_name(pid)?;
            // A WebView2 / helper child of a call app counts as the call app.
            let exe = resolve_call_app_exe(&exe_chain(&table, pid))
                .map(str::to_owned)
                .unwrap_or(own);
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
