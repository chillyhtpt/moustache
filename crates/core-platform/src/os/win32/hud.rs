//! Native Windows Direct2D + DirectWrite + `UpdateLayeredWindow` HUD Pill
//! (`120fps` timer while Recording/Processing or resizing, zero WebView,
//! per-monitor DPIv2, zero focus stealing, zero DWM blue hover artifacts).

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_ROUNDED_RECT, D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory, ID2D1SvgGlyphStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWriteCreateFactory,
    IDWriteFactory, IDWriteTextFormat,
};
use windows::Win32::Graphics::Dwm::{
    DWMNCRP_DISABLED, DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY,
    DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DwmSetWindowAttribute,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION,
    CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HBITMAP, HDC,
    SelectObject,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GWL_EXSTYLE, GetMessageW, GetWindowLongPtrW,
    HTCLIENT, HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, IDC_HAND, KillTimer, LoadCursorW,
    MA_NOACTIVATE, MSG, PostThreadMessageW, RegisterClassW, SPI_GETWORKAREA, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SWP_NOZORDER, SetCursor, SetTimer, SetWindowLongPtrW,
    SetWindowPos, ShowWindow, SystemParametersInfoW, ULW_ALPHA, UpdateLayeredWindow, WM_ERASEBKGND,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCACTIVATE, WM_NCHITTEST, WM_NCPAINT,
    WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::w;

use crate::hud::{
    FinishedToastTimer, HudEdge, RecordingHit, RectF, WAVEFORM_BARS, compute_finished_layout,
    compute_recording_layout, hud_is_click_transparent, hud_logical_dimensions, recording_hit_test,
};
use crate::{HudClickAction, HudError, HudPosition, HudState, WaveformMeter};

const WM_HUD_SYNC: u32 = 0x8000 + 0x61;
const WM_MOUSELEAVE_MSG: u32 = 0x02A3;
const TIMER_REFRESH: usize = 1;
const FRAME_MS: u32 = 8; // ~120fps refresh strictly while Recording/Processing/resizing.
const TIMER_IDLE_CHECK: usize = 2;
const IDLE_CHECK_MS: u32 = 1_500;
const TIMER_FINISHED: usize = 3;
const FINISHED_TICK_MS: u32 = 100;

/// Warm dark pill surface (`#141210`) — zero blue tint.
const PILL_BG: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.078,
    g: 0.071,
    b: 0.063,
    a: 0.95,
};
const PILL_BG_IDLE: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.078,
    g: 0.071,
    b: 0.063,
    a: 0.78,
};
const PILL_BORDER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.227,
    g: 0.200,
    b: 0.173,
    a: 0.95,
};
const SURFACE_BTN: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.169,
    g: 0.149,
    b: 0.129,
    a: 0.95,
};
const SURFACE_BTN_HOVER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.240,
    g: 0.212,
    b: 0.184,
    a: 1.0,
};
const TEXT_CREAM: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.961,
    g: 0.945,
    b: 0.910,
    a: 1.0,
};
const TEXT_MUTED: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.651,
    g: 0.620,
    b: 0.573,
    a: 1.0,
};
const SUCCESS_GREEN: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.498,
    g: 0.714,
    b: 0.522,
    a: 1.0,
};
/// Copper accent (`#e08b3c`), matching the app's `--accent` token.
const COPPER: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.878,
    g: 0.545,
    b: 0.235,
    a: 1.0,
};
const COPPER_LIGHT: D2D1_COLOR_F = D2D1_COLOR_F {
    r: 0.918,
    g: 0.604,
    b: 0.310,
    a: 1.0,
};

struct SharedHud {
    state: HudState,
    position: HudPosition,
    visible: bool,
    always_visible: bool,
    meter: Arc<WaveformMeter>,
    on_click: Option<Arc<dyn Fn(HudClickAction) + Send + Sync>>,
}

struct WindowRender {
    factory: ID2D1Factory,
    target: ID2D1DCRenderTarget,
    dwrite: Option<IDWriteFactory>,
    phase: f32,
    cur_w: f32,
    cur_h: f32,
    is_hovered: bool,
    hover_pos: Option<(f32, f32)>,
    click_transparent: bool,
    in_finished_state: bool,
    finished_timer: FinishedToastTimer,
    logged_failure: bool,
}

/// One Direct2D unit = one pixel: the pill code scales by the monitor DPI itself.
fn dc_target_props() -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    }
}

thread_local! {
    static HUD_CTX: RefCell<Option<(Arc<Mutex<SharedHud>>, WindowRender)>> = const { RefCell::new(None) };
}

pub struct Win32Hud {
    shared: Arc<Mutex<SharedHud>>,
    thread_id: AtomicU32,
}

impl Win32Hud {
    pub fn new() -> Self {
        let shared = Arc::new(Mutex::new(SharedHud {
            state: HudState::Idle,
            position: HudPosition::default(),
            visible: false,
            always_visible: false,
            meter: WaveformMeter::new(),
            on_click: None,
        }));
        Self {
            shared,
            thread_id: AtomicU32::new(0),
        }
    }

    fn ensure_thread(&self) -> Result<u32, HudError> {
        let existing = self.thread_id.load(Ordering::Acquire);
        if existing != 0 {
            return Ok(existing);
        }
        let shared = Arc::clone(&self.shared);
        let (tx, rx) = std::sync::mpsc::channel::<Result<u32, String>>();
        std::thread::Builder::new()
            .name("moustache-win32-hud".into())
            .spawn(move || hud_thread_main(shared, &tx))
            .map_err(|e| HudError::Create(e.to_string()))?;
        let tid = rx
            .recv()
            .map_err(|_| HudError::Create("HUD thread failed to start".into()))?
            .map_err(HudError::Create)?;
        self.thread_id.store(tid, Ordering::Release);
        Ok(tid)
    }

    fn post_sync(&self) -> Result<(), HudError> {
        let tid = self.ensure_thread()?;
        unsafe {
            let _ = PostThreadMessageW(tid, WM_HUD_SYNC, WPARAM(0), LPARAM(0));
        }
        Ok(())
    }

    pub fn show(&self) -> Result<(), HudError> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .visible = true;
        self.post_sync()
    }

    pub fn hide(&self) -> Result<(), HudError> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .visible = false;
        self.post_sync()
    }

    pub fn set_state(&self, state: HudState) -> Result<(), HudError> {
        {
            let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            guard.visible = !matches!(state, HudState::Idle);
            guard.state = state;
        }
        self.post_sync()
    }

    pub fn set_position(&self, pos: HudPosition) -> Result<(), HudError> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .position = pos;
        self.post_sync()
    }

    pub fn set_always_visible(&self, on: bool) -> Result<(), HudError> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .always_visible = on;
        self.post_sync()
    }

    pub fn attach_meter(&self, meter: Arc<WaveformMeter>) {
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).meter = meter;
    }

    pub fn on_click(&self, callback: Arc<dyn Fn(HudClickAction) + Send + Sync>) {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .on_click = Some(callback);
    }
}

fn disable_dwm_chrome(hwnd: HWND) {
    unsafe {
        let ncrp = DWMNCRP_DISABLED;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_NCRENDERING_POLICY,
            (&raw const ncrp).cast(),
            std::mem::size_of_val(&ncrp) as u32,
        );
        let corner = DWMWCP_DONOTROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&raw const corner).cast(),
            std::mem::size_of_val(&corner) as u32,
        );
        let no_border = DWMWA_COLOR_NONE;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_BORDER_COLOR,
            (&raw const no_border).cast(),
            std::mem::size_of_val(&no_border) as u32,
        );
    }
}

fn set_click_transparent(hwnd: HWND, transparent: bool, current: &mut bool) {
    if *current == transparent {
        return;
    }
    *current = transparent;
    unsafe {
        let cur_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next_style = if transparent {
            cur_style | (WS_EX_TRANSPARENT.0 as isize)
        } else {
            cur_style & !(WS_EX_TRANSPARENT.0 as isize)
        };
        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_style);
    }
}

fn hud_thread_main(
    shared: Arc<Mutex<SharedHud>>,
    ready: &std::sync::mpsc::Sender<Result<u32, String>>,
) {
    unsafe {
        let _ = SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let factory: ID2D1Factory =
        match unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) } {
            Ok(f) => f,
            Err(e) => {
                let _ = ready.send(Err(format!("D2D1CreateFactory failed: {e}")));
                return;
            }
        };
    let target = match unsafe { factory.CreateDCRenderTarget(&dc_target_props()) } {
        Ok(t) => t,
        Err(e) => {
            let _ = ready.send(Err(format!("CreateDCRenderTarget failed: {e}")));
            return;
        }
    };
    let dwrite: Option<IDWriteFactory> =
        unsafe { DWriteCreateFactory::<IDWriteFactory>(DWRITE_FACTORY_TYPE_SHARED) }.ok();

    let hinstance = unsafe { GetModuleHandleW(None) }.ok();
    let arrow_cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default();
    let class = WNDCLASSW {
        lpfnWndProc: Some(hud_wnd_proc),
        hInstance: hinstance.unwrap_or_default().into(),
        hCursor: arrow_cursor,
        lpszClassName: w!("MoustacheNativeHud"),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&class);
    }
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT,
            w!("MoustacheNativeHud"),
            w!("Moustache HUD"),
            WS_POPUP,
            0,
            0,
            220,
            44,
            None,
            None,
            hinstance.map(Into::into),
            None,
        )
    }) else {
        let _ = ready.send(Err("CreateWindowExW for Native HUD failed".into()));
        return;
    };
    disable_dwm_chrome(hwnd);

    HUD_CTX.with_borrow_mut(|slot| {
        *slot = Some((
            shared,
            WindowRender {
                factory,
                target,
                dwrite,
                phase: 0.0,
                cur_w: 0.0,
                cur_h: 0.0,
                is_hovered: false,
                hover_pos: None,
                click_transparent: true,
                in_finished_state: false,
                finished_timer: FinishedToastTimer::default(),
                logged_failure: false,
            },
        ));
    });

    let tid = unsafe { GetCurrentThreadId() };
    let _ = ready.send(Ok(tid));

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.0 > 0 {
        if msg.message == WM_HUD_SYNC {
            sync_window(hwnd);
            continue;
        }
        unsafe {
            DispatchMessageW(&msg);
        }
    }
    HUD_CTX.with_borrow_mut(|slot| *slot = None);
}

/// True while a full-screen game or video, or a presentation, owns the screen.
fn fullscreen_app_active() -> bool {
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => matches!(
            state,
            QUNS_BUSY | QUNS_RUNNING_D3D_FULL_SCREEN | QUNS_PRESENTATION_MODE
        ),
        Err(_) => false,
    }
}

fn sync_window(hwnd: HWND) {
    HUD_CTX.with_borrow_mut(|slot| {
        let Some((shared, render)) = slot.as_mut() else {
            return;
        };
        let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
        let idle = matches!(guard.state, HudState::Idle);
        let show_active = guard.visible && !idle;
        let show_idle_bar = idle && guard.always_visible;
        let active_anim = matches!(
            guard.state,
            HudState::Recording { .. } | HudState::Processing
        );
        let state = guard.state.clone();
        let pos = guard.position;
        let meter = Arc::clone(&guard.meter);
        drop(guard);

        let (tw, th) = hud_logical_dimensions(&state);
        let hidden_for_fullscreen = show_idle_bar && fullscreen_app_active();
        let visible = (show_active || show_idle_bar) && !hidden_for_fullscreen;

        let is_finished = matches!(state, HudState::Finished { .. });
        if is_finished && !render.in_finished_state {
            render.in_finished_state = true;
            render.finished_timer.start();
            unsafe {
                let _ = SetTimer(Some(hwnd), TIMER_FINISHED, FINISHED_TICK_MS, None);
            }
        } else if !is_finished && render.in_finished_state {
            render.in_finished_state = false;
            render.finished_timer.stop();
            unsafe {
                let _ = KillTimer(Some(hwnd), TIMER_FINISHED);
            }
        }

        let want_transparent = !visible || hud_is_click_transparent(&state);
        set_click_transparent(hwnd, want_transparent, &mut render.click_transparent);

        unsafe {
            if show_idle_bar {
                let _ = SetTimer(Some(hwnd), TIMER_IDLE_CHECK, IDLE_CHECK_MS, None);
            } else {
                let _ = KillTimer(Some(hwnd), TIMER_IDLE_CHECK);
            }
            if !visible {
                let _ = KillTimer(Some(hwnd), TIMER_REFRESH);
                let _ = ShowWindow(hwnd, SW_HIDE);
                render.cur_w = 0.0;
                render.cur_h = 0.0;
                render.is_hovered = false;
                render.hover_pos = None;
                return;
            }
        }

        // Smoothly ease pill dimensions toward the target state size.
        if render.cur_w <= 0.0 {
            render.cur_w = tw;
            render.cur_h = th;
        } else {
            render.cur_w += (tw - render.cur_w) * 0.30;
            render.cur_h += (th - render.cur_h) * 0.30;
            if (tw - render.cur_w).abs() < 0.6 && (th - render.cur_h).abs() < 0.6 {
                render.cur_w = tw;
                render.cur_h = th;
            }
        }
        let resizing = render.cur_w != tw || render.cur_h != th;

        unsafe {
            if active_anim || resizing {
                let _ = SetTimer(Some(hwnd), TIMER_REFRESH, FRAME_MS, None);
            } else {
                let _ = KillTimer(Some(hwnd), TIMER_REFRESH);
            }
        }

        let size = (render.cur_w, render.cur_h);
        paint_layered_pill(hwnd, render, &state, pos, &meter, size);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
    });
}

fn draw_text_d2d(
    target: &ID2D1DCRenderTarget,
    dwrite: Option<&IDWriteFactory>,
    text: &str,
    rect: RectF,
    font_size: f32,
    center_h: bool,
    color: &D2D1_COLOR_F,
) {
    let Some(dw) = dwrite else {
        return;
    };
    let Ok(format): Result<IDWriteTextFormat, _> = (unsafe {
        dw.CreateTextFormat(
            w!("Segoe UI Variable Text"),
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            font_size,
            w!("en-US"),
        )
    }) else {
        return;
    };
    unsafe {
        let _ = format.SetTextAlignment(if center_h {
            DWRITE_TEXT_ALIGNMENT_CENTER
        } else {
            DWRITE_TEXT_ALIGNMENT_LEADING
        });
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
    }
    let Ok(brush) = (unsafe { target.CreateSolidColorBrush(color, None) }) else {
        return;
    };
    let utf16: Vec<u16> = text.encode_utf16().collect();
    let d2d_rect = D2D_RECT_F {
        left: rect.left,
        top: rect.top,
        right: rect.right,
        bottom: rect.bottom,
    };
    unsafe {
        target.DrawText(
            &utf16,
            &format,
            &d2d_rect,
            &brush,
            None::<&ID2D1SvgGlyphStyle>,
            0,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

fn paint_layered_pill(
    hwnd: HWND,
    render: &mut WindowRender,
    state: &HudState,
    pos: HudPosition,
    meter: &WaveformMeter,
    (lw, lh): (f32, f32),
) {
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32;
    let scale = dpi / 96.0;
    let width = (lw * scale).round() as i32;
    let height = (lh * scale).round() as i32;
    let wf = width as f32;
    let hf = height as f32;

    let mut work = RECT::default();
    let _ = unsafe {
        SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some(&mut work as *mut _ as *mut _),
            windows::Win32::UI::WindowsAndMessaging::SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    let margin = (14.0 * scale).round() as i32;
    let anchor = pos.anchor.clamp(0.0, 1.0);
    let (wx, wy) = match pos.edge {
        HudEdge::Bottom => (
            work.left
                + ((f32::from((work.right - work.left - width).max(0) as u16)) * anchor) as i32,
            work.bottom - height - margin,
        ),
        HudEdge::Left => (
            work.left + margin,
            work.top
                + ((f32::from((work.bottom - work.top - height).max(0) as u16)) * anchor) as i32,
        ),
        HudEdge::Right => (
            work.right - width - margin,
            work.top
                + ((f32::from((work.bottom - work.top - height).max(0) as u16)) * anchor) as i32,
        ),
    };

    unsafe {
        let mem_dc: HDC = CreateCompatibleDC(None);
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let Ok(bmp): Result<HBITMAP, _> =
            CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(mem_dc);
            return;
        };
        let old = SelectObject(mem_dc, bmp.into());
        let bind_rect = RECT {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        if render.target.BindDC(mem_dc, &bind_rect).is_ok() {
            render.target.BeginDraw();
            render.target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            let bg_color = match state {
                HudState::Notice { is_error: true, .. } => D2D1_COLOR_F {
                    r: 0.36,
                    g: 0.09,
                    b: 0.08,
                    a: 0.95,
                },
                HudState::Idle => PILL_BG_IDLE,
                _ => PILL_BG,
            };
            let pill_rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 1.0,
                    top: 1.0,
                    right: wf - 1.0,
                    bottom: hf - 1.0,
                },
                radiusX: (hf - 2.0) * 0.5,
                radiusY: (hf - 2.0) * 0.5,
            };
            if let Ok(bg_brush) = render.target.CreateSolidColorBrush(&bg_color, None) {
                render.target.FillRoundedRectangle(&pill_rect, &bg_brush);
            }
            if !matches!(state, HudState::Idle)
                && let Ok(border_brush) = render.target.CreateSolidColorBrush(&PILL_BORDER, None)
            {
                render
                    .target
                    .DrawRoundedRectangle(&pill_rect, &border_brush, 1.0 * scale, None);
            }

            match state {
                HudState::Recording { hands_free } => {
                    let (_, bars) = meter.snapshot();
                    let layout = compute_recording_layout(wf, hf, scale, &bars);
                    let bar_color = if *hands_free { COPPER_LIGHT } else { COPPER };
                    if let Ok(bar_brush) = render.target.CreateSolidColorBrush(&bar_color, None) {
                        for b in &layout.bars {
                            let r = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: b.left,
                                    top: b.top,
                                    right: b.right,
                                    bottom: b.bottom,
                                },
                                radiusX: b.width() * 0.5,
                                radiusY: b.width() * 0.5,
                            };
                            render.target.FillRoundedRectangle(&r, &bar_brush);
                        }
                    }

                    // Hovering subtly reveals symmetric Cancel (x) and Stop (square) controls.
                    if render.is_hovered {
                        let cancel_hovered = render
                            .hover_pos
                            .is_some_and(|(hx, hy)| layout.cancel_btn.contains(hx, hy));
                        let stop_hovered = render
                            .hover_pos
                            .is_some_and(|(hx, hy)| layout.stop_btn.contains(hx, hy));

                        let cancel_bg = if cancel_hovered {
                            SURFACE_BTN_HOVER
                        } else {
                            SURFACE_BTN
                        };
                        if let Ok(cb) = render.target.CreateSolidColorBrush(&cancel_bg, None) {
                            let cr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: layout.cancel_btn.left,
                                    top: layout.cancel_btn.top,
                                    right: layout.cancel_btn.right,
                                    bottom: layout.cancel_btn.bottom,
                                },
                                radiusX: layout.cancel_btn.width() * 0.5,
                                radiusY: layout.cancel_btn.height() * 0.5,
                            };
                            render.target.FillRoundedRectangle(&cr, &cb);
                        }
                        draw_text_d2d(
                            &render.target,
                            render.dwrite.as_ref(),
                            "×",
                            layout.cancel_btn,
                            13.0 * scale,
                            true,
                            &TEXT_CREAM,
                        );

                        let stop_bg = if stop_hovered {
                            SURFACE_BTN_HOVER
                        } else {
                            SURFACE_BTN
                        };
                        if let Ok(sb) = render.target.CreateSolidColorBrush(&stop_bg, None) {
                            let sr = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: layout.stop_btn.left,
                                    top: layout.stop_btn.top,
                                    right: layout.stop_btn.right,
                                    bottom: layout.stop_btn.bottom,
                                },
                                radiusX: layout.stop_btn.width() * 0.5,
                                radiusY: layout.stop_btn.height() * 0.5,
                            };
                            render.target.FillRoundedRectangle(&sr, &sb);
                        }
                        let sq_r = 4.2 * scale;
                        let sq_cx = layout.stop_btn.center_x();
                        let sq_cy = layout.stop_btn.center_y();
                        if let Ok(sq_brush) =
                            render.target.CreateSolidColorBrush(&COPPER_LIGHT, None)
                        {
                            let sq = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: sq_cx - sq_r,
                                    top: sq_cy - sq_r,
                                    right: sq_cx + sq_r,
                                    bottom: sq_cy + sq_r,
                                },
                                radiusX: 1.5 * scale,
                                radiusY: 1.5 * scale,
                            };
                            render.target.FillRoundedRectangle(&sq, &sq_brush);
                        }
                    }
                }
                HudState::Idle => {
                    let dot = D2D1_COLOR_F { a: 0.75, ..COPPER };
                    if let Ok(dot_brush) = render.target.CreateSolidColorBrush(&dot, None) {
                        let cy = hf * 0.5;
                        let rad = 1.6 * scale;
                        for i in 0..5 {
                            let cx = wf * 0.5 + ((i as f32 - 2.0) * 7.0 * scale);
                            let r = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx - rad,
                                    top: cy - rad,
                                    right: cx + rad,
                                    bottom: cy + rad,
                                },
                                radiusX: rad,
                                radiusY: rad,
                            };
                            render.target.FillRoundedRectangle(&r, &dot_brush);
                        }
                    }
                }
                HudState::Processing => {
                    render.phase = (render.phase + 0.16) % std::f32::consts::TAU;
                    if let Ok(dot_brush) = render.target.CreateSolidColorBrush(&TEXT_CREAM, None) {
                        let cy = hf * 0.5;
                        for i in 0..3 {
                            let cx = wf * 0.5 + ((i as f32 - 1.0) * 16.0 * scale);
                            let dy = (render.phase + (i as f32) * 1.1).sin() * 3.0 * scale;
                            let rad = 3.2 * scale;
                            let r = D2D1_ROUNDED_RECT {
                                rect: D2D_RECT_F {
                                    left: cx - rad,
                                    top: cy + dy - rad,
                                    right: cx + rad,
                                    bottom: cy + dy + rad,
                                },
                                radiusX: rad,
                                radiusY: rad,
                            };
                            render.target.FillRoundedRectangle(&r, &dot_brush);
                        }
                    }
                }
                HudState::Finished { label } => {
                    let layout = compute_finished_layout(wf, hf, scale);
                    if let Ok(dot_brush) = render.target.CreateSolidColorBrush(&SUCCESS_GREEN, None)
                    {
                        let dr = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: layout.indicator_dot.left,
                                top: layout.indicator_dot.top,
                                right: layout.indicator_dot.right,
                                bottom: layout.indicator_dot.bottom,
                            },
                            radiusX: layout.indicator_dot.width() * 0.5,
                            radiusY: layout.indicator_dot.height() * 0.5,
                        };
                        render.target.FillRoundedRectangle(&dr, &dot_brush);
                    }
                    let text_label = if render.finished_timer.copied_feedback {
                        "Copied"
                    } else {
                        label.as_str()
                    };
                    draw_text_d2d(
                        &render.target,
                        render.dwrite.as_ref(),
                        text_label,
                        layout.label_rect,
                        12.5 * scale,
                        false,
                        &TEXT_CREAM,
                    );

                    let copy_hovered = render
                        .hover_pos
                        .is_some_and(|(hx, hy)| layout.copy_btn.contains(hx, hy));
                    let btn_bg = if copy_hovered {
                        SURFACE_BTN_HOVER
                    } else {
                        SURFACE_BTN
                    };
                    if let Ok(bb) = render.target.CreateSolidColorBrush(&btn_bg, None) {
                        let br = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: layout.copy_btn.left,
                                top: layout.copy_btn.top,
                                right: layout.copy_btn.right,
                                bottom: layout.copy_btn.bottom,
                            },
                            radiusX: layout.copy_btn.height() * 0.5,
                            radiusY: layout.copy_btn.height() * 0.5,
                        };
                        render.target.FillRoundedRectangle(&br, &bb);
                    }
                    let copy_label = if render.finished_timer.copied_feedback {
                        "Copied"
                    } else {
                        "Copy"
                    };
                    let copy_color = if render.finished_timer.copied_feedback {
                        SUCCESS_GREEN
                    } else {
                        COPPER_LIGHT
                    };
                    draw_text_d2d(
                        &render.target,
                        render.dwrite.as_ref(),
                        copy_label,
                        layout.copy_btn,
                        11.5 * scale,
                        true,
                        &copy_color,
                    );
                }
                HudState::Notice { message, .. } => {
                    let msg_rect = RectF {
                        left: 14.0 * scale,
                        top: 0.0,
                        right: (wf - 14.0 * scale).max(16.0 * scale),
                        bottom: hf,
                    };
                    let color = if message.is_empty() {
                        &TEXT_MUTED
                    } else {
                        &TEXT_CREAM
                    };
                    draw_text_d2d(
                        &render.target,
                        render.dwrite.as_ref(),
                        message,
                        msg_rect,
                        12.0 * scale,
                        true,
                        color,
                    );
                }
            }

            if let Err(err) = render.target.EndDraw(None, None) {
                if !render.logged_failure {
                    tracing::warn!("HUD EndDraw failed ({err}); recreating the render target");
                    render.logged_failure = true;
                }
                if let Ok(fresh) = render.factory.CreateDCRenderTarget(&dc_target_props()) {
                    render.target = fresh;
                }
            }
        } else if !render.logged_failure {
            tracing::warn!("HUD BindDC failed; the pill cannot draw");
            render.logged_failure = true;
        }

        let dst_pt = POINT { x: wx, y: wy };
        let dst_sz = SIZE {
            cx: width,
            cy: height,
        };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOPMOST),
            wx,
            wy,
            width,
            height,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
        if let Err(err) = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&dst_pt),
            Some(&dst_sz),
            Some(mem_dc),
            Some(&src_pt),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        ) && !render.logged_failure
        {
            tracing::warn!("HUD UpdateLayeredWindow failed: {err}");
            render.logged_failure = true;
        }
        SelectObject(mem_dc, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem_dc);
    }
}

fn repaint_now(hwnd: HWND) {
    HUD_CTX.with_borrow_mut(|slot| {
        let Some((shared, render)) = slot.as_mut() else {
            return;
        };
        let (state, pos, meter) = {
            let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                guard.state.clone(),
                guard.position,
                Arc::clone(&guard.meter),
            )
        };
        if render.cur_w > 0.0 && render.cur_h > 0.0 {
            let size = (render.cur_w, render.cur_h);
            paint_layered_pill(hwnd, render, &state, pos, &meter, size);
        }
    });
}

fn dismiss_finished_to_idle(hwnd: HWND) {
    HUD_CTX.with_borrow_mut(|slot| {
        let Some((shared, render)) = slot.as_mut() else {
            return;
        };
        render.in_finished_state = false;
        render.finished_timer.stop();
        {
            let mut guard = shared.lock().unwrap_or_else(|e| e.into_inner());
            if matches!(guard.state, HudState::Finished { .. }) {
                guard.state = HudState::Idle;
                guard.visible = false;
            }
        }
    });
    unsafe {
        let _ = KillTimer(Some(hwnd), TIMER_FINISHED);
    }
    sync_window(hwnd);
}

unsafe extern "system" fn hud_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_NCPAINT | WM_NCACTIVATE => LRESULT(0),
        WM_NCHITTEST => {
            let transparent = HUD_CTX.with_borrow(|slot| {
                let Some((shared, _)) = slot.as_ref() else {
                    return true;
                };
                let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                !guard.visible || hud_is_click_transparent(&guard.state)
            });
            if transparent {
                LRESULT(HTTRANSPARENT as isize)
            } else {
                LRESULT(HTCLIENT as isize)
            }
        }
        WM_SETCURSOR => {
            let scale = (unsafe { GetDpiForWindow(hwnd) }.max(96) as f32) / 96.0;
            let use_hand = HUD_CTX.with_borrow(|slot| {
                let Some((shared, render)) = slot.as_ref() else {
                    return false;
                };
                let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                let wf = render.cur_w * scale;
                let hf = render.cur_h * scale;
                match (&guard.state, render.hover_pos) {
                    (HudState::Recording { .. }, Some((hx, hy))) => {
                        let layout = compute_recording_layout(wf, hf, scale, &[0.0; WAVEFORM_BARS]);
                        layout.cancel_btn.contains(hx, hy) || layout.stop_btn.contains(hx, hy)
                    }
                    (HudState::Finished { .. }, Some((hx, hy))) => {
                        let layout = compute_finished_layout(wf, hf, scale);
                        layout.copy_btn.contains(hx, hy)
                    }
                    _ => false,
                }
            });
            let cursor_id = if use_hand { IDC_HAND } else { IDC_ARROW };
            if let Ok(cur) = unsafe { LoadCursorW(None, cursor_id) } {
                unsafe {
                    let _ = SetCursor(Some(cur));
                }
            }
            LRESULT(1)
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let should_repaint = HUD_CTX.with_borrow_mut(|slot| {
                let Some((shared, render)) = slot.as_mut() else {
                    return false;
                };
                if !render.is_hovered {
                    render.is_hovered = true;
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    unsafe {
                        let _ = TrackMouseEvent(&mut tme);
                    }
                }
                render.hover_pos = Some((x, y));
                let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                matches!(
                    guard.state,
                    HudState::Recording { .. } | HudState::Finished { .. }
                )
            });
            if should_repaint {
                repaint_now(hwnd);
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE_MSG => {
            HUD_CTX.with_borrow_mut(|slot| {
                if let Some((_, render)) = slot.as_mut() {
                    render.is_hovered = false;
                    render.hover_pos = None;
                }
            });
            repaint_now(hwnd);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_FINISHED => {
            let expired = HUD_CTX.with_borrow_mut(|slot| {
                let Some((_, render)) = slot.as_mut() else {
                    return false;
                };
                render
                    .finished_timer
                    .tick(FINISHED_TICK_MS, render.is_hovered)
            });
            if expired {
                dismiss_finished_to_idle(hwnd);
            }
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == TIMER_REFRESH || wparam.0 == TIMER_IDLE_CHECK => {
            sync_window(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let scale = (unsafe { GetDpiForWindow(hwnd) }.max(96) as f32) / 96.0;
            enum ClickOutcome {
                Action(
                    Arc<dyn Fn(HudClickAction) + Send + Sync>,
                    HudClickAction,
                    bool,
                ),
                DismissFinished,
                None,
            }
            let outcome = HUD_CTX.with_borrow_mut(|slot| {
                let Some((shared, render)) = slot.as_mut() else {
                    return ClickOutcome::None;
                };
                let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                let wf = render.cur_w * scale;
                let hf = render.cur_h * scale;
                match guard.state {
                    HudState::Idle => ClickOutcome::None,
                    HudState::Recording { .. } => {
                        let layout = compute_recording_layout(wf, hf, scale, &[0.0; WAVEFORM_BARS]);
                        let action = match recording_hit_test(&layout, x, scale) {
                            RecordingHit::Cancel => HudClickAction::Cancel,
                            RecordingHit::Stop => HudClickAction::Stop,
                        };
                        match guard.on_click.as_ref() {
                            Some(cb) => ClickOutcome::Action(Arc::clone(cb), action, false),
                            None => ClickOutcome::None,
                        }
                    }
                    HudState::Processing => match guard.on_click.as_ref() {
                        Some(cb) => {
                            ClickOutcome::Action(Arc::clone(cb), HudClickAction::Cancel, false)
                        }
                        None => ClickOutcome::None,
                    },
                    HudState::Finished { .. } => {
                        let layout = compute_finished_layout(wf, hf, scale);
                        if layout.copy_btn.contains(x, y) {
                            render.finished_timer.mark_copied();
                            match guard.on_click.as_ref() {
                                Some(cb) => ClickOutcome::Action(
                                    Arc::clone(cb),
                                    HudClickAction::CopyLast,
                                    true,
                                ),
                                None => ClickOutcome::None,
                            }
                        } else {
                            ClickOutcome::DismissFinished
                        }
                    }
                    HudState::Notice { .. } => ClickOutcome::None,
                }
            });
            match outcome {
                ClickOutcome::Action(cb, action, repaint) => {
                    cb(action);
                    if repaint {
                        repaint_now(hwnd);
                    }
                }
                ClickOutcome::DismissFinished => dismiss_finished_to_idle(hwnd),
                ClickOutcome::None => {}
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
