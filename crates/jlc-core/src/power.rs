//! AC / battery status through the Win32 power API.

use serde::{Deserialize, Serialize};

/// Whether the machine is running from the wall adapter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PowerSource {
    Ac,
    Battery,
    Unknown,
}

impl PowerSource {
    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Ac => "交流电源",
            Self::Battery => "电池供电",
            Self::Unknown => "未知电源",
        }
    }
}

/// Battery percentage and AC state reported by `GetSystemPowerStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PowerStatus {
    pub source: PowerSource,
    pub battery_percent: Option<u8>,
    pub charging: bool,
}

impl Default for PowerStatus {
    fn default() -> Self {
        Self {
            source: PowerSource::Unknown,
            battery_percent: None,
            charging: false,
        }
    }
}

/// Reads AC state and battery level. Never fails: unsupported or error states
/// are reported as `PowerSource::Unknown`.
pub fn power_status() -> PowerStatus {
    #[cfg(windows)]
    {
        use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

        let mut raw = SYSTEM_POWER_STATUS::default();
        // SAFETY: `raw` is a valid, writable SYSTEM_POWER_STATUS for the call.
        if unsafe { GetSystemPowerStatus(&mut raw) }.is_ok() {
            let source = match raw.ACLineStatus {
                1 => PowerSource::Ac,
                0 => PowerSource::Battery,
                _ => PowerSource::Unknown,
            };
            let battery_percent = if raw.BatteryLifePercent <= 100 {
                Some(raw.BatteryLifePercent)
            } else {
                None
            };
            return PowerStatus {
                source,
                battery_percent,
                charging: raw.BatteryFlag & 0x08 != 0,
            };
        }
    }
    PowerStatus::default()
}
