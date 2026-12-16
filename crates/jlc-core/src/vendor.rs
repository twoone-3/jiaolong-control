//! Vendor ACPI-WMI interface (`MICommonInterface` / `MiInterface`).
//!
//! These methods are implemented by the laptop firmware (ACPI `PNP0C14`
//! `MIFS_0`) and are the same data path the original WPF control center uses.
//! Only the protocol shape lives here; no vendor binaries are bundled.

use serde::{Deserialize, Serialize};
use wmi::{Variant, WMIConnection};

use crate::mode::SystemMode;

const METHOD_GET: u8 = 250;
const METHOD_SET: u8 = 251;

/// ACPI-WMI instance path of the vendor interface.
const INSTANCE_PATH: &str = r#"MICommonInterface.InstanceName='ACPI\PNP0C14\MIFS_0'"#;

/// Method numbers from the vendor `MiInterface` protocol.
mod method {
    pub const SYSTEM_PER_MODE: u8 = 8;
    pub const FAN_SPEEDS: u8 = 13;
    pub const SYSTEM_AC_TYPE: u8 = 19;
    pub const MAX_FAN_SPEED_SWITCH: u8 = 20;
    pub const MAX_FAN_SPEED: u8 = 21;
    pub const CPU_THERMOMETER: u8 = 22;
    pub const CPU_POWER: u8 = 23;
}

/// Sub-commands of the `CPUPower` method (payload byte 4).
mod cpu_power {
    pub const CLOSE_CUSTOM: u8 = 0;
    pub const OPEN_CUSTOM: u8 = 1;
    pub const SET_SPL: u8 = 2;
    pub const SET_SPPT: u8 = 3;
    pub const SET_TEMP_WALL: u8 = 4;
}

/// Which physical DC jack / USB-C path is supplying power.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AcType {
    TypeC,
    CircularJack,
}

impl AcType {
    pub fn from_raw(raw: u8) -> Option<Self> {
        match raw {
            1 => Some(Self::TypeC),
            2 => Some(Self::CircularJack),
            _ => None,
        }
    }

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::TypeC => "USB-C 供电",
            Self::CircularJack => "圆口适配器",
        }
    }
}

/// Errors while talking to the vendor WMI instance.
#[derive(Debug, thiserror::Error)]
pub enum VendorError {
    #[error("WMI error: {0}")]
    Wmi(String),
    #[error("vendor protocol error: {0}")]
    Protocol(String),
    #[error("WMI method `{0}` is missing")]
    MissingMethod(&'static str),
}

fn wmi_err(err: impl std::fmt::Display) -> VendorError {
    VendorError::Wmi(err.to_string())
}

/// A read-mostly snapshot of the vendor interface.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct VendorInfo {
    /// True when the ACPI-WMI instance answered at least once.
    pub available: bool,
    pub mode: Option<SystemMode>,
    pub max_fan_level: Option<u8>,
    pub cpu_fan_rpm: Option<u16>,
    pub gpu_fan_rpm: Option<u16>,
    /// CPU temperature in °C reported by the vendor ACPI-WMI thermometer.
    pub cpu_temp_c: Option<u8>,
    pub ac_type: Option<AcType>,
    /// Firmware custom-power state (`CPUPower` Get): `true` while the custom
    /// temp-wall / SPL / SPPT profile is active.
    pub custom_mode: Option<bool>,
    pub error: Option<String>,
}

/// Connection to `ROOT\WMI`, bound to the thread that created it.
pub struct VendorWmi {
    connection: WMIConnection,
    in_signature: wmi::IWbemClassWrapper,
}

impl std::fmt::Debug for VendorWmi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VendorWmi").finish_non_exhaustive()
    }
}

impl VendorWmi {
    /// Connects to the WMI namespace and resolves the `MiInterface` input
    /// signature once. The connection is not `Send`; create it on the worker
    /// thread that will poll it.
    pub fn connect() -> Result<Self, VendorError> {
        let connection = WMIConnection::with_namespace_path("ROOT\\WMI").map_err(wmi_err)?;
        let class = connection
            .get_object("MICommonInterface")
            .map_err(wmi_err)?;
        let method = class
            .get_method("MiInterface")
            .map_err(wmi_err)?
            .ok_or(VendorError::MissingMethod("MiInterface"))?;
        let in_signature = method.spawn_instance().map_err(wmi_err)?;
        Ok(Self {
            connection,
            in_signature,
        })
    }

    /// Sends a 32-byte request packet and returns the raw response packet.
    fn exchange(&self, set: bool, method: u8, payload: &[u8]) -> Result<[u8; 32], VendorError> {
        let mut input = [0u8; 32];
        input[1] = if set { METHOD_SET } else { METHOD_GET };
        input[3] = method;
        let count = payload.len().min(28);
        input[4..4 + count].copy_from_slice(&payload[..count]);

        self.in_signature
            .put_property("InData", input.to_vec())
            .map_err(wmi_err)?;
        let output = self
            .connection
            .exec_method(INSTANCE_PATH, "MiInterface", Some(&self.in_signature))
            .map_err(wmi_err)?
            .ok_or_else(|| VendorError::Protocol("MiInterface returned no OutData".into()))?;

        let value: Variant = output.get_property("OutData").map_err(wmi_err)?;
        let bytes: Vec<u8> = value
            .try_into()
            .map_err(|_| VendorError::Protocol("OutData is not a byte array".into()))?;
        let mut response = [0u8; 32];
        let count = bytes.len().min(32);
        response[..count].copy_from_slice(&bytes[..count]);
        Ok(response)
    }

    /// Reads the four firmware/status values in one pass. Individual method
    /// failures make that field `None` instead of failing the whole snapshot.
    pub fn read_info(&self) -> VendorInfo {
        let mut info = VendorInfo::default();
        let mut errors = Vec::new();

        match self.exchange(false, method::SYSTEM_PER_MODE, &[]) {
            Ok(r) => {
                info.mode = SystemMode::from_raw(r[4]);
                info.available = true;
            }
            Err(e) => errors.push(e.to_string()),
        }

        match self.exchange(false, method::MAX_FAN_SPEED, &[]) {
            Ok(r) => {
                info.max_fan_level = (r[4] != u8::MAX).then_some(r[4]);
                info.available = true;
            }
            Err(e) => errors.push(e.to_string()),
        }

        match self.exchange(false, method::FAN_SPEEDS, &[]) {
            Ok(r) => {
                let cpu = u16::from_le_bytes([r[4], r[5]]);
                let gpu = u16::from_le_bytes([r[6], r[7]]);
                info.cpu_fan_rpm = (cpu != u16::MAX).then_some(cpu);
                info.gpu_fan_rpm = (gpu != u16::MAX).then_some(gpu);
                info.available = true;
            }
            Err(e) => errors.push(e.to_string()),
        }

        match self.exchange(false, method::SYSTEM_AC_TYPE, &[]) {
            Ok(r) => {
                info.ac_type = AcType::from_raw(r[4]);
                info.available = true;
            }
            Err(e) => errors.push(e.to_string()),
        }

        match self.exchange(false, method::CPU_THERMOMETER, &[]) {
            Ok(r) => {
                info.cpu_temp_c = (1..=125).contains(&r[4]).then_some(r[4]);
                info.available = true;
            }
            Err(e) => errors.push(e.to_string()),
        }

        match self.exchange(false, method::CPU_POWER, &[]) {
            Ok(r) => {
                info.custom_mode = match r[4] {
                    0 => Some(false),
                    1 => Some(true),
                    _ => None,
                };
                info.available = true;
            }
            Err(e) => errors.push(e.to_string()),
        }

        if !errors.is_empty() {
            errors.sort();
            errors.dedup();
            info.error = Some(errors.join("; "));
        }
        info
    }

    /// Writes the firmware performance mode.
    pub fn set_system_mode(&self, mode: SystemMode) -> Result<(), VendorError> {
        self.exchange(true, method::SYSTEM_PER_MODE, &[mode.raw()])?;
        Ok(())
    }

    /// Writes the maximum fan duty level.
    pub fn set_max_fan_level(&self, level: u8) -> Result<(), VendorError> {
        self.exchange(true, method::MAX_FAN_SPEED, &[level])?;
        Ok(())
    }

    /// Enables or disables manual maximum-fan control.
    pub fn set_max_fan_switch(&self, enabled: bool) -> Result<(), VendorError> {
        self.exchange(true, method::MAX_FAN_SPEED_SWITCH, &[u8::from(enabled)])?;
        Ok(())
    }

    /// Opens or closes the firmware custom-power profile (`CPUPower` state).
    pub fn set_custom_state(&self, active: bool) -> Result<(), VendorError> {
        let state = if active {
            cpu_power::OPEN_CUSTOM
        } else {
            cpu_power::CLOSE_CUSTOM
        };
        self.exchange(true, method::CPU_POWER, &[state])?;
        Ok(())
    }

    /// Writes the CPU temperature wall (44–100 °C).
    pub fn set_cpu_temp_wall(&self, value: u8) -> Result<(), VendorError> {
        self.exchange(true, method::CPU_POWER, &[cpu_power::SET_TEMP_WALL, value])?;
        Ok(())
    }

    /// Writes the long-term package power limit (SPL, watts).
    pub fn set_spl(&self, value: u8) -> Result<(), VendorError> {
        self.exchange(true, method::CPU_POWER, &[cpu_power::SET_SPL, value])?;
        Ok(())
    }

    /// Writes the short-term package power limit (SPPT, watts).
    pub fn set_sppt(&self, value: u8) -> Result<(), VendorError> {
        self.exchange(true, method::CPU_POWER, &[cpu_power::SET_SPPT, value])?;
        Ok(())
    }
}
