//! Active app bundle ID + browser URL extraction, clipboard-preserving
//! `Cmd+V` paste with configurable settle delay, and scoped 15s
//! `AXValueChangedNotification` post-paste auto-learn.

use std::ffi::c_void;
use std::ptr::null_mut;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
use std::time::Duration;

use objc2::runtime::AnyObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString, NSWorkspace};
use objc2_core_foundation::{CFRetained, CFRunLoop, CFString, CFType, kCFRunLoopCommonModes};
use objc2_core_graphics::{CGEvent, CGEventField, CGEventFlags, CGEventTapLocation};
use objc2_foundation::NSString;

use crate::{ActiveWindow, MOUSTACHE_TAG, PasteConfig, PasteError, PasteOutcome};

const KVK_ANSI_V: u16 = 0x09;
const KVK_RETURN: u16 = 0x24;
const MAX_WATCH_WINDOW_MS: u64 = 15_000;

type AXUIElementRef = *mut c_void;
type AXObserverRef = *mut c_void;
type AXObserverCallback =
    unsafe extern "C" fn(AXObserverRef, AXUIElementRef, *const CFString, *mut c_void);

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: *const CFString,
        value: *mut *const CFType,
    ) -> i32;
    fn AXObserverCreate(
        application: i32,
        callback: AXObserverCallback,
        observer: *mut AXObserverRef,
    ) -> i32;
    fn AXObserverAddNotification(
        observer: AXObserverRef,
        element: AXUIElementRef,
        notification: *const CFString,
        refcon: *mut c_void,
    ) -> i32;
    fn AXObserverGetRunLoopSource(observer: AXObserverRef) -> *mut c_void;
    fn CFRetain(cf: *const c_void) -> *const c_void;
    fn CFRelease(cf: *const c_void);
    fn CFRunLoopStop(rl: *const c_void);
}

fn ax_copy_string(el: AXUIElementRef, attr: &str) -> Option<String> {
    if el.is_null() {
        return None;
    }
    let key = CFString::from_str(attr);
    let mut out: *const CFType = std::ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(el, &*key, &mut out) };
    if err != 0 || out.is_null() {
        return None;
    }
    let retained =
        unsafe { CFRetained::from_raw(std::ptr::NonNull::new_unchecked(out as *mut CFType)) };
    retained.downcast::<CFString>().ok().map(|s| s.to_string())
}

fn ax_copy_element(el: AXUIElementRef, attr: &str) -> Option<AXUIElementRef> {
    if el.is_null() {
        return None;
    }
    let key = CFString::from_str(attr);
    let mut out: *const CFType = std::ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(el, &*key, &mut out) };
    if err != 0 || out.is_null() {
        return None;
    }
    Some(out as AXUIElementRef)
}

fn extract_domain_from_url(url: &str) -> Option<String> {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next()?.trim();
    let host = host.split('@').next_back().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    if host.contains('.') && !host.is_empty() {
        Some(host.to_ascii_lowercase())
    } else {
        None
    }
}

fn is_browser_bundle(bundle: &str) -> bool {
    matches!(
        bundle.to_ascii_lowercase().as_str(),
        "com.google.chrome"
            | "com.apple.safari"
            | "com.microsoft.edgemac"
            | "org.mozilla.firefox"
            | "com.brave.browser"
            | "com.operasoftware.opera"
            | "com.vivaldi.vivaldi"
            | "company.thebrowser.browser"
    )
}

pub fn frontmost_window() -> Option<ActiveWindow> {
    let ws = NSWorkspace::sharedWorkspace();
    let app = ws.frontmostApplication()?;
    let pid = app.processIdentifier();
    let bundle_or_exe = app
        .bundleIdentifier()
        .map(|s| s.to_string())
        .unwrap_or_default();
    let app_name = app
        .localizedName()
        .map(|s| s.to_string())
        .unwrap_or_else(|| bundle_or_exe.clone());

    let mut window_title: Option<String> = None;
    let mut browser_domain: Option<String> = None;

    if pid > 0 {
        let ax_app = unsafe { AXUIElementCreateApplication(pid) };
        if !ax_app.is_null() {
            if let Some(focused_win) = ax_copy_element(ax_app, "AXFocusedWindow") {
                window_title = ax_copy_string(focused_win, "AXTitle");
                if is_browser_bundle(&bundle_or_exe) {
                    if let Some(doc) = ax_copy_string(focused_win, "AXDocument") {
                        browser_domain = extract_domain_from_url(&doc);
                    }
                    if browser_domain.is_none()
                        && let Some(url) = ax_copy_string(focused_win, "AXURL")
                    {
                        browser_domain = extract_domain_from_url(&url);
                    }
                }
                unsafe { CFRelease(focused_win) };
            }
            unsafe { CFRelease(ax_app) };
        }
    }

    Some(ActiveWindow {
        app_name,
        bundle_or_exe,
        browser_domain,
        window_title,
        is_elevated: false,
        pid: pid.max(0) as u32,
    })
}

pub fn read_focused_text(max_chars: usize) -> Option<String> {
    let ws = NSWorkspace::sharedWorkspace();
    let app = ws.frontmostApplication()?;
    let pid = app.processIdentifier();
    if pid <= 0 {
        return None;
    }
    let ax_app = unsafe { AXUIElementCreateApplication(pid) };
    if ax_app.is_null() {
        return None;
    }
    let text = ax_copy_element(ax_app, "AXFocusedUIElement").and_then(|el| {
        let val = ax_copy_string(el, "AXValue");
        unsafe { CFRelease(el) };
        val
    });
    unsafe { CFRelease(ax_app) };
    text.map(|s| s.chars().take(max_chars).collect())
}

struct WatchCtx {
    on_text: Box<dyn Fn(String) + Send + Sync>,
    done: Arc<AtomicBool>,
}

unsafe extern "C" fn ax_value_changed(
    _observer: AXObserverRef,
    element: AXUIElementRef,
    _notification: *const CFString,
    refcon: *mut c_void,
) {
    if refcon.is_null() {
        return;
    }
    let ctx = unsafe { &*(refcon as *const WatchCtx) };
    if ctx.done.load(Ordering::Acquire) {
        return;
    }
    if let Some(val) = ax_copy_string(element, "AXValue")
        && !val.trim().is_empty()
    {
        (ctx.on_text)(val);
    }
}

pub fn watch_post_paste_edits(
    expected_pid: u32,
    window_ms: u64,
    on_text: Box<dyn Fn(String) + Send + Sync>,
) {
    if expected_pid == 0 {
        return;
    }
    let capped_ms = window_ms.clamp(1_000, MAX_WATCH_WINDOW_MS);
    std::thread::Builder::new()
        .name("moustache-macos-ax-learn".into())
        .spawn(move || {
            let pid = expected_pid as i32;
            let ax_app = unsafe { AXUIElementCreateApplication(pid) };
            if ax_app.is_null() {
                return;
            }
            let Some(focused) = ax_copy_element(ax_app, "AXFocusedUIElement") else {
                unsafe { CFRelease(ax_app) };
                return;
            };
            let mut observer: AXObserverRef = null_mut();
            let err = unsafe { AXObserverCreate(pid, ax_value_changed, &mut observer) };
            if err != 0 || observer.is_null() {
                unsafe {
                    CFRelease(focused);
                    CFRelease(ax_app);
                }
                return;
            }
            let notif = CFString::from_str("AXValueChanged");
            let done = Arc::new(AtomicBool::new(false));
            let ctx = Box::into_raw(Box::new(WatchCtx {
                on_text,
                done: Arc::clone(&done),
            }));
            let add_err =
                unsafe { AXObserverAddNotification(observer, focused, &*notif, ctx.cast()) };
            if add_err == 0
                && let Some(rl) = CFRunLoop::current()
            {
                let src_ptr = unsafe { AXObserverGetRunLoopSource(observer) };
                if !src_ptr.is_null() {
                    let src =
                        unsafe { &*(src_ptr as *const objc2_core_foundation::CFRunLoopSource) };
                    unsafe {
                        rl.add_source(Some(src), kCFRunLoopCommonModes);
                    }
                    let rl_ptr = CFRetained::as_ptr(&rl).as_ptr().cast::<c_void>();
                    unsafe { CFRetain(rl_ptr) };
                    let rl_atomic = Arc::new(AtomicPtr::new(rl_ptr));
                    let rl_stop = Arc::clone(&rl_atomic);
                    std::thread::spawn(move || {
                        std::thread::sleep(Duration::from_millis(capped_ms));
                        done.store(true, Ordering::Release);
                        let p = rl_stop.swap(null_mut(), Ordering::AcqRel);
                        if !p.is_null() {
                            unsafe {
                                CFRunLoopStop(p);
                                CFRelease(p);
                            }
                        }
                    });
                    CFRunLoop::run();
                    let leftover = rl_atomic.swap(null_mut(), Ordering::AcqRel);
                    if !leftover.is_null() {
                        unsafe { CFRelease(leftover) };
                    }
                }
            }
            unsafe {
                CFRelease(observer);
                CFRelease(focused);
                CFRelease(ax_app);
                drop(Box::from_raw(ctx));
            }
        })
        .ok();
}

pub fn copy_text(text: &str) -> Result<(), PasteError> {
    let pb = NSPasteboard::generalPasteboard();
    pb.clearContents();
    let ns = NSString::from_str(text);
    let ok = unsafe { pb.setString_forType(&ns, NSPasteboardTypeString) };
    if !ok {
        return Err(PasteError::Clipboard(
            "NSPasteboard::setString failed".into(),
        ));
    }
    Ok(())
}

fn post_key(keycode: u16, flags: CGEventFlags) -> Result<(), PasteError> {
    let down = CGEvent::new_keyboard_event(None, keycode, true)
        .ok_or_else(|| PasteError::Input("CGEventCreateKeyboardEvent(down) failed".into()))?;
    let up = CGEvent::new_keyboard_event(None, keycode, false)
        .ok_or_else(|| PasteError::Input("CGEventCreateKeyboardEvent(up) failed".into()))?;
    CGEvent::set_flags(Some(&down), flags);
    CGEvent::set_flags(Some(&up), flags);
    CGEvent::set_integer_value_field(
        Some(&down),
        CGEventField::EventSourceUserData,
        MOUSTACHE_TAG as i64,
    );
    CGEvent::set_integer_value_field(
        Some(&up),
        CGEventField::EventSourceUserData,
        MOUSTACHE_TAG as i64,
    );
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&down));
    CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&up));
    Ok(())
}

pub fn send_enter() -> Result<(), PasteError> {
    post_key(KVK_RETURN, CGEventFlags::empty())
}

pub fn insert_text(text: &str, config: PasteConfig) -> Result<PasteOutcome, PasteError> {
    let pb = NSPasteboard::generalPasteboard();
    let previous = if config.restore_clipboard {
        unsafe { pb.stringForType(NSPasteboardTypeString) }.map(|s| s.to_string())
    } else {
        None
    };

    pb.clearContents();
    let ns = NSString::from_str(text);
    let ok = unsafe { pb.setString_forType(&ns, NSPasteboardTypeString) };
    if !ok {
        return Err(PasteError::Clipboard(
            "NSPasteboard::setString failed".into(),
        ));
    }
    let change_after_write = pb.changeCount();

    post_key(KVK_ANSI_V, CGEventFlags::MaskCommand)?;

    if config.restore_clipboard
        && let Some(prev) = previous
    {
        let delay = u64::from(config.restore_delay_ms.clamp(100, 3_000));
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(delay));
            dispatch2::DispatchQueue::main().exec_async(move || {
                let pb = NSPasteboard::generalPasteboard();
                if pb.changeCount() == change_after_write {
                    pb.clearContents();
                    let restored = NSString::from_str(&prev);
                    let _ = unsafe { pb.setString_forType(&restored, NSPasteboardTypeString) };
                }
            });
        });
    }

    let _ = std::mem::size_of::<*const AnyObject>();
    Ok(PasteOutcome::Pasted)
}
