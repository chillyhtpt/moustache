//! macOS TCC permission inspection (Microphone, Accessibility, Input Monitoring,
//! System Audio Capture) and System Settings deep links.

use std::ffi::c_void;
use std::process::Command;

use objc2::msg_send;
use objc2::runtime::AnyClass;
use objc2_core_graphics::{
    CGPreflightListenEventAccess, CGPreflightScreenCaptureAccess, CGRequestListenEventAccess,
    CGRequestScreenCaptureAccess,
};
use objc2_foundation::NSString;

use crate::{HostOs, PermissionGrant, PermissionOverview};

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXIsProcessTrustedWithOptions(options: *const c_void) -> bool;
}

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {}

fn mic_grant() -> PermissionGrant {
    let Some(cls) = AnyClass::get(c"AVCaptureDevice") else {
        return PermissionGrant::Denied;
    };
    let media_type = NSString::from_str("soun"); // AVMediaTypeAudio ('soun')
    let status: isize = unsafe { msg_send![cls, authorizationStatusForMediaType: &*media_type] };
    // AVAuthorizationStatusAuthorized == 3
    if status == 3 {
        PermissionGrant::Granted
    } else {
        PermissionGrant::Denied
    }
}

fn accessibility_grant() -> PermissionGrant {
    if unsafe { AXIsProcessTrusted() } {
        PermissionGrant::Granted
    } else {
        PermissionGrant::Denied
    }
}

fn input_monitoring_grant() -> PermissionGrant {
    if CGPreflightListenEventAccess() {
        PermissionGrant::Granted
    } else {
        PermissionGrant::Denied
    }
}

fn system_audio_grant() -> PermissionGrant {
    if CGPreflightScreenCaptureAccess() {
        PermissionGrant::Granted
    } else {
        PermissionGrant::Denied
    }
}

pub fn inspect_permissions() -> PermissionOverview {
    PermissionOverview {
        host_os: HostOs::MacOs,
        microphone: mic_grant(),
        accessibility: accessibility_grant(),
        input_monitoring: input_monitoring_grant(),
        system_audio_capture: system_audio_grant(),
    }
}

pub fn open_system_settings(area: &str) -> Result<(), String> {
    let url = match area {
        "microphone" => {
            if let Some(cls) = AnyClass::get(c"AVCaptureDevice") {
                let media_type = NSString::from_str("soun");
                let status: isize =
                    unsafe { msg_send![cls, authorizationStatusForMediaType: &*media_type] };
                if status == 0 {
                    // NotDetermined: trigger native OS prompt as well.
                    let block = block2::RcBlock::new(|_granted: objc2::runtime::Bool| {});
                    unsafe {
                        let _: () = msg_send![
                            cls,
                            requestAccessForMediaType: &*media_type,
                            completionHandler: &*block
                        ];
                    }
                }
            }
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone"
        }
        "accessibility" => {
            unsafe {
                let _ = AXIsProcessTrustedWithOptions(std::ptr::null());
            }
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
        "input_monitoring" => {
            if !CGPreflightListenEventAccess() {
                CGRequestListenEventAccess();
            }
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
        }
        "system_audio_capture" => {
            if !CGPreflightScreenCaptureAccess() {
                CGRequestScreenCaptureAccess();
            }
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture"
        }
        _ => "x-apple.systempreferences:com.apple.preference.security",
    };

    Command::new("open")
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not open System Settings: {e}"))
}
