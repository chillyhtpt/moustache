//! Windows focus tracking, elevated integrity check (`asInvoker` safe),
//! clipboard-preserving paste with sequence verification, and 15s scoped
//! post-paste field observer.

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Threading::{
    AttachThreadInput, GetCurrentThreadId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::System::Variant::VT_BSTR;
use windows::Win32::UI::Accessibility::{CUIAutomation, IUIAutomation, UIA_ValueValuePropertyId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT, KEYEVENTF_KEYUP, SendInput,
    SetFocus, VK_CONTROL, VK_RETURN, VK_V,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, GUITHREADINFO, GetForegroundWindow, GetGUIThreadInfo, GetWindowTextW,
    GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, SetForegroundWindow,
};
use windows::core::PWSTR;

use crate::{ActiveWindow, MOUSTACHE_TAG, PasteConfig, PasteError, PasteOutcome, PasteTarget};

const CF_UNICODETEXT_FMT: u32 = 13;

pub fn frontmost_window() -> Option<ActiveWindow> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let bundle_or_exe = process_exe_name(pid).unwrap_or_else(|| "unknown.exe".into());
    let title = window_title(hwnd);
    let browser_domain = extract_browser_domain(&bundle_or_exe, title.as_deref());
    let app_name = bundle_or_exe
        .strip_suffix(".exe")
        .unwrap_or(&bundle_or_exe)
        .to_owned();
    let is_elevated = is_process_elevated(pid);

    Some(ActiveWindow {
        app_name,
        bundle_or_exe,
        browser_domain,
        window_title: title,
        is_elevated,
        pid,
    })
}

/// Captures the active foreground `HWND`, thread ID, and GUI focus control handle at
/// hotkey key-down, ignoring Moustache's own windows/HUD.
pub fn frontmost_target() -> Option<PasteTarget> {
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.0.is_null() {
        return None;
    }
    let mut pid = 0u32;
    let thread_id = unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
    if pid == std::process::id() {
        return None;
    }
    let mut info = GUITHREADINFO {
        cbSize: std::mem::size_of::<GUITHREADINFO>() as u32,
        ..Default::default()
    };
    let focus_hwnd = if thread_id != 0 && unsafe { GetGUIThreadInfo(thread_id, &mut info) }.is_ok()
    {
        info.hwndFocus.0 as isize
    } else {
        0
    };
    Some(PasteTarget {
        hwnd: hwnd.0 as isize,
        focus_hwnd,
        thread_id,
        pid,
    })
}

fn is_target_restorable(hwnd: HWND) -> bool {
    !hwnd.0.is_null()
        && unsafe { IsWindow(Some(hwnd)).as_bool() }
        && unsafe { IsWindowVisible(hwnd).as_bool() }
        && !unsafe { IsIconic(hwnd).as_bool() }
}

/// Restores focus to `target` using `SetForegroundWindow` (+ `AttachThreadInput`
/// fallback) and polls `GetForegroundWindow()` every 10 ms up to 150 ms.
fn restore_focus(target: &PasteTarget) -> bool {
    if target.hwnd == 0 {
        return false;
    }
    let hwnd = HWND(target.hwnd as *mut core::ffi::c_void);
    if !is_target_restorable(hwnd) {
        return false;
    }
    if unsafe { GetForegroundWindow() } == hwnd {
        return true;
    }
    let _ = unsafe { SetForegroundWindow(hwnd) };
    for _ in 0..5 {
        if unsafe { GetForegroundWindow() } == hwnd {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }

    // Fallback: attach thread input briefly so Windows grants foreground activation cleanly.
    let cur_tid = unsafe { GetCurrentThreadId() };
    let target_tid = target.thread_id;
    let attached = target_tid != 0
        && target_tid != cur_tid
        && unsafe { AttachThreadInput(cur_tid, target_tid, true).as_bool() };
    let _ = unsafe { SetForegroundWindow(hwnd) };
    let _ = unsafe { BringWindowToTop(hwnd) };
    if target.focus_hwnd != 0 {
        let focus = HWND(target.focus_hwnd as *mut core::ffi::c_void);
        if unsafe { IsWindow(Some(focus)).as_bool() } {
            let _ = unsafe { SetFocus(Some(focus)) };
        }
    }
    if attached {
        let _ = unsafe { AttachThreadInput(cur_tid, target_tid, false) };
    }

    for _ in 0..10 {
        if unsafe { GetForegroundWindow() } == hwnd {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let current = unsafe { GetForegroundWindow() };
    current == hwnd
}

pub(super) fn window_title(hwnd: HWND) -> Option<String> {
    let mut buf = [0u16; 512];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    (len > 0).then(|| {
        OsString::from_wide(&buf[..len as usize])
            .to_string_lossy()
            .into_owned()
    })
}

pub(super) fn process_exe_name(pid: u32) -> Option<String> {
    if pid == 0 {
        return None;
    }
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || size == 0 {
            return None;
        }
        let path = OsString::from_wide(&buf[..size as usize])
            .to_string_lossy()
            .into_owned();
        path.rsplit('\\').next().map(str::to_owned)
    }
}

fn is_process_elevated(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe {
        let Ok(proc_handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            // Access denied on SYSTEM / protected higher-integrity process.
            return true;
        };
        let mut token = HANDLE::default();
        let elevated = if OpenProcessToken(proc_handle, TOKEN_QUERY, &mut token).is_ok() {
            let mut elevation = TOKEN_ELEVATION::default();
            let mut returned = 0u32;
            let ok = GetTokenInformation(
                token,
                TokenElevation,
                Some(&mut elevation as *mut _ as *mut _),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
            .is_ok();
            let _ = CloseHandle(token);
            ok && elevation.TokenIsElevated != 0
        } else {
            false
        };
        let _ = CloseHandle(proc_handle);
        elevated
    }
}

fn extract_browser_domain(exe: &str, title: Option<&str>) -> Option<String> {
    let lower_exe = exe.to_ascii_lowercase();
    if !matches!(
        lower_exe.as_str(),
        "chrome.exe" | "msedge.exe" | "brave.exe" | "arc.exe" | "firefox.exe"
    ) {
        return None;
    }
    let title = title?.to_ascii_lowercase();
    for (needle, domain) in [
        ("gmail", "mail.google.com"),
        ("google docs", "docs.google.com"),
        ("google meet", "meet.google.com"),
        ("slack", "app.slack.com"),
        ("github", "github.com"),
        ("notion", "notion.so"),
        ("linear", "linear.app"),
    ] {
        if title.contains(needle) {
            return Some(domain.to_owned());
        }
    }
    None
}

pub fn read_focused_text(max_chars: usize) -> Option<String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let uia: Result<IUIAutomation, _> =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER);
        let result = uia.ok().and_then(|automation| {
            let elem = automation.GetFocusedElement().ok()?;
            let val = elem
                .GetCurrentPropertyValue(UIA_ValueValuePropertyId)
                .ok()?;
            let inner = &*val.Anonymous.Anonymous;
            if inner.vt != VT_BSTR {
                return None;
            }
            let text = String::try_from(&*inner.Anonymous.bstrVal).ok()?;
            if text.is_empty() {
                None
            } else {
                Some(text.chars().take(max_chars).collect())
            }
        });
        CoUninitialize();
        result
    }
}

pub fn watch_post_paste_edits(
    expected_pid: u32,
    window_ms: u64,
    on_text: Box<dyn Fn(String) + Send + Sync>,
) {
    let bounded_ms = window_ms.min(15_000);
    std::thread::Builder::new()
        .name("moustache-win32-learn".into())
        .spawn(move || {
            let deadline = Instant::now() + Duration::from_millis(bounded_ms);
            std::thread::sleep(Duration::from_millis(450));
            let mut last = String::new();
            while Instant::now() < deadline {
                let Some(win) = frontmost_window() else {
                    break;
                };
                if win.pid != expected_pid {
                    break;
                }
                if let Some(current) = read_focused_text(8192)
                    && current != last
                {
                    last = current.clone();
                    on_text(current);
                }
                std::thread::sleep(Duration::from_millis(750));
            }
        })
        .ok();
}

struct ClipboardGuard;

impl ClipboardGuard {
    fn open() -> Result<Self, PasteError> {
        for _ in 0..8 {
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Ok(Self);
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        Err(PasteError::Clipboard("clipboard busy".into()))
    }
}

impl Drop for ClipboardGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseClipboard();
        }
    }
}

fn read_clipboard_unicode() -> Option<String> {
    let _guard = ClipboardGuard::open().ok()?;
    let handle = unsafe { GetClipboardData(CF_UNICODETEXT_FMT) }.ok()?;
    let ptr = unsafe { GlobalLock(windows::Win32::Foundation::HGLOBAL(handle.0)) } as *const u16;
    if ptr.is_null() {
        return None;
    }
    let mut len = 0usize;
    unsafe {
        while *ptr.add(len) != 0 {
            len += 1;
        }
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len) };
    let text = String::from_utf16_lossy(slice);
    unsafe {
        let _ = GlobalUnlock(windows::Win32::Foundation::HGLOBAL(handle.0));
    }
    Some(text)
}

fn write_clipboard_unicode(text: &str) -> Result<u32, PasteError> {
    let _guard = ClipboardGuard::open()?;
    unsafe { EmptyClipboard() }.map_err(|e| PasteError::Clipboard(e.to_string()))?;
    let wide: Vec<u16> = OsString::from(text).encode_wide().chain(Some(0)).collect();
    let bytes = wide.len() * std::mem::size_of::<u16>();
    let hmem = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }
        .map_err(|e| PasteError::Clipboard(e.to_string()))?;
    let dst = unsafe { GlobalLock(hmem) } as *mut u16;
    if dst.is_null() {
        return Err(PasteError::Clipboard("GlobalLock failed".into()));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        let _ = GlobalUnlock(hmem);
        SetClipboardData(CF_UNICODETEXT_FMT, Some(HANDLE(hmem.0)))
            .map_err(|e| PasteError::Clipboard(e.to_string()))?;
    }
    Ok(unsafe { GetClipboardSequenceNumber() })
}

pub fn copy_text(text: &str) -> Result<(), PasteError> {
    write_clipboard_unicode(text)?;
    Ok(())
}

pub fn send_enter() -> Result<(), PasteError> {
    let inputs = [kbd_input(VK_RETURN.0, false), kbd_input(VK_RETURN.0, true)];
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(PasteError::Input("SendInput Enter failed".into()));
    }
    Ok(())
}

pub fn insert_text(
    text: &str,
    captured_target: Option<&PasteTarget>,
    config: PasteConfig,
) -> Result<PasteOutcome, PasteError> {
    if config.paste_into_original_app
        && let Some(orig) = captured_target
        && orig.hwnd != 0
        && !restore_focus(orig)
    {
        copy_text(text)?;
        return Ok(PasteOutcome::CopiedNoTarget);
    }

    let target = frontmost_window();
    if target.as_ref().is_some_and(|w| w.is_elevated) {
        copy_text(text)?;
        return Ok(PasteOutcome::CopiedElevatedTarget);
    }

    let snapshot = config
        .restore_clipboard
        .then(read_clipboard_unicode)
        .flatten();
    let seq = write_clipboard_unicode(text)?;
    // Short adaptive settle (30 ms) after clipboard write before synthetic Ctrl+V.
    std::thread::sleep(Duration::from_millis(30));

    let inputs = [
        kbd_input(VK_CONTROL.0, false),
        kbd_input(VK_V.0, false),
        kbd_input(VK_V.0, true),
        kbd_input(VK_CONTROL.0, true),
    ];
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err(PasteError::Input("SendInput Ctrl+V failed".into()));
    }

    if let Some(prev) = snapshot {
        let delay = Duration::from_millis(u64::from(config.restore_delay_ms.clamp(250, 1000)));
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            if unsafe { GetClipboardSequenceNumber() } == seq {
                let _ = write_clipboard_unicode(&prev);
            }
        });
    }
    Ok(PasteOutcome::Pasted)
}

fn kbd_input(vk: u16, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    KEYBD_EVENT_FLAGS(0)
                },
                time: 0,
                dwExtraInfo: MOUSTACHE_TAG,
            },
        },
    }
}
