//! Firmware performance modes exposed by the vendor ACPI-WMI interface.

use serde::{Deserialize, Serialize};

/// The three firmware modes. Custom tuning is a host-side profile built on top
/// of these (see the custom panel in the desktop UI).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemMode {
    Balance,
    Performance,
    Quiet,
}

impl SystemMode {
    /// Decodes the vendor `SystemPerMode` byte.
    pub fn from_raw(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(Self::Balance),
            1 => Some(Self::Performance),
            2 => Some(Self::Quiet),
            _ => None,
        }
    }

    /// Encodes the mode for the vendor `SystemPerMode` method.
    pub fn raw(self) -> u8 {
        match self {
            Self::Balance => 0,
            Self::Performance => 1,
            Self::Quiet => 2,
        }
    }

    /// Bilingual label used in logs and CLI output.
    pub fn label(self) -> &'static str {
        match self {
            Self::Performance => "狂飙模式",
            Self::Balance => "游戏模式",
            Self::Quiet => "办公模式",
        }
    }
}
