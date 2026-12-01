//! Dedicated Windows `WH_KEYBOARD_LL` hook thread:
//! - Swallows Caps Lock when bound and clears initial toggle state cleanly.
//! - Lets `Shift + CapsLock` pass through to Windows unmodified.
//! - Filters `AltGr` phantom `VK_LCONTROL` (`scanCode == 0x21D` / `LLKHF_EXTENDED` check).
//! - Masks stray Win/Alt menu activations with inert `VK_F24`.
//! - Reinstalls hooks automatically across lock/unlock (`WM_WTSSESSION_CHANGE`)
//!   and sleep/resume (`WM_POWERBROADCAST`).

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread::JoinHandle;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VK_CAPITAL, VK_ESCAPE, VK_F24, VK_LCONTROL, VK_LMENU, VK_LSHIFT,
    VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    HHOOK, KBDLLHOOKSTRUCT, MSG, PostThreadMessageW, RegisterClassW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WINDOW_STYLE, WM_KEYDOWN, WM_KEYUP,
    WM_POWERBROADCAST, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_WTSSESSION_CHANGE, WNDCLASSW,
};
use windows::core::w;

use crate::{HookEvent, HookOptions, PlatformError};

pub(super) const MOUSTACHE_TAG: usize = 0x4D4F_5553; // "MOUS"

const WM_REINSTALL: u32 = 0x8000 + 0x5A;
const WTS_CONSOLE_CONNECT: usize = 0x1;
const WTS_REMOTE_CONNECT: usize = 0x3;
const WTS_SESSION_UNLOCK: usize = 0x8;
const PBT_APMRESUMESUSPEND: usize = 0x7;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

struct HookRuntime {
    options: HookOptions,
    on_event: Arc<dyn Fn(HookEvent) + Send + Sync>,
    caps_swallowed_down: bool,
    alt_or_win_held: bool,
    mask_sent: bool,
}

thread_local! {
    static HOOK_STATE: RefCell<Option<HookRuntime>> = const { RefCell::new(None) };
}

static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);

#[derive(Default)]
pub struct Win32Hook {
    running: Arc<AtomicBool>,
    thread_id: u32,
    handle: Option<JoinHandle<()>>,
}

impl Win32Hook {
    pub fn start(
        &mut self,
        options: HookOptions,
        on_event: Box<dyn Fn(HookEvent) + Send + Sync>,
    ) -> Result<(), PlatformError> {
        if self.handle.is_some() {
            return Ok(());
        }
        if options.suppress_caps_lock_toggle && options.trigger == crate::TriggerKey::CapsLock {
            ensure_caps_lock_off();
        }
        let callback: Arc<dyn Fn(HookEvent) + Send + Sync> = Arc::from(on_event);
        let (tx, rx) = std::sync::mpsc::channel::<Result<u32, String>>();
        self.running.store(true, Ordering::SeqCst);
        let running = Arc::clone(&self.running);

        let handle = std::thread::Builder::new()
            .name("moustache-win32-hook".into())
            .spawn(move || hook_loop(options, callback, running, &tx))
            .map_err(|e| PlatformError::Hook(e.to_string()))?;

        let tid = rx
            .recv()
            .map_err(|_| PlatformError::Hook("hook thread terminated prematurely".into()))?
            .map_err(PlatformError::Hook)?;

        self.thread_id = tid;
        self.handle = Some(handle);
        Ok(())
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            self.thread_id = 0;
        }
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Win32Hook {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Ensures Caps Lock begins untoggled without feeding back into the hook (`MOUSTACHE_TAG`).
fn ensure_caps_lock_off() {
    unsafe {
        if GetKeyState(i32::from(VK_CAPITAL.0)) & 1 != 0 {
            let _ = send_vk_tap(VK_CAPITAL.0, true);
        }
    }
}

/// Sends an untagged native Caps Lock press/release when `SingleTapPolicy::ToggleNativeCapsLock`
/// explicitly forwards a quick single tap.
pub fn send_native_caps_lock_toggle() -> Result<(), PlatformError> {
    // Tagged with `MOUSTACHE_TAG` so our own hook passes it directly to Windows to toggle state.
    send_vk_tap(VK_CAPITAL.0, true).map_err(PlatformError::Hook)
}

fn send_vk_tap(vk: u16, tagged: bool) -> Result<(), String> {
    let extra = if tagged { MOUSTACHE_TAG } else { 0 };
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                    wScan: 0,
                    dwFlags: KEYBD_EVENT_FLAGS(0),
                    time: 0,
                    dwExtraInfo: extra,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk),
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: extra,
                },
            },
        },
    ];
    let sent = unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
    if sent != inputs.len() as u32 {
        return Err("SendInput failed to inject key tap".into());
    }
    Ok(())
}

fn send_inert_menu_mask() {
    let _ = send_vk_tap(VK_F24.0, true);
}

fn install_keyboard_hook() -> Result<HHOOK, String> {
    unsafe {
        let module = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(module.into()), 0)
            .map_err(|e| format!("SetWindowsHookExW(WH_KEYBOARD_LL) failed: {e}"))
    }
}

fn hook_loop(
    options: HookOptions,
    on_event: Arc<dyn Fn(HookEvent) + Send + Sync>,
    running: Arc<AtomicBool>,
    ready: &std::sync::mpsc::Sender<Result<u32, String>>,
) {
    HOOK_STATE.with_borrow_mut(|slot| {
        *slot = Some(HookRuntime {
            options,
            on_event: Arc::clone(&on_event),
            caps_swallowed_down: false,
            alt_or_win_held: false,
            mask_sent: false,
        });
    });

    let mut hook = match install_keyboard_hook() {
        Ok(h) => h,
        Err(err) => {
            let _ = ready.send(Err(err));
            return;
        }
    };
    let tid = unsafe { GetCurrentThreadId() };
    let watcher = unsafe { create_session_watcher(tid) };
    let _ = ready.send(Ok(tid));

    let mut msg = MSG::default();
    while running.load(Ordering::Relaxed) && unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if msg.message == WM_REINSTALL {
            if let Ok(new_hook) = install_keyboard_hook() {
                unsafe {
                    let _ = UnhookWindowsHookEx(hook);
                }
                hook = new_hook;
                on_event(HookEvent::SessionResumed);
                tracing::info!("reinstalled Win32 keyboard hook after session/power resume");
            }
            continue;
        }
        unsafe {
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        if let Some(hwnd) = watcher {
            let _ = WTSUnRegisterSessionNotification(hwnd);
            let _ = DestroyWindow(hwnd);
        }
        let _ = UnhookWindowsHookEx(hook);
    }
    HOOK_STATE.with_borrow_mut(|slot| *slot = None);
}

unsafe extern "system" fn watcher_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let should_reinstall = match msg {
        WM_WTSSESSION_CHANGE => matches!(
            wparam.0,
            WTS_SESSION_UNLOCK | WTS_CONSOLE_CONNECT | WTS_REMOTE_CONNECT
        ),
        WM_POWERBROADCAST => matches!(wparam.0, PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC),
        _ => false,
    };
    if should_reinstall {
        let tid = HOOK_THREAD_ID.load(Ordering::Relaxed);
        if tid != 0 {
            unsafe {
                let _ = PostThreadMessageW(tid, WM_REINSTALL, WPARAM(0), LPARAM(0));
            }
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe fn create_session_watcher(thread_id: u32) -> Option<HWND> {
    HOOK_THREAD_ID.store(thread_id, Ordering::Relaxed);
    let class = WNDCLASSW {
        lpfnWndProc: Some(watcher_proc),
        lpszClassName: w!("MoustacheSessionWatcher"),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("MoustacheSessionWatcher"),
            None,
            WINDOW_STYLE::default(),
            0,
            0,
            0,
            0,
            None,
            None,
            None,
            None,
        )
        .ok()?;
        if WTSRegisterSessionNotification(hwnd, 0).is_err() {
            let _ = DestroyWindow(hwnd);
            return None;
        }
        Some(hwnd)
    }
}

#[inline]
fn is_shift_held() -> bool {
    unsafe {
        (GetAsyncKeyState(i32::from(VK_LSHIFT.0)) as u16 & 0x8000 != 0)
            || (GetAsyncKeyState(i32::from(VK_RSHIFT.0)) as u16 & 0x8000 != 0)
    }
}

#[inline]
fn is_altgr_phantom_ctrl(vk: u16, scan_code: u32) -> bool {
    // European layouts emit a synthetic LCtrl with extended-bit / scan code 0x21D right before RMENU.
    vk == VK_LCONTROL.0 && scan_code == 0x21D
}

#[inline]
fn is_win_or_alt(vk: u16) -> bool {
    matches!(
        vk,
        x if x == VK_LWIN.0 || x == VK_RWIN.0 || x == VK_LMENU.0 || x == VK_RMENU.0
    )
}

unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let event = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    if event.dwExtraInfo == MOUSTACHE_TAG {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let vk = u16::try_from(event.vkCode).unwrap_or_default();
    if is_altgr_phantom_ctrl(vk, event.scanCode) {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let msg = wparam.0 as u32;
    let down = matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN);
    let up = matches!(msg, WM_KEYUP | WM_SYSKEYUP);

    let (swallow, mask) = HOOK_STATE.with_borrow_mut(|slot| {
        let Some(rt) = slot.as_mut() else {
            return (false, false);
        };
        let trigger_vk = rt.options.trigger.virtual_key();
        let is_trigger = vk == trigger_vk && rt.options.suppress_caps_lock_toggle;
        if !is_trigger && is_win_or_alt(vk) {
            rt.alt_or_win_held = down;
            if !down {
                rt.mask_sent = false;
            }
            return (false, false);
        }
        if !is_trigger && matches!(vk, x if x == VK_RCONTROL.0 || x == VK_LCONTROL.0) {
            return (false, false);
        }
        if vk == VK_ESCAPE.0 && down {
            (rt.on_event)(HookEvent::EscapePressed);
            return (false, false);
        }
        if !is_trigger {
            return (false, false);
        }
        if down {
            if trigger_vk == VK_CAPITAL.0
                && rt.options.allow_shift_caps_lock_passthrough
                && is_shift_held()
                && !rt.caps_swallowed_down
            {
                return (false, false);
            }
            if rt.caps_swallowed_down {
                // Suppress OS key-repeat while Caps Lock is held.
                return (true, false);
            }
            rt.caps_swallowed_down = true;
            let need_mask = rt.alt_or_win_held && !rt.mask_sent;
            if need_mask {
                rt.mask_sent = true;
            }
            (rt.on_event)(HookEvent::CapsLockDown);
            (true, need_mask)
        } else if up && rt.caps_swallowed_down {
            rt.caps_swallowed_down = false;
            (rt.on_event)(HookEvent::CapsLockUp);
            (true, false)
        } else {
            (false, false)
        }
    });

    if mask {
        send_inert_menu_mask();
    }
    if swallow {
        LRESULT(1)
    } else {
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
}
