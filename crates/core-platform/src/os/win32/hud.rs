//! Native Windows Direct2D + `UpdateLayeredWindow` HUD Pill (`120fps` timer
//! while Recording/Processing or resizing, zero WebView, per-monitor DPIv2,
//! zero focus stealing).
//!
//! Rendering: Direct2D draws into a premultiplied 32-bit BGRA top-down DIB through
//! an `ID2D1DCRenderTarget`, and `UpdateLayeredWindow(ULW_ALPHA)` with
//! `AC_SRC_ALPHA` puts it on screen. An `ID2D1HwndRenderTarget` is never used:
//! on a `WS_EX_LAYERED` window it draws nothing visible.
//!
//! v2.1.2 fixes: the render target DPI is pinned to 96 so one Direct2D unit is one
//! pixel (the code already scales by the monitor DPI; without the pin Direct2D
//! scaled a second time and drew outside the bitmap at 125 %/150 %), a failed
//! `EndDraw` recreates the render target instead of leaving the pill transparent
//! for ever, and every failure is logged. The optional idle bar stays on screen
//! between dictations and hides during full-screen apps and presentations.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D_RECT_F, D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_RENDER_TARGET_PROPERTIES, D2D1_ROUNDED_RECT,
    D2D1CreateFactory, ID2D1DCRenderTarget, ID2D1Factory,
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
use windows::Win32::UI::Shell::{
    QUNS_BUSY, QUNS_PRESENTATION_MODE, QUNS_RUNNING_D3D_FULL_SCREEN, SHQueryUserNotificationState,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, HWND_TOPMOST, KillTimer,
    MA_NOACTIVATE, MSG, PostThreadMessageW, RegisterClassW, SPI_GETWORKAREA, SW_HIDE,
    SW_SHOWNOACTIVATE, SWP_NOACTIVATE, SetTimer, SetWindowPos, ShowWindow, SystemParametersInfoW,
    ULW_ALPHA, UpdateLayeredWindow, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_TIMER, WNDCLASSW,
    WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::w;

use crate::hud::{HudEdge, WAVEFORM_BARS};
use crate::{HudClickAction, HudError, HudPosition, HudState, WaveformMeter};

const WM_HUD_SYNC: u32 = 0x8000 + 0x61;
const TIMER_REFRESH: usize = 1;
const FRAME_MS: u32 = 8; // ~120fps refresh strictly while Recording/Processing.
/// Re-check for full-screen apps while only the idle bar is shown.
const TIMER_IDLE_CHECK: usize = 2;
const IDLE_CHECK_MS: u32 = 1_500;
/// Copper accent (`#e08b3c`), the same as the app's `--accent` token.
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
    phase: f32,
    /// Current logical size; it eases toward the size of the current state.
    cur_w: f32,
    cur_h: f32,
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
        self.shared.lock().unwrap_or_else(|e| e.into_inner()).state = state;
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

    let hinstance = unsafe { GetModuleHandleW(None) }.ok();
    let class = WNDCLASSW {
        lpfnWndProc: Some(hud_wnd_proc),
        hInstance: hinstance.unwrap_or_default().into(),
        lpszClassName: w!("MoustacheNativeHud"),
        ..Default::default()
    };
    unsafe {
        RegisterClassW(&class);
    }
    let Ok(hwnd) = (unsafe {
        CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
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

    HUD_CTX.with_borrow_mut(|slot| {
        *slot = Some((
            shared,
            WindowRender {
                factory,
                target,
                phase: 0.0,
                cur_w: 0.0,
                cur_h: 0.0,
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

fn logical_dimensions(state: &HudState) -> (f32, f32) {
    match state {
        HudState::Idle => (64.0, 18.0),
        HudState::Recording { .. } => (184.0, 36.0),
        HudState::Processing => (110.0, 34.0),
        HudState::Notice { .. } => (280.0, 38.0),
    }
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

        let (tw, th) = logical_dimensions(&state);
        let hidden_for_fullscreen = show_idle_bar && fullscreen_app_active();
        let visible = (show_active || show_idle_bar) && !hidden_for_fullscreen;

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
                return;
            }
        }

        // Ease the pill size toward the target size (smooth expand / collapse).
        if render.cur_w <= 0.0 {
            render.cur_w = tw;
            render.cur_h = th;
        } else {
            render.cur_w += (tw - render.cur_w) * 0.28;
            render.cur_h += (th - render.cur_h) * 0.28;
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
                    r: 0.45,
                    g: 0.08,
                    b: 0.08,
                    a: 0.94,
                },
                HudState::Idle => D2D1_COLOR_F {
                    r: 0.09,
                    g: 0.09,
                    b: 0.11,
                    a: 0.72,
                },
                _ => D2D1_COLOR_F {
                    r: 0.09,
                    g: 0.09,
                    b: 0.11,
                    a: 0.94,
                },
            };
            if let Ok(bg_brush) = render.target.CreateSolidColorBrush(&bg_color, None) {
                let pill = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: 1.0,
                        top: 1.0,
                        right: (width as f32) - 1.0,
                        bottom: (height as f32) - 1.0,
                    },
                    radiusX: (height as f32) / 2.0,
                    radiusY: (height as f32) / 2.0,
                };
                render.target.FillRoundedRectangle(&pill, &bg_brush);
            }

            if let HudState::Recording { hands_free } = state {
                let (_, bars) = meter.snapshot();
                let bar_color = if *hands_free { COPPER_LIGHT } else { COPPER };
                if let Ok(bar_brush) = render.target.CreateSolidColorBrush(&bar_color, None) {
                    let count = WAVEFORM_BARS as f32;
                    let pad_x = 24.0 * scale;
                    let span = ((width as f32) - 2.0 * pad_x).max(16.0);
                    let step = span / count;
                    let bar_w = (step * 0.55).max(2.0);
                    let cy = (height as f32) / 2.0;
                    let max_bh = (height as f32) - 10.0 * scale;
                    for (idx, level) in bars.iter().enumerate() {
                        let bh = ((4.0 + level * 18.0) * scale).min(max_bh.max(2.0));
                        let bx = pad_x + (idx as f32) * step;
                        let r = D2D1_ROUNDED_RECT {
                            rect: D2D_RECT_F {
                                left: bx,
                                top: cy - bh / 2.0,
                                right: bx + bar_w,
                                bottom: cy + bh / 2.0,
                            },
                            radiusX: bar_w / 2.0,
                            radiusY: bar_w / 2.0,
                        };
                        render.target.FillRoundedRectangle(&r, &bar_brush);
                    }
                }
            } else if matches!(state, HudState::Idle) {
                // Five quiet copper dots: "ready, click or press the key to talk".
                let dot = D2D1_COLOR_F { a: 0.75, ..COPPER };
                if let Ok(dot_brush) = render.target.CreateSolidColorBrush(&dot, None) {
                    let cy = (height as f32) / 2.0;
                    let rad = 1.6 * scale;
                    for i in 0..5 {
                        let cx = (width as f32) / 2.0 + ((i as f32 - 2.0) * 7.0 * scale);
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
            } else if matches!(state, HudState::Processing) {
                render.phase = (render.phase + 0.16) % std::f32::consts::TAU;
                let dot_color = D2D1_COLOR_F {
                    r: 0.94,
                    g: 0.94,
                    b: 0.97,
                    a: 0.95,
                };
                if let Ok(dot_brush) = render.target.CreateSolidColorBrush(&dot_color, None) {
                    let cy = (height as f32) / 2.0;
                    for i in 0..3 {
                        let cx = (width as f32) / 2.0 + ((i as f32 - 1.0) * 16.0 * scale);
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
            SWP_NOACTIVATE,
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

unsafe extern "system" fn hud_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_TIMER if wparam.0 == TIMER_REFRESH || wparam.0 == TIMER_IDLE_CHECK => {
            sync_window(hwnd);
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let scale = (unsafe { GetDpiForWindow(hwnd) }.max(96) as f32) / 96.0;
            let click = HUD_CTX.with_borrow(|slot| {
                let (shared, _) = slot.as_ref()?;
                let guard = shared.lock().unwrap_or_else(|e| e.into_inner());
                let action = match guard.state {
                    HudState::Idle => HudClickAction::Start,
                    HudState::Recording { .. } if x < 32.0 * scale => HudClickAction::Cancel,
                    HudState::Recording { .. } => HudClickAction::Stop,
                    _ => return None,
                };
                guard.on_click.as_ref().map(|cb| (Arc::clone(cb), action))
            });
            // Call outside the HUD borrow: the callback may post new HUD state.
            if let Some((cb, action)) = click {
                cb(action);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
