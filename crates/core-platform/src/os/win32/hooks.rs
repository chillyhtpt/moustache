//! Dedicated Windows `WH_KEYBOARD_LL` hook thread + non-blocking worker:
//! - Swallows Caps Lock unconditionally (down, repeat, and up) when bound.
//! - Lets `Shift + CapsLock` pass through to Windows unmodified.
//! - Filters `AltGr` phantom `VK_LCONTROL` (`scanCode == 0x21D`).
//! - Ignores injected events (`LLKHF_INJECTED` or `MOUSTACHE_TAG`) so synthetic taps never loop.
//! - Callback (`keyboard_proc`) performs ZERO mutex locks, ZERO heap allocations,
//!   ZERO SQLite/IPC calls, and ZERO synchronous audio or `SendInput` calls:
//!   it reads `KeyboardFilter` atomics and pushes onto a preallocated SPSC ring
//!   buffer to a dedicated worker thread.
//! - Reinstalls hooks automatically across lock/unlock (`WM_WTSSESSION_CHANGE`)
//!   and sleep/resume (`WM_POWERBROADCAST`).

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, Thread};
use std::time::{Duration, Instant};

use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::RemoteDesktop::{
    WTSRegisterSessionNotification, WTSUnRegisterSessionNotification,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetKeyState, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBD_EVENT_FLAGS, KEYBDINPUT,
    KEYEVENTF_KEYUP, SendInput, VK_CAPITAL, VK_F24, VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RMENU,
    VK_RSHIFT, VK_RWIN, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    HHOOK, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, PostThreadMessageW, RegisterClassW,
    SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_KEYDOWN, WM_KEYUP, WM_POWERBROADCAST, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP,
    WM_WTSSESSION_CHANGE, WNDCLASSW,
};
use windows::core::w;

use crate::{
    HookEvent, HookHealth, HookOptions, KeyboardFilter, MOUSTACHE_TAG, PlatformError, RawHookMsg,
    RawKeyInput, TriggerKey,
};

const HOOK_QUEUE_CAPACITY: usize = 256;
const WORKER_IDLE_PARK: Duration = Duration::from_millis(250);

const WM_REINSTALL: u32 = 0x8000 + 0x5A;
const WTS_CONSOLE_CONNECT: usize = 0x1;
const WTS_REMOTE_CONNECT: usize = 0x3;
const WTS_SESSION_UNLOCK: usize = 0x8;
const PBT_APMRESUMESUSPEND: usize = 0x7;
const PBT_APMRESUMEAUTOMATIC: usize = 0x12;

static HOOK_FILTER: KeyboardFilter = KeyboardFilter::new();
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);

#[derive(Debug, Clone, Copy)]
struct StampedHookMsg {
    msg: RawHookMsg,
    at: Instant,
}

struct HookProducerSlot {
    prod: HeapProd<StampedHookMsg>,
    worker: Thread,
}

thread_local! {
    static HOOK_PRODUCER: RefCell<Option<HookProducerSlot>> = const { RefCell::new(None) };
}

#[derive(Default)]
struct HealthState {
    active: AtomicBool,
    reinstall_count: AtomicU32,
    last_error: Mutex<Option<String>>,
}

impl HealthState {
    fn set_ok(&self) {
        self.active.store(true, Ordering::Release);
        *self.last_error.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    fn set_err(&self, err: String) {
        self.active.store(false, Ordering::Release);
        *self.last_error.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
    }

    fn record_reinstall(&self) {
        self.reinstall_count.fetch_add(1, Ordering::Relaxed);
        self.set_ok();
    }

    fn snapshot(&self) -> HookHealth {
        HookHealth {
            active: self.active.load(Ordering::Acquire),
            error: self
                .last_error
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clone(),
            reinstall_count: self.reinstall_count.load(Ordering::Acquire),
        }
    }
}

pub struct Win32Hook {
    running: Arc<AtomicBool>,
    thread_id: u32,
    hook_handle: Option<JoinHandle<()>>,
    worker_handle: Option<JoinHandle<()>>,
    health: Arc<HealthState>,
}

impl Default for Win32Hook {
    fn default() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            thread_id: 0,
            hook_handle: None,
            worker_handle: None,
            health: Arc::new(HealthState::default()),
        }
    }
}

impl Win32Hook {
    pub fn start(
        &mut self,
        options: HookOptions,
        on_event: Box<dyn Fn(HookEvent) + Send + Sync>,
    ) -> Result<(), PlatformError> {
        if self.hook_handle.is_some() {
            return self.update_options(options);
        }

        HOOK_FILTER.configure(options);
        if options.suppress_caps_lock_toggle && options.trigger == TriggerKey::CapsLock {
            ensure_caps_lock_off();
        }

        let callback: Arc<dyn Fn(HookEvent) + Send + Sync> = Arc::from(on_event);
        let rb = HeapRb::<StampedHookMsg>::new(HOOK_QUEUE_CAPACITY);
        let (prod, cons) = rb.split();

        self.running.store(true, Ordering::SeqCst);
        let worker_running = Arc::clone(&self.running);
        let worker_cb = Arc::clone(&callback);
        let worker_handle = std::thread::Builder::new()
            .name("moustache-win32-hook-worker".into())
            .spawn(move || worker_loop(cons, worker_cb, worker_running))
            .map_err(|e| {
                let msg = e.to_string();
                self.health.set_err(msg.clone());
                PlatformError::Hook(msg)
            })?;
        let worker_thread = worker_handle.thread().clone();

        let (tx, rx) = std::sync::mpsc::channel::<Result<u32, String>>();
        let hook_running = Arc::clone(&self.running);
        let hook_health = Arc::clone(&self.health);
        let hook_handle = std::thread::Builder::new()
            .name("moustache-win32-hook".into())
            .spawn(move || hook_loop(prod, worker_thread, hook_running, hook_health, &tx))
            .map_err(|e| {
                let msg = e.to_string();
                self.health.set_err(msg.clone());
                PlatformError::Hook(msg)
            })?;

        match rx.recv() {
            Ok(Ok(tid)) => {
                self.health.set_ok();
                self.thread_id = tid;
                self.worker_handle = Some(worker_handle);
                self.hook_handle = Some(hook_handle);
                Ok(())
            }
            Ok(Err(err)) => {
                self.running.store(false, Ordering::SeqCst);
                self.health.set_err(err.clone());
                worker_handle.thread().unpark();
                let _ = worker_handle.join();
                let _ = hook_handle.join();
                Err(PlatformError::Hook(err))
            }
            Err(_) => {
                self.running.store(false, Ordering::SeqCst);
                let err = "hook thread terminated prematurely".to_owned();
                self.health.set_err(err.clone());
                worker_handle.thread().unpark();
                let _ = worker_handle.join();
                let _ = hook_handle.join();
                Err(PlatformError::Hook(err))
            }
        }
    }

    pub fn update_options(&self, options: HookOptions) -> Result<(), PlatformError> {
        HOOK_FILTER.configure(options);
        if options.suppress_caps_lock_toggle && options.trigger == TriggerKey::CapsLock {
            ensure_caps_lock_off();
        }
        Ok(())
    }

    pub fn health(&self) -> HookHealth {
        self.health.snapshot()
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.health.active.store(false, Ordering::Release);
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            self.thread_id = 0;
        }
        if let Some(handle) = self.hook_handle.take() {
            let _ = handle.join();
        }
        if let Some(worker) = self.worker_handle.take() {
            worker.thread().unpark();
            let _ = worker.join();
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

/// Sends a synthetic native Caps Lock press/release from outside the hook callback
/// when `SingleTapPolicy::ToggleNativeCapsLock` explicitly forwards a quick single tap.
pub fn send_native_caps_lock_toggle() -> Result<(), PlatformError> {
    // Marked injected (`SendInput`) + tagged with `MOUSTACHE_TAG` so the hook passes it through.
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

#[inline]
fn is_os_key_down(vk: u16) -> bool {
    unsafe { (GetAsyncKeyState(i32::from(vk)) as u16 & 0x8000) != 0 }
}

fn sync_filter_modifiers() {
    let lshift = is_os_key_down(VK_LSHIFT.0);
    let rshift = is_os_key_down(VK_RSHIFT.0);
    let alt_or_win = is_os_key_down(VK_LMENU.0)
        || is_os_key_down(VK_RMENU.0)
        || is_os_key_down(VK_LWIN.0)
        || is_os_key_down(VK_RWIN.0);
    HOOK_FILTER.sync_modifiers(lshift, rshift, alt_or_win);
}

fn install_keyboard_hook() -> Result<HHOOK, String> {
    unsafe {
        let module = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_proc), Some(module.into()), 0)
            .map_err(|e| format!("SetWindowsHookExW(WH_KEYBOARD_LL) failed: {e}"))
    }
}

fn worker_loop(
    mut cons: HeapCons<StampedHookMsg>,
    on_event: Arc<dyn Fn(HookEvent) + Send + Sync>,
    running: Arc<AtomicBool>,
) {
    loop {
        let mut drained_any = false;
        while let Some(stamped) = cons.try_pop() {
            drained_any = true;
            match stamped.msg {
                RawHookMsg::TriggerDown { send_menu_mask } => {
                    if send_menu_mask {
                        send_inert_menu_mask();
                    }
                    on_event(HookEvent::CapsLockDown(stamped.at));
                }
                RawHookMsg::TriggerUp => on_event(HookEvent::CapsLockUp(stamped.at)),
                RawHookMsg::EscapePressed => on_event(HookEvent::EscapePressed),
                RawHookMsg::SessionResumed => on_event(HookEvent::SessionResumed),
            }
        }
        if !running.load(Ordering::Acquire) {
            break;
        }
        if !drained_any {
            std::thread::park_timeout(WORKER_IDLE_PARK);
        }
    }
}

fn hook_loop(
    prod: HeapProd<StampedHookMsg>,
    worker_thread: Thread,
    running: Arc<AtomicBool>,
    health: Arc<HealthState>,
    ready: &std::sync::mpsc::Sender<Result<u32, String>>,
) {
    HOOK_PRODUCER.with_borrow_mut(|slot| {
        *slot = Some(HookProducerSlot {
            prod,
            worker: worker_thread,
        });
    });

    sync_filter_modifiers();
    let mut hook = match install_keyboard_hook() {
        Ok(h) => h,
        Err(err) => {
            HOOK_PRODUCER.with_borrow_mut(|slot| *slot = None);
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
            match install_keyboard_hook() {
                Ok(new_hook) => {
                    unsafe {
                        let _ = UnhookWindowsHookEx(hook);
                    }
                    hook = new_hook;
                    HOOK_FILTER.reset_key_states();
                    sync_filter_modifiers();
                    health.record_reinstall();
                    push_to_worker(RawHookMsg::SessionResumed);
                    tracing::info!("reinstalled Win32 keyboard hook after session/power resume");
                }
                Err(err) => {
                    health.set_err(err.clone());
                    tracing::error!("failed to reinstall Win32 keyboard hook: {err}");
                }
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
    HOOK_PRODUCER.with_borrow_mut(|slot| *slot = None);
}

#[inline]
fn push_to_worker(msg: RawHookMsg) {
    let stamped = StampedHookMsg {
        msg,
        at: Instant::now(),
    };
    HOOK_PRODUCER.with(|cell| {
        if let Ok(mut slot) = cell.try_borrow_mut()
            && let Some(entry) = slot.as_mut()
        {
            let _ = entry.prod.try_push(stamped);
            entry.worker.unpark();
        }
    });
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

/// Strictly non-blocking `WH_KEYBOARD_LL` callback:
/// - ZERO mutex locks
/// - ZERO heap allocations
/// - ZERO SQLite, IPC, audio, or `SendInput` calls
/// - Swallows Caps Lock down/repeat/up immediately with `LRESULT(1)` when active.
unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code < 0 {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }
    let kb = unsafe { &*(lparam.0 as *const KBDLLHOOKSTRUCT) };
    if (kb.flags.0 & LLKHF_INJECTED.0) != 0 || kb.dwExtraInfo == MOUSTACHE_TAG {
        return unsafe { CallNextHookEx(None, code, wparam, lparam) };
    }

    let msg = wparam.0 as u32;
    let raw = RawKeyInput {
        vk: u16::try_from(kb.vkCode).unwrap_or_default(),
        scan_code: kb.scanCode,
        flags: kb.flags.0,
        extra_info: kb.dwExtraInfo,
        is_down: matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN),
        is_up: matches!(msg, WM_KEYUP | WM_SYSKEYUP),
    };

    let decision = HOOK_FILTER.process(raw, || is_os_key_down(VK_SHIFT.0));
    if let Some(worker_msg) = decision.message {
        push_to_worker(worker_msg);
    }
    if decision.swallow {
        LRESULT(1)
    } else {
        unsafe { CallNextHookEx(None, code, wparam, lparam) }
    }
}
