//! Dedicated macOS `CGEventTap` hook + `IOHIDSetModifierLockState` suppression:
//! - Strictly non-blocking `CGEventTap` callback: ZERO mutex locks, ZERO heap
//!   allocations, ZERO audio/SQLite/IPC calls; pushes onto a preallocated SPSC
//!   `ringbuf` to a dedicated worker thread.
//! - Suppresses OS Caps Lock lock-state & `MaskAlphaShift` so Caps Lock never
//!   leaks uppercase to macOS apps unless `Shift + CapsLock` or `SingleTapPolicy`
//!   explicitly toggles it.
//! - Ignores Moustache-tagged events (`EventSourceUserData == MOUSTACHE_TAG`).

use std::ffi::{c_char, c_void};
use std::ptr::{NonNull, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{JoinHandle, Thread};
use std::time::Duration;

use objc2_core_foundation::{CFMachPort, CFRetained, CFRunLoop, kCFRunLoopCommonModes};
use objc2_core_graphics::{
    CGEvent, CGEventField, CGEventFlags, CGEventMask, CGEventTapLocation, CGEventTapOptions,
    CGEventTapPlacement, CGEventTapProxy, CGEventType,
};
use ringbuf::traits::{Consumer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};

use crate::{
    HookEvent, HookHealth, HookOptions, KeyboardFilter, MOUSTACHE_TAG, PlatformError, RawHookMsg,
    RawKeyInput, TriggerKey,
};

const HOOK_QUEUE_CAPACITY: usize = 256;
const WORKER_IDLE_PARK: Duration = Duration::from_millis(250);

// macOS virtual keycodes (Carbon / HIToolbox Events.h)
const KVK_CAPS_LOCK: i64 = 0x39;
const KVK_RIGHT_CONTROL: i64 = 0x3E;
const KVK_ESCAPE: i64 = 0x35;
const KVK_F14_SCROLL: i64 = 0x6B;
const KVK_HELP_INSERT: i64 = 0x72;
const KVK_SHIFT: i64 = 0x38;
const KVK_RIGHT_SHIFT: i64 = 0x3C;

// Win32-compatible VK slots used by shared `KeyboardFilter`
const VK_CAPITAL_U16: u16 = 0x14;
const VK_ESCAPE_U16: u16 = 0x1B;
const VK_LSHIFT_U16: u16 = 0xA0;
const VK_RSHIFT_U16: u16 = 0xA1;

// IOKit HID modifier lock constants
const K_IO_HID_PARAM_CONNECT_TYPE: u32 = 1;
const K_IO_HID_CAPS_LOCK_STATE: i32 = 1;

#[link(name = "IOKit", kind = "framework")]
unsafe extern "C" {
    fn IOServiceMatching(name: *const c_char) -> *mut c_void;
    fn IOServiceGetMatchingService(main_port: u32, matching: *mut c_void) -> u32;
    fn IOServiceOpen(service: u32, owning_task: u32, connect_type: u32, connect: *mut u32) -> i32;
    fn IOServiceClose(connect: u32) -> i32;
    fn IOObjectRelease(object: u32) -> i32;
    fn IOHIDGetModifierLockState(handle: u32, selector: i32, state: *mut bool) -> i32;
    fn IOHIDSetModifierLockState(handle: u32, selector: i32, state: bool) -> i32;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFRunLoopStop(rl: *const c_void);
}

unsafe extern "C" {
    static mach_task_self_: u32;
}

static HOOK_FILTER: KeyboardFilter = KeyboardFilter::new();
static ACTIVE_TRIGGER_KIND: AtomicU32 = AtomicU32::new(0); // TriggerKey discriminant
static CAPS_PHYS_DOWN: AtomicBool = AtomicBool::new(false);
static RESETTING_CAPS_LOCK: AtomicBool = AtomicBool::new(false);
static SHIFT_HELD_MAC: AtomicBool = AtomicBool::new(false);
static TAP_PORT_PTR: std::sync::atomic::AtomicPtr<CFMachPort> =
    std::sync::atomic::AtomicPtr::new(null_mut());

#[repr(u32)]
#[derive(Clone, Copy)]
enum MacWorkerMsg {
    Hook(RawHookMsg),
    ClearCapsLockState,
}

struct TapContext {
    prod: HeapProd<MacWorkerMsg>,
    worker: Thread,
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

pub struct MacOsHook {
    running: Arc<AtomicBool>,
    run_loop: Arc<AtomicPtr<c_void>>,
    hook_handle: Option<JoinHandle<()>>,
    worker_handle: Option<JoinHandle<()>>,
    health: Arc<HealthState>,
}

impl Default for MacOsHook {
    fn default() -> Self {
        Self {
            running: Arc::new(AtomicBool::new(false)),
            run_loop: Arc::new(AtomicPtr::new(null_mut())),
            hook_handle: None,
            worker_handle: None,
            health: Arc::new(HealthState::default()),
        }
    }
}

fn trigger_to_u32(trigger: TriggerKey) -> u32 {
    match trigger {
        TriggerKey::CapsLock => 0,
        TriggerKey::RightCtrl => 1,
        TriggerKey::ScrollLock => 2,
        TriggerKey::Insert => 3,
    }
}

fn active_trigger() -> TriggerKey {
    match ACTIVE_TRIGGER_KIND.load(Ordering::Acquire) {
        1 => TriggerKey::RightCtrl,
        2 => TriggerKey::ScrollLock,
        3 => TriggerKey::Insert,
        _ => TriggerKey::CapsLock,
    }
}

fn with_hid_connect<T>(f: impl FnOnce(u32) -> Result<T, String>) -> Result<T, String> {
    unsafe {
        let name = c"IOHIDSystem";
        let matching = IOServiceMatching(name.as_ptr());
        if matching.is_null() {
            return Err("IOServiceMatching(IOHIDSystem) failed".into());
        }
        let service = IOServiceGetMatchingService(0, matching);
        if service == 0 {
            return Err("IOHIDSystem service unavailable".into());
        }
        let mut connect: u32 = 0;
        let kr = IOServiceOpen(
            service,
            mach_task_self_,
            K_IO_HID_PARAM_CONNECT_TYPE,
            &mut connect,
        );
        IOObjectRelease(service);
        if kr != 0 || connect == 0 {
            return Err(format!("IOServiceOpen(IOHIDSystem) failed ({kr})"));
        }
        let res = f(connect);
        IOServiceClose(connect);
        res
    }
}

fn set_caps_lock_state(on: bool) -> Result<(), String> {
    RESETTING_CAPS_LOCK.store(true, Ordering::Release);
    let res = with_hid_connect(|conn| unsafe {
        let kr = IOHIDSetModifierLockState(conn, K_IO_HID_CAPS_LOCK_STATE, on);
        if kr != 0 {
            Err(format!("IOHIDSetModifierLockState failed ({kr})"))
        } else {
            Ok(())
        }
    });
    RESETTING_CAPS_LOCK.store(false, Ordering::Release);
    res
}

fn toggle_caps_lock_state() -> Result<(), String> {
    with_hid_connect(|conn| unsafe {
        let mut cur = false;
        let kr = IOHIDGetModifierLockState(conn, K_IO_HID_CAPS_LOCK_STATE, &mut cur);
        if kr != 0 {
            return Err(format!("IOHIDGetModifierLockState failed ({kr})"));
        }
        let kr2 = IOHIDSetModifierLockState(conn, K_IO_HID_CAPS_LOCK_STATE, !cur);
        if kr2 != 0 {
            return Err(format!("IOHIDSetModifierLockState failed ({kr2})"));
        }
        Ok(())
    })
}

pub fn send_native_caps_lock_toggle() -> Result<(), PlatformError> {
    toggle_caps_lock_state().map_err(PlatformError::Hook)
}

impl MacOsHook {
    pub fn start(
        &mut self,
        options: HookOptions,
        on_event: Box<dyn Fn(HookEvent) + Send + Sync>,
    ) -> Result<(), PlatformError> {
        if self.hook_handle.is_some() {
            return self.update_options(options);
        }

        ACTIVE_TRIGGER_KIND.store(trigger_to_u32(options.trigger), Ordering::Release);
        CAPS_PHYS_DOWN.store(false, Ordering::Release);
        HOOK_FILTER.configure(options);
        if options.suppress_caps_lock_toggle && options.trigger == TriggerKey::CapsLock {
            let _ = set_caps_lock_state(false);
        }

        let callback: Arc<dyn Fn(HookEvent) + Send + Sync> = Arc::from(on_event);
        let rb = HeapRb::<MacWorkerMsg>::new(HOOK_QUEUE_CAPACITY);
        let (prod, cons) = rb.split();

        self.running.store(true, Ordering::SeqCst);
        let worker_running = Arc::clone(&self.running);
        let worker_handle = std::thread::Builder::new()
            .name("moustache-macos-hook-worker".into())
            .spawn(move || worker_loop(cons, callback, worker_running))
            .map_err(|e| {
                let msg = e.to_string();
                self.health.set_err(msg.clone());
                PlatformError::Hook(msg)
            })?;
        let worker_thread = worker_handle.thread().clone();

        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let hook_running = Arc::clone(&self.running);
        let run_loop_slot = Arc::clone(&self.run_loop);
        let hook_health = Arc::clone(&self.health);
        let hook_handle = std::thread::Builder::new()
            .name("moustache-macos-tap".into())
            .spawn(move || {
                tap_thread(
                    prod,
                    worker_thread,
                    hook_running,
                    run_loop_slot,
                    hook_health,
                    &tx,
                )
            })
            .map_err(|e| {
                let msg = e.to_string();
                self.health.set_err(msg.clone());
                PlatformError::Hook(msg)
            })?;

        match rx.recv() {
            Ok(Ok(())) => {
                self.health.set_ok();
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
                Err(PlatformError::PermissionMissing(err))
            }
            Err(_) => {
                self.running.store(false, Ordering::SeqCst);
                let err = "macOS event tap thread exited prematurely".to_owned();
                self.health.set_err(err.clone());
                worker_handle.thread().unpark();
                let _ = worker_handle.join();
                let _ = hook_handle.join();
                Err(PlatformError::Hook(err))
            }
        }
    }

    pub fn update_options(&self, options: HookOptions) -> Result<(), PlatformError> {
        ACTIVE_TRIGGER_KIND.store(trigger_to_u32(options.trigger), Ordering::Release);
        CAPS_PHYS_DOWN.store(false, Ordering::Release);
        HOOK_FILTER.configure(options);
        if options.suppress_caps_lock_toggle && options.trigger == TriggerKey::CapsLock {
            let _ = set_caps_lock_state(false);
        }
        Ok(())
    }

    pub fn health(&self) -> HookHealth {
        self.health.snapshot()
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::SeqCst);
        self.health.active.store(false, Ordering::Release);
        let rl_ptr = self.run_loop.swap(null_mut(), Ordering::AcqRel);
        if !rl_ptr.is_null() {
            unsafe {
                CFRunLoopStop(rl_ptr);
                CFRelease(rl_ptr);
            }
        }
        if let Some(h) = self.hook_handle.take() {
            let _ = h.join();
        }
        if let Some(w) = self.worker_handle.take() {
            w.thread().unpark();
            let _ = w.join();
        }
    }
}

impl Drop for MacOsHook {
    fn drop(&mut self) {
        self.stop();
    }
}

fn worker_loop(
    mut cons: HeapCons<MacWorkerMsg>,
    on_event: Arc<dyn Fn(HookEvent) + Send + Sync>,
    running: Arc<AtomicBool>,
) {
    loop {
        let mut drained = false;
        while let Some(msg) = cons.try_pop() {
            drained = true;
            match msg {
                MacWorkerMsg::Hook(raw) => match raw {
                    RawHookMsg::TriggerDown { .. } => {
                        on_event(HookEvent::CapsLockDown(std::time::Instant::now()))
                    }
                    RawHookMsg::TriggerUp => {
                        on_event(HookEvent::CapsLockUp(std::time::Instant::now()))
                    }
                    RawHookMsg::EscapePressed => on_event(HookEvent::EscapePressed),
                    RawHookMsg::SessionResumed => on_event(HookEvent::SessionResumed),
                },
                MacWorkerMsg::ClearCapsLockState => {
                    let _ = set_caps_lock_state(false);
                }
            }
        }
        if !running.load(Ordering::Acquire) {
            break;
        }
        if !drained {
            std::thread::park_timeout(WORKER_IDLE_PARK);
        }
    }
}

fn tap_thread(
    prod: HeapProd<MacWorkerMsg>,
    worker: Thread,
    running: Arc<AtomicBool>,
    run_loop_slot: Arc<AtomicPtr<c_void>>,
    health: Arc<HealthState>,
    ready: &std::sync::mpsc::Sender<Result<(), String>>,
) {
    let ctx = Box::into_raw(Box::new(TapContext { prod, worker }));
    let mask: CGEventMask = (1u64 << CGEventType::KeyDown.0)
        | (1u64 << CGEventType::KeyUp.0)
        | (1u64 << CGEventType::FlagsChanged.0);

    let tap = unsafe {
        CGEvent::tap_create(
            CGEventTapLocation::HIDEventTap,
            CGEventTapPlacement::HeadInsertEventTap,
            CGEventTapOptions::Default,
            mask,
            Some(tap_callback),
            ctx.cast(),
        )
        .or_else(|| {
            CGEvent::tap_create(
                CGEventTapLocation::SessionEventTap,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                mask,
                Some(tap_callback),
                ctx.cast(),
            )
        })
    };

    let Some(tap) = tap else {
        unsafe { drop(Box::from_raw(ctx)) };
        let _ = ready.send(Err(
            "Grant Input Monitoring (and Accessibility) in System Settings > Privacy & Security so Moustache can listen for your dictation key."
                .into(),
        ));
        return;
    };

    let tap_ptr = CFRetained::as_ptr(&tap).as_ptr();
    TAP_PORT_PTR.store(tap_ptr, Ordering::Release);

    let Some(source) = CFMachPort::new_run_loop_source(None, Some(&tap), 0) else {
        TAP_PORT_PTR.store(null_mut(), Ordering::Release);
        unsafe { drop(Box::from_raw(ctx)) };
        let _ = ready.send(Err("CFMachPort::new_run_loop_source failed".into()));
        return;
    };
    let Some(rl) = CFRunLoop::current() else {
        TAP_PORT_PTR.store(null_mut(), Ordering::Release);
        unsafe { drop(Box::from_raw(ctx)) };
        let _ = ready.send(Err("CFRunLoop::current unavailable".into()));
        return;
    };

    unsafe {
        rl.add_source(Some(&source), kCFRunLoopCommonModes);
    }
    CGEvent::tap_enable(&tap, true);
    let rl_ptr = CFRetained::as_ptr(&rl).as_ptr().cast::<c_void>();
    unsafe { CFRetain(rl_ptr) };
    let prev = run_loop_slot.swap(rl_ptr, Ordering::AcqRel);
    if !prev.is_null() {
        unsafe { CFRelease(prev) };
    }
    health.set_ok();
    let _ = ready.send(Ok(()));

    while running.load(Ordering::Acquire) {
        CFRunLoop::run();
    }

    let leftover = run_loop_slot.swap(null_mut(), Ordering::AcqRel);
    if !leftover.is_null() {
        unsafe { CFRelease(leftover) };
    }
    CGEvent::tap_enable(&tap, false);
    TAP_PORT_PTR.store(null_mut(), Ordering::Release);
    unsafe { drop(Box::from_raw(ctx)) };
}

#[inline]
fn push_msg(ctx: *mut TapContext, msg: MacWorkerMsg) {
    if ctx.is_null() {
        return;
    }
    let ctx = unsafe { &mut *ctx };
    let _ = ctx.prod.try_push(msg);
    ctx.worker.unpark();
}

/// Strictly non-blocking `CGEventTap` callback: ZERO mutex locks, ZERO heap
/// allocations, ZERO I/O.
unsafe extern "C-unwind" fn tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: NonNull<CGEvent>,
    user_info: *mut c_void,
) -> *mut CGEvent {
    if matches!(
        event_type,
        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
    ) {
        let port = TAP_PORT_PTR.load(Ordering::Acquire);
        if !port.is_null() {
            unsafe { CGEvent::tap_enable(&*port, true) };
        }
        CAPS_PHYS_DOWN.store(false, Ordering::Relaxed);
        HOOK_FILTER.reset_key_states();
        return event.as_ptr();
    }

    let ev_ref = unsafe { event.as_ref() };
    let user_data = CGEvent::integer_value_field(Some(ev_ref), CGEventField::EventSourceUserData);
    if user_data == MOUSTACHE_TAG as i64 {
        return event.as_ptr();
    }

    let ctx = user_info.cast::<TapContext>();
    let keycode = CGEvent::integer_value_field(Some(ev_ref), CGEventField::KeyboardEventKeycode);
    let flags = CGEvent::flags(Some(ev_ref));
    let shift_held = flags.contains(CGEventFlags::MaskShift);
    SHIFT_HELD_MAC.store(shift_held, Ordering::Relaxed);

    let trigger = active_trigger();

    // Update Shift state in shared `KeyboardFilter` cleanly when Shift changes.
    if event_type == CGEventType::FlagsChanged && matches!(keycode, KVK_SHIFT | KVK_RIGHT_SHIFT) {
        let vk = if keycode == KVK_RIGHT_SHIFT {
            VK_RSHIFT_U16
        } else {
            VK_LSHIFT_U16
        };
        let _ = HOOK_FILTER.process(
            RawKeyInput {
                vk,
                scan_code: 0,
                flags: 0,
                extra_info: 0,
                is_down: shift_held,
                is_up: !shift_held,
            },
            || shift_held,
        );
        return event.as_ptr();
    }

    // Handle Caps Lock via FlagsChanged + AlphaShift suppression.
    if trigger == TriggerKey::CapsLock
        && event_type == CGEventType::FlagsChanged
        && keycode == KVK_CAPS_LOCK
    {
        if RESETTING_CAPS_LOCK.load(Ordering::Acquire) {
            return null_mut();
        }
        let alpha_on = flags.contains(CGEventFlags::MaskAlphaShift);
        let was_down = CAPS_PHYS_DOWN.load(Ordering::Relaxed);
        let (is_down, is_up) = if !was_down {
            if !alpha_on {
                // Synthetic lock-clear event arriving after release: swallow quietly.
                return null_mut();
            }
            CAPS_PHYS_DOWN.store(true, Ordering::Relaxed);
            (true, false)
        } else {
            CAPS_PHYS_DOWN.store(false, Ordering::Relaxed);
            (false, true)
        };

        let decision = HOOK_FILTER.process(
            RawKeyInput {
                vk: VK_CAPITAL_U16,
                scan_code: 0,
                flags: 0,
                extra_info: 0,
                is_down,
                is_up,
            },
            || shift_held,
        );
        if let Some(msg) = decision.message {
            push_msg(ctx, MacWorkerMsg::Hook(msg));
        }
        if decision.swallow {
            if is_up {
                push_msg(ctx, MacWorkerMsg::ClearCapsLockState);
            }
            return null_mut();
        }
        return event.as_ptr();
    }

    // While Caps Lock is suppressed, strip any transient AlphaShift bit from other key events.
    if trigger == TriggerKey::CapsLock
        && flags.contains(CGEventFlags::MaskAlphaShift)
        && CAPS_PHYS_DOWN.load(Ordering::Relaxed)
    {
        CGEvent::set_flags(Some(ev_ref), flags & !CGEventFlags::MaskAlphaShift);
    }

    // Escape cancels active recording without swallowing.
    if event_type == CGEventType::KeyDown && keycode == KVK_ESCAPE {
        let decision = HOOK_FILTER.process(
            RawKeyInput {
                vk: VK_ESCAPE_U16,
                scan_code: 0,
                flags: 0,
                extra_info: 0,
                is_down: true,
                is_up: false,
            },
            || shift_held,
        );
        if let Some(msg) = decision.message {
            push_msg(ctx, MacWorkerMsg::Hook(msg));
        }
        return event.as_ptr();
    }

    // Non-CapsLock trigger keys.
    let (is_trigger_event, is_down, is_up) = match trigger {
        TriggerKey::RightCtrl
            if event_type == CGEventType::FlagsChanged && keycode == KVK_RIGHT_CONTROL =>
        {
            let ctrl = flags.contains(CGEventFlags::MaskControl);
            (true, ctrl, !ctrl)
        }
        TriggerKey::ScrollLock
            if keycode == KVK_F14_SCROLL
                && matches!(event_type, CGEventType::KeyDown | CGEventType::KeyUp) =>
        {
            let repeat =
                CGEvent::integer_value_field(Some(ev_ref), CGEventField::KeyboardEventAutorepeat)
                    != 0;
            if repeat {
                return null_mut();
            }
            (
                true,
                event_type == CGEventType::KeyDown,
                event_type == CGEventType::KeyUp,
            )
        }
        TriggerKey::Insert
            if keycode == KVK_HELP_INSERT
                && matches!(event_type, CGEventType::KeyDown | CGEventType::KeyUp) =>
        {
            let repeat =
                CGEvent::integer_value_field(Some(ev_ref), CGEventField::KeyboardEventAutorepeat)
                    != 0;
            if repeat {
                return null_mut();
            }
            (
                true,
                event_type == CGEventType::KeyDown,
                event_type == CGEventType::KeyUp,
            )
        }
        _ => (false, false, false),
    };

    if is_trigger_event {
        let decision = HOOK_FILTER.process(
            RawKeyInput {
                vk: trigger.virtual_key(),
                scan_code: 0,
                flags: 0,
                extra_info: 0,
                is_down,
                is_up,
            },
            || shift_held,
        );
        if let Some(msg) = decision.message {
            push_msg(ctx, MacWorkerMsg::Hook(msg));
        }
        if decision.swallow {
            return null_mut();
        }
    }

    event.as_ptr()
}
