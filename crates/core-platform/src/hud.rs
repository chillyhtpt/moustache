//! Native OS HUD Pill contract (Direct2D layered window on Windows,
//! non-activating NSPanel + CoreAnimation/Metal NSView on macOS).
//!
//! Strictly minimal: displays centered recording waveform (with subtle hover
//! Cancel/Stop buttons), processing indicator, brief Finished confirmation with
//! 1-click Copy, or error notice. Zero WebView rendering, zero focus stealing.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use specta::Type;

pub const WAVEFORM_BARS: usize = 16;
pub const FINISHED_AUTO_DISMISS_MS: u32 = 2_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(rename_all = "camelCase")]
pub enum HudEdge {
    #[default]
    Bottom,
    Left,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct HudPosition {
    pub edge: HudEdge,
    /// Normalized 0.0..=1.0 offset along `edge`.
    pub anchor: f32,
}

impl Default for HudPosition {
    fn default() -> Self {
        Self {
            edge: HudEdge::Bottom,
            anchor: 0.5,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type, Default)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum HudState {
    #[default]
    Idle,
    Recording {
        hands_free: bool,
    },
    Processing,
    Finished {
        label: String,
    },
    Notice {
        message: String,
        is_error: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudClickAction {
    /// Click on the idle bar: start hands-free dictation.
    Start,
    Stop,
    Cancel,
    /// Click on the 1-click Copy button inside the Finished toast pill.
    CopyLast,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RectF {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
}

impl RectF {
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.left && x <= self.right && y >= self.top && y <= self.bottom
    }

    pub fn width(&self) -> f32 {
        (self.right - self.left).max(0.0)
    }

    pub fn height(&self) -> f32 {
        (self.bottom - self.top).max(0.0)
    }

    pub fn center_x(&self) -> f32 {
        (self.left + self.right) * 0.5
    }

    pub fn center_y(&self) -> f32 {
        (self.top + self.bottom) * 0.5
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RecordingLayout {
    pub width: f32,
    pub height: f32,
    pub bars: [RectF; WAVEFORM_BARS],
    pub cancel_btn: RectF,
    pub stop_btn: RectF,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FinishedLayout {
    pub width: f32,
    pub height: f32,
    pub indicator_dot: RectF,
    pub label_rect: RectF,
    pub copy_btn: RectF,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordingHit {
    Cancel,
    Stop,
}

/// Logical dimensions (in 96-DPI units) for each HUD state.
pub fn hud_logical_dimensions(state: &HudState) -> (f32, f32) {
    match state {
        HudState::Idle => (64.0, 14.0),
        HudState::Recording { .. } => (196.0, 38.0),
        HudState::Processing => (112.0, 34.0),
        HudState::Finished { .. } => (214.0, 38.0),
        HudState::Notice { .. } => (280.0, 38.0),
    }
}

/// Idle/hidden pill is click-transparent (`WS_EX_TRANSPARENT`); active states accept non-activating clicks.
pub fn hud_is_click_transparent(state: &HudState) -> bool {
    matches!(state, HudState::Idle)
}

/// Computes exact horizontally and vertically centered 16-bar waveform geometry
/// plus symmetric hover Cancel (`×`) and Stop (`■`) button rects at any DPI scale.
pub fn compute_recording_layout(
    width: f32,
    height: f32,
    scale: f32,
    bars: &[f32; WAVEFORM_BARS],
) -> RecordingLayout {
    let count = WAVEFORM_BARS as f32;
    let bar_w = (2.6 * scale).max(2.0);
    let bar_gap = (3.4 * scale).max(2.0);
    let total_bars_w = count * bar_w + (count - 1.0) * bar_gap;
    let start_x = (width - total_bars_w) * 0.5;
    let cy = height * 0.5;
    let max_bh = (height - 12.0 * scale).max(4.0);

    let mut bar_rects = [RectF {
        left: 0.0,
        top: 0.0,
        right: 0.0,
        bottom: 0.0,
    }; WAVEFORM_BARS];
    for (idx, level) in bars.iter().enumerate() {
        let clamped = if level.is_finite() {
            level.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let bh = ((4.0 + clamped * 18.0) * scale).min(max_bh);
        let left = start_x + (idx as f32) * (bar_w + bar_gap);
        bar_rects[idx] = RectF {
            left,
            top: cy - bh * 0.5,
            right: left + bar_w,
            bottom: cy + bh * 0.5,
        };
    }

    let btn_d = 22.0 * scale;
    let btn_margin = 8.0 * scale;
    let cancel_btn = RectF {
        left: btn_margin,
        top: cy - btn_d * 0.5,
        right: btn_margin + btn_d,
        bottom: cy + btn_d * 0.5,
    };
    let stop_btn = RectF {
        left: width - btn_margin - btn_d,
        top: cy - btn_d * 0.5,
        right: width - btn_margin,
        bottom: cy + btn_d * 0.5,
    };

    RecordingLayout {
        width,
        height,
        bars: bar_rects,
        cancel_btn,
        stop_btn,
    }
}

/// Hit-tests a click inside the Recording pill without stealing focus.
pub fn recording_hit_test(layout: &RecordingLayout, x: f32, scale: f32) -> RecordingHit {
    if x <= layout.cancel_btn.right + 6.0 * scale {
        RecordingHit::Cancel
    } else {
        RecordingHit::Stop
    }
}

/// Computes the Finished confirmation toast layout ("Pasted" / "Finished" + 1-click "Copy" button).
pub fn compute_finished_layout(width: f32, height: f32, scale: f32) -> FinishedLayout {
    let pad = 9.0 * scale;
    let cy = height * 0.5;
    let copy_w = 56.0 * scale;
    let copy_h = 24.0 * scale;
    let copy_btn = RectF {
        left: (width - pad - copy_w).max(pad),
        top: cy - copy_h * 0.5,
        right: (width - pad).max(pad),
        bottom: cy + copy_h * 0.5,
    };
    let dot_r = 3.5 * scale;
    let dot_cx = 16.0 * scale;
    let indicator_dot = RectF {
        left: dot_cx - dot_r,
        top: cy - dot_r,
        right: dot_cx + dot_r,
        bottom: cy + dot_r,
    };
    let label_rect = RectF {
        left: indicator_dot.right + 7.0 * scale,
        top: 0.0,
        right: (copy_btn.left - 6.0 * scale).max(indicator_dot.right + 8.0 * scale),
        bottom: height,
    };
    FinishedLayout {
        width,
        height,
        indicator_dot,
        label_rect,
        copy_btn,
    }
}

/// Tracks the ~2.5 s Finished auto-dismiss countdown, pausing while the pill is hovered.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FinishedToastTimer {
    pub active: bool,
    pub remaining_ms: u32,
    pub copied_feedback: bool,
}

impl FinishedToastTimer {
    pub fn start(&mut self) {
        self.active = true;
        self.remaining_ms = FINISHED_AUTO_DISMISS_MS;
        self.copied_feedback = false;
    }

    pub fn stop(&mut self) {
        self.active = false;
        self.remaining_ms = 0;
        self.copied_feedback = false;
    }

    pub fn mark_copied(&mut self) {
        self.copied_feedback = true;
        // Keep brief confirmation visible for ~1.1 s after clicking Copy.
        self.remaining_ms = self.remaining_ms.max(1_100);
    }

    /// Advances by `elapsed_ms` unless `is_hovered` is true. Returns `true` when expired.
    pub fn tick(&mut self, elapsed_ms: u32, is_hovered: bool) -> bool {
        if !self.active || is_hovered {
            return false;
        }
        self.remaining_ms = self.remaining_ms.saturating_sub(elapsed_ms);
        if self.remaining_ms == 0 {
            self.active = false;
            self.copied_feedback = false;
            return true;
        }
        false
    }
}

/// Lock-free atomic amplitude & frequency-band meter written by `core-audio`
/// and sampled at monitor refresh (up to 120fps) by the native HUD renderer.
#[derive(Debug, Default)]
pub struct WaveformMeter {
    rms_bits: AtomicU32,
    bars: [AtomicU32; WAVEFORM_BARS],
}

impl WaveformMeter {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn push_level(&self, rms: f32) {
        let clamped = rms.clamp(0.0, 1.0);
        self.rms_bits.store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn push_bars(&self, bands: &[f32; WAVEFORM_BARS]) {
        for (slot, val) in self.bars.iter().zip(bands.iter()) {
            slot.store(val.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        }
    }

    pub fn snapshot(&self) -> (f32, [f32; WAVEFORM_BARS]) {
        let rms = f32::from_bits(self.rms_bits.load(Ordering::Relaxed));
        let mut out = [0.0f32; WAVEFORM_BARS];
        for (dst, slot) in out.iter_mut().zip(self.bars.iter()) {
            *dst = f32::from_bits(slot.load(Ordering::Relaxed));
        }
        (rms, out)
    }

    pub fn reset(&self) {
        self.push_level(0.0);
        self.push_bars(&[0.0; WAVEFORM_BARS]);
    }
}

#[derive(Debug, thiserror::Error)]
pub enum HudError {
    #[error("HUD creation failed: {0}")]
    Create(String),
    #[error("HUD render failed: {0}")]
    Render(String),
}

/// OS-native floating pill interface. Implementations MUST NOT steal focus.
pub trait NativeHud: Send + Sync {
    fn show(&self) -> Result<(), HudError>;
    fn hide(&self) -> Result<(), HudError>;
    fn set_state(&self, state: HudState) -> Result<(), HudError>;
    fn set_position(&self, pos: HudPosition) -> Result<(), HudError>;
    fn attach_meter(&self, meter: Arc<WaveformMeter>);
    fn on_click(&self, callback: Arc<dyn Fn(HudClickAction) + Send + Sync>);
    /// Keeps a compact idle bar on screen between dictations ("Always show compact
    /// floating bar"). Backends without an idle bar ignore it.
    fn set_always_visible(&self, _on: bool) -> Result<(), HudError> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_bars_are_strictly_centered_across_dpi_scales() {
        let bars = [0.4f32; WAVEFORM_BARS];
        for scale in [1.0f32, 1.25, 1.5, 2.0] {
            let (lw, lh) = hud_logical_dimensions(&HudState::Recording { hands_free: true });
            let w = (lw * scale).round();
            let h = (lh * scale).round();
            let layout = compute_recording_layout(w, h, scale, &bars);

            let left_margin = layout.bars[0].left;
            let right_margin = w - layout.bars[WAVEFORM_BARS - 1].right;
            assert!(
                (left_margin - right_margin).abs() < 0.01,
                "scale={scale}: left_margin={left_margin} != right_margin={right_margin}"
            );

            // Bars must not collide with symmetric hover Cancel/Stop controls.
            assert!(layout.bars[0].left > layout.cancel_btn.right + 4.0 * scale);
            assert!(layout.bars[WAVEFORM_BARS - 1].right + 4.0 * scale < layout.stop_btn.left);

            // Vertical midpoint alignment.
            for b in layout.bars {
                assert!((b.center_y() - h * 0.5).abs() < 0.01);
            }
        }
    }

    #[test]
    fn recording_hit_test_and_finished_toast_timer_transitions() {
        let bars = [0.2f32; WAVEFORM_BARS];
        let rec = compute_recording_layout(196.0, 38.0, 1.0, &bars);
        assert_eq!(
            recording_hit_test(&rec, rec.cancel_btn.center_x(), 1.0),
            RecordingHit::Cancel
        );
        assert_eq!(
            recording_hit_test(&rec, rec.stop_btn.center_x(), 1.0),
            RecordingHit::Stop
        );
        assert_eq!(recording_hit_test(&rec, 98.0, 1.0), RecordingHit::Stop);

        assert!(hud_is_click_transparent(&HudState::Idle));
        assert!(!hud_is_click_transparent(&HudState::Recording {
            hands_free: false
        }));
        assert!(!hud_is_click_transparent(&HudState::Processing));
        assert!(!hud_is_click_transparent(&HudState::Finished {
            label: "Pasted".into()
        }));

        let fin = compute_finished_layout(214.0, 38.0, 1.0);
        assert!(
            fin.copy_btn
                .contains(fin.copy_btn.center_x(), fin.copy_btn.center_y())
        );
        assert!(fin.label_rect.right < fin.copy_btn.left);

        // Finished toast auto-dismisses at 2.5s, pausing while hovered.
        let mut timer = FinishedToastTimer::default();
        timer.start();
        assert!(!timer.tick(1_500, false));
        assert_eq!(timer.remaining_ms, 1_000);
        // Hover pauses countdown completely.
        assert!(!timer.tick(5_000, true));
        assert_eq!(timer.remaining_ms, 1_000);
        // Resumes once unhovered.
        timer.mark_copied();
        assert!(timer.copied_feedback);
        assert!(!timer.tick(600, false));
        assert!(timer.tick(500, false));
        assert!(!timer.active);
    }
}
