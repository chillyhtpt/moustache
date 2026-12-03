//! Native macOS non-activating `NSPanel` + CoreAnimation `CALayer` Flow Bar HUD.
//!
//! Matches the Windows Direct2D Flow Bar visual design (`#141210` pill with
//! copper `#E08B3C` 16-bar live waveform and compact idle bar), using
//! `NSWindowStyleMask::NonactivatingPanel` + `CanJoinAllSpaces | FullScreenAuxiliary`
//! so it floats cleanly without stealing focus.

use std::cell::RefCell;
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use dispatch2::DispatchQueue;
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send};
use objc2_app_kit::{
    NSBackingStoreType, NSColor, NSEvent, NSPanel, NSScreen, NSView, NSWindowCollectionBehavior,
    NSWindowLevel, NSWindowStyleMask,
};
use objc2_core_foundation::{CGFloat, CGPoint, CGRect, CGSize};
use objc2_foundation::{MainThreadMarker, NSObjectProtocol, NSTimer};
use objc2_quartz_core::{CALayer, CATransaction};

use crate::hud::{
    HudEdge, WAVEFORM_BARS, compute_recording_layout, hud_is_click_transparent,
    hud_logical_dimensions,
};
use crate::{HudClickAction, HudError, HudPosition, HudState, WaveformMeter};

const NS_FLOATING_WINDOW_LEVEL: NSWindowLevel = 25; // NSStatusWindowLevel

struct SharedHud {
    state: HudState,
    position: HudPosition,
    visible: bool,
    always_visible: bool,
    meter: Arc<WaveformMeter>,
    on_click: Option<Arc<dyn Fn(HudClickAction) + Send + Sync>>,
}

struct PillIvars {
    shared: Arc<Mutex<SharedHud>>,
}

define_class!(
    #[unsafe(super(NSView))]
    #[thread_kind = MainThreadOnly]
    #[ivars = PillIvars]
    struct MoustachePillView;

    unsafe impl NSObjectProtocol for MoustachePillView {}

    impl MoustachePillView {
        #[unsafe(method(mouseDown:))]
        fn mouse_down(&self, _event: &NSEvent) {
            let (action, cb) = {
                let guard = self.ivars().shared.lock().unwrap_or_else(|e| e.into_inner());
                let action = match guard.state {
                    HudState::Idle => None,
                    HudState::Recording { .. } => Some(HudClickAction::Stop),
                    HudState::Processing => Some(HudClickAction::Cancel),
                    HudState::Finished { .. } => Some(HudClickAction::CopyLast),
                    HudState::Notice { .. } => None,
                };
                (action, guard.on_click.clone())
            };
            if let (Some(action), Some(cb)) = (action, cb) {
                cb(action);
            }
        }
    }
);

struct HudUi {
    panel: Retained<NSPanel>,
    root_layer: Retained<CALayer>,
    bg_layer: Retained<CALayer>,
    bars: Vec<Retained<CALayer>>,
    timer: Option<Retained<NSTimer>>,
    phase: f32,
    cur_w: f64,
    cur_h: f64,
    finished_at: Option<std::time::Instant>,
}

thread_local! {
    static HUD_UI: RefCell<Option<HudUi>> = const { RefCell::new(None) };
}

pub struct MacOsHud {
    shared: Arc<Mutex<SharedHud>>,
}

impl MacOsHud {
    pub fn new() -> Self {
        Self {
            shared: Arc::new(Mutex::new(SharedHud {
                state: HudState::Idle,
                position: HudPosition::default(),
                visible: false,
                always_visible: false,
                meter: WaveformMeter::new(),
                on_click: None,
            })),
        }
    }

    fn sync_on_main(&self) {
        let shared = Arc::clone(&self.shared);
        DispatchQueue::main().exec_async(move || {
            ensure_and_sync_ui(&shared);
        });
    }

    pub fn show(&self) -> Result<(), HudError> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .visible = true;
        self.sync_on_main();
        Ok(())
    }

    pub fn hide(&self) -> Result<(), HudError> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .visible = false;
        self.sync_on_main();
        Ok(())
    }

    pub fn set_state(&self, state: HudState) -> Result<(), HudError> {
        {
            let mut guard = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            guard.state = state;
            guard.visible = !matches!(guard.state, HudState::Idle);
        }
        self.sync_on_main();
        Ok(())
    }

    pub fn set_position(&self, pos: HudPosition) -> Result<(), HudError> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .position = pos;
        self.sync_on_main();
        Ok(())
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

    pub fn set_always_visible(&self, on: bool) -> Result<(), HudError> {
        self.shared
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .always_visible = on;
        self.sync_on_main();
        Ok(())
    }
}

fn target_size(state: &HudState, always_visible: bool) -> (f64, f64, bool) {
    let (lw, lh) = hud_logical_dimensions(state);
    let show = match state {
        HudState::Idle => always_visible,
        _ => true,
    };
    (f64::from(lw), f64::from(lh), show)
}

fn compute_origin(pos: HudPosition, w: f64, h: f64, screen: CGRect) -> CGPoint {
    let margin = 18.0;
    let anchor = f64::from(pos.anchor.clamp(0.05, 0.95));
    match pos.edge {
        HudEdge::Bottom => CGPoint::new(
            screen.origin.x + (screen.size.width - w) * anchor,
            screen.origin.y + margin,
        ),
        HudEdge::Left => CGPoint::new(
            screen.origin.x + margin,
            screen.origin.y + (screen.size.height - h) * (1.0 - anchor),
        ),
        HudEdge::Right => CGPoint::new(
            screen.origin.x + screen.size.width - w - margin,
            screen.origin.y + (screen.size.height - h) * (1.0 - anchor),
        ),
    }
}

fn ensure_and_sync_ui(shared: &Arc<Mutex<SharedHud>>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    HUD_UI.with_borrow_mut(|slot| {
        if slot.is_none() {
            *slot = create_ui(mtm, shared);
        }
        let Some(ui) = slot.as_mut() else {
            return;
        };
        let (state, position, visible, always_visible) = {
            let g = shared.lock().unwrap_or_else(|e| e.into_inner());
            (g.state.clone(), g.position, g.visible, g.always_visible)
        };
        let (tw, th, should_show) = target_size(&state, always_visible || visible);
        ui.cur_w = tw;
        ui.cur_h = th;

        if !should_show {
            ui.panel.orderOut(None);
            if let Some(t) = ui.timer.take() {
                t.invalidate();
            }
            return;
        }

        let screen = NSScreen::mainScreen(mtm)
            .map(|s| s.visibleFrame())
            .unwrap_or_else(|| CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(1440.0, 900.0)));
        let origin = compute_origin(position, tw, th, screen);
        ui.panel
            .setIgnoresMouseEvents(hud_is_click_transparent(&state));
        ui.panel
            .setFrame_display(CGRect::new(origin, CGSize::new(tw, th)), true);
        ui.panel.orderFrontRegardless();
        render_frame(ui, shared);

        let needs_anim = matches!(
            state,
            HudState::Recording { .. } | HudState::Processing | HudState::Finished { .. }
        );
        if matches!(state, HudState::Finished { .. }) {
            if ui.finished_at.is_none() {
                ui.finished_at = Some(std::time::Instant::now());
            }
        } else {
            ui.finished_at = None;
        }
        if needs_anim && ui.timer.is_none() {
            let shared_tick = Arc::clone(shared);
            let block = RcBlock::new(move |_timer: std::ptr::NonNull<NSTimer>| {
                HUD_UI.with_borrow_mut(|slot| {
                    if let Some(ui) = slot.as_mut() {
                        if let Some(started) = ui.finished_at
                            && started.elapsed() >= std::time::Duration::from_millis(2_500)
                        {
                            ui.finished_at = None;
                            {
                                let mut g = shared_tick.lock().unwrap_or_else(|e| e.into_inner());
                                if matches!(g.state, HudState::Finished { .. }) {
                                    g.state = HudState::Idle;
                                    g.visible = false;
                                }
                            }
                            ui.panel.orderOut(None);
                            if let Some(t) = ui.timer.take() {
                                t.invalidate();
                            }
                            return;
                        }
                        render_frame(ui, &shared_tick);
                    }
                });
            });
            let timer = unsafe {
                NSTimer::scheduledTimerWithTimeInterval_repeats_block(1.0 / 60.0, true, &block)
            };
            ui.timer = Some(timer);
        } else if !needs_anim && let Some(t) = ui.timer.take() {
            t.invalidate();
        }
    });
}

fn create_ui(mtm: MainThreadMarker, shared: &Arc<Mutex<SharedHud>>) -> Option<HudUi> {
    let style = NSWindowStyleMask::NonactivatingPanel | NSWindowStyleMask::Borderless;
    let rect = CGRect::new(CGPoint::new(100.0, 40.0), CGSize::new(54.0, 10.0));
    let panel = NSPanel::alloc(mtm);
    let panel = NSPanel::initWithContentRect_styleMask_backing_defer(
        panel,
        rect,
        style,
        NSBackingStoreType::Buffered,
        false,
    );
    panel.setFloatingPanel(true);
    panel.setBecomesKeyOnlyIfNeeded(true);
    panel.setOpaque(false);
    panel.setBackgroundColor(Some(&NSColor::clearColor()));
    panel.setHasShadow(true);
    panel.setLevel(NS_FLOATING_WINDOW_LEVEL);
    panel.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary,
    );

    let view_alloc = MoustachePillView::alloc(mtm).set_ivars(PillIvars {
        shared: Arc::clone(shared),
    });
    let view: Retained<MoustachePillView> =
        unsafe { msg_send![super(view_alloc), initWithFrame: rect] };
    view.setWantsLayer(true);

    let root_layer = CALayer::layer();
    let bg_layer = CALayer::layer();
    let bg_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.078, 0.071, 0.063, 0.94);
    let border_color = NSColor::colorWithSRGBRed_green_blue_alpha(0.878, 0.545, 0.235, 0.35);
    bg_layer.setBackgroundColor(Some(&bg_color.CGColor()));
    bg_layer.setBorderColor(Some(&border_color.CGColor()));
    bg_layer.setBorderWidth(1.0);
    root_layer.addSublayer(&bg_layer);

    let copper = NSColor::colorWithSRGBRed_green_blue_alpha(0.878, 0.545, 0.235, 1.0);
    let copper_cg = copper.CGColor();
    let mut bars = Vec::with_capacity(WAVEFORM_BARS);
    for _ in 0..WAVEFORM_BARS {
        let bar = CALayer::layer();
        bar.setBackgroundColor(Some(&copper_cg));
        bar.setCornerRadius(1.5);
        root_layer.addSublayer(&bar);
        bars.push(bar);
    }

    view.setLayer(Some(&root_layer));
    panel.setContentView(Some(&view));
    let _ = std::mem::size_of::<*const AnyObject>();

    Some(HudUi {
        panel,
        root_layer,
        bg_layer,
        bars,
        timer: None,
        phase: 0.0,
        cur_w: 54.0,
        cur_h: 10.0,
        finished_at: None,
    })
}

fn render_frame(ui: &mut HudUi, shared: &Arc<Mutex<SharedHud>>) {
    let (state, meter) = {
        let g = shared.lock().unwrap_or_else(|e| e.into_inner());
        (g.state.clone(), Arc::clone(&g.meter))
    };
    let (rms, bands) = meter.snapshot();
    ui.phase = (ui.phase + 0.14) % std::f32::consts::TAU;

    CATransaction::begin();
    CATransaction::setDisableActions(true);

    let w = ui.cur_w as CGFloat;
    let h = ui.cur_h as CGFloat;
    let bounds = CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(w, h));
    ui.root_layer.setFrame(bounds);
    ui.bg_layer.setFrame(bounds);
    ui.bg_layer.setCornerRadius(h * 0.5);

    match state {
        HudState::Idle => {
            for bar in &ui.bars {
                bar.setFrame(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0)));
            }
        }
        HudState::Recording { .. } => {
            let mut norm_bars = [0.0f32; WAVEFORM_BARS];
            for (i, slot) in norm_bars.iter_mut().enumerate() {
                *slot = (bands[i] * 0.8 + rms * 0.35).clamp(0.08, 1.0);
            }
            let layout = compute_recording_layout(w as f32, h as f32, 1.0, &norm_bars);
            for (i, bar) in ui.bars.iter().enumerate() {
                let r = layout.bars[i];
                bar.setFrame(CGRect::new(
                    CGPoint::new(f64::from(r.left), f64::from(r.top)),
                    CGSize::new(f64::from(r.width()), f64::from(r.height())),
                ));
            }
        }
        HudState::Processing => {
            let pad_x = 22.0;
            let usable = (w - pad_x * 2.0).max(16.0);
            let step = usable / (WAVEFORM_BARS as f64);
            let bar_w = 2.5;
            for (i, bar) in ui.bars.iter().enumerate() {
                let wave = 0.5 + 0.45 * ((ui.phase + i as f32 * 0.45).sin());
                let bh = (h - 14.0) * f64::from(wave);
                let bx = pad_x + (i as f64) * step + (step - bar_w) * 0.5;
                let by = (h - bh) * 0.5;
                bar.setFrame(CGRect::new(CGPoint::new(bx, by), CGSize::new(bar_w, bh)));
            }
        }
        HudState::Finished { .. } => {
            let green = NSColor::colorWithSRGBRed_green_blue_alpha(0.498, 0.714, 0.522, 1.0);
            ui.bg_layer.setBorderColor(Some(&green.CGColor()));
            for bar in &ui.bars {
                bar.setFrame(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0)));
            }
        }
        HudState::Notice { is_error, .. } => {
            let color = if is_error {
                NSColor::colorWithSRGBRed_green_blue_alpha(0.95, 0.42, 0.35, 1.0)
            } else {
                NSColor::colorWithSRGBRed_green_blue_alpha(0.878, 0.545, 0.235, 1.0)
            };
            ui.bg_layer.setBorderColor(Some(&color.CGColor()));
            for bar in &ui.bars {
                bar.setFrame(CGRect::new(CGPoint::new(0.0, 0.0), CGSize::new(0.0, 0.0)));
            }
        }
    }

    CATransaction::commit();
}
