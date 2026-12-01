//! Sets crisp `ICON_BIG` (taskbar, Alt+Tab) and `ICON_SMALL` (title bar) icons on a
//! window from multi-resolution `.ico` data, at the sizes Windows asks for at the
//! window's DPI. Windows otherwise scales one frame, or shows a generic icon.

use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::UI::HiDpi::{GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateIconFromResourceEx, ICON_BIG, ICON_SMALL, LR_DEFAULTCOLOR, SM_CXICON, SM_CXSMICON,
    SendMessageW, WM_SETICON,
};

/// One image in an `.ico` file: (pixel size, data).
fn ico_frames(ico: &[u8]) -> Vec<(u32, &[u8])> {
    let count = ico
        .get(4..6)
        .map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let Some(entry) = ico.get(6 + 16 * i..22 + 16 * i) else {
            break;
        };
        let size = if entry[0] == 0 {
            256
        } else {
            u32::from(entry[0])
        };
        let len = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let off = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        if let Some(data) = ico.get(off..off.saturating_add(len)) {
            out.push((size, data));
        }
    }
    out
}

/// Smallest frame at least `want` pixels, else the largest frame.
fn pick_frame<'a>(frames: &[(u32, &'a [u8])], want: u32) -> Option<&'a [u8]> {
    frames
        .iter()
        .filter(|(s, _)| *s >= want)
        .min_by_key(|(s, _)| *s)
        .or_else(|| frames.iter().max_by_key(|(s, _)| *s))
        .map(|(_, d)| *d)
}

/// `hwnd_raw` is the window handle as an integer (from Tauri's `hwnd()`).
pub fn set_window_icons(hwnd_raw: isize, ico: &[u8]) {
    let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
    let frames = ico_frames(ico);
    if frames.is_empty() {
        return;
    }
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
    for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
        let size = unsafe { GetSystemMetricsForDpi(metric, dpi) }.max(16);
        let Some(data) = pick_frame(&frames, size as u32) else {
            continue;
        };
        match unsafe {
            CreateIconFromResourceEx(data, true, 0x0003_0000, size, size, LR_DEFAULTCOLOR)
        } {
            Ok(icon) => unsafe {
                let _ = SendMessageW(
                    hwnd,
                    WM_SETICON,
                    Some(WPARAM(kind as usize)),
                    Some(LPARAM(icon.0 as isize)),
                );
            },
            Err(err) => tracing::warn!("window icon ({size}px) failed: {err}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_icon_has_all_taskbar_sizes() {
        let ico = include_bytes!("../../../../../apps/desktop/src-tauri/icons/icon.ico");
        let sizes: Vec<u32> = ico_frames(ico).iter().map(|(s, _)| *s).collect();
        assert_eq!(sizes, vec![16, 24, 32, 48, 64, 128, 256]);
        let frames = ico_frames(ico);
        assert!(pick_frame(&frames, 20).is_some());
        assert!(pick_frame(&frames, 512).is_some());
    }
}
