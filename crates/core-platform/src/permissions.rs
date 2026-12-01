//! OS permissions inspection & onboarding checklist contract.

use serde::{Deserialize, Serialize};
use specta::Type;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum HostOs {
    Windows,
    MacOs,
    Linux,
}

impl HostOs {
    pub fn current() -> Self {
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PermissionGrant {
    Granted,
    Denied,
    NotRequired,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub struct PermissionOverview {
    pub host_os: HostOs,
    pub microphone: PermissionGrant,
    pub accessibility: PermissionGrant,
    pub input_monitoring: PermissionGrant,
    pub system_audio_capture: PermissionGrant,
}

pub trait PermissionTracker: Send + Sync {
    fn inspect(&self) -> PermissionOverview;
    fn open_system_settings(&self, area: &str) -> Result<(), String>;
}
