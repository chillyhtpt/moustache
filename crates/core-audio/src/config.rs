use serde::{Deserialize, Serialize};
use specta::Type;

/// Target sample rate for Silero VAD v6.3, Smart-Turn v3.2, Parakeet TDT v3, and CAM++.
pub const TARGET_SAMPLE_RATE: u32 = 16_000;
/// Silero VAD 32 ms window at 16 kHz.
pub const VAD_FRAME_SAMPLES: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_default: bool,
    pub sample_rate: u32,
    pub channels: u16,
}
