//! Native OS HUD Pill contract (Direct2D layered window on Windows,
//! non-activating NSPanel + CoreAnimation/Metal NSView on macOS).
//!
//! Strictly minimal: displays recording/hands-free waveform, processing indicator,
//! or brief error/elevated-window hint. Zero WebView rendering, zero focus stealing.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use serde::{Deserialize, Serialize};
use specta::Type;

pub const WAVEFORM_BARS: usize = 16;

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
