//! CPU frequency cap, turbo boost switch and Windows power mode overlay.
//!
//! CPU limits are written to the active Windows power scheme (processor
//! performance settings, both AC and DC) through the PowrProf API, matching
//! the original control center's `powercfg` calls without shell spawning.
//! Power mode uses the Windows 11 overlay schemes via `powercfg`.

use serde::{Deserialize, Serialize};

pub const CPU_FREQ_MIN_MHZ: u16 = 1500;
pub const CPU_FREQ_MAX_MHZ: u16 = 5400;
pub const CPU_FREQ_STEP_MHZ: u16 = 50;
pub const CPU_FREQ_DEFAULT_MHZ: u16 = 3000;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CpuTuneError {
    #[error("无法访问 Windows 电源方案（错误码 {0}）")]
    PowerApi(u32),
    #[error("CPU 频率超出允许范围：{value} MHz（允许 {min}–{max} MHz）")]
    OutOfRange { value: u16, min: u16, max: u16 },
    #[error("写入电源方案后读回校验失败：目标 {target}，实际 {actual}")]
    ReadbackMismatch { target: u32, actual: u32 },
    #[error("切换 Windows 电源模式失败：{0}")]
    PowerMode(String),
}

/// Validates a CPU maximum frequency (1500–5400 MHz, same bounds as the old app).
pub fn validate_cpu_frequency(value: u16) -> Result<(), CpuTuneError> {
    if (CPU_FREQ_MIN_MHZ..=CPU_FREQ_MAX_MHZ).contains(&value) {
        Ok(())
    } else {
        Err(CpuTuneError::OutOfRange {
            value,
            min: CPU_FREQ_MIN_MHZ,
            max: CPU_FREQ_MAX_MHZ,
        })
    }
}

/// Windows 11 power mode overlay (shown as "电源模式" in Windows Settings).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WindowsPowerMode {
    Efficiency,
    #[default]
    Balanced,
    Performance,
}

impl WindowsPowerMode {
    pub const ALL: [Self; 3] = [Self::Efficiency, Self::Balanced, Self::Performance];

    pub fn label_zh(self) -> &'static str {
        match self {
            Self::Efficiency => "最佳能效",
            Self::Balanced => "平衡",
            Self::Performance => "最佳性能",
        }
    }

    /// Alias accepted by `powercfg /overlaysetactive`.
    pub fn overlay_alias(self) -> &'static str {
        match self {
            Self::Efficiency => "OVERLAY_SCHEME_MIN",
            Self::Balanced => "overlay_scheme_none",
            Self::Performance => "OVERLAY_SCHEME_MAX",
        }
    }

    /// Overlay GUID as stored in the registry.
    pub fn overlay_guid(self) -> &'static str {
        match self {
            Self::Efficiency => "961cc777-2547-4f9d-8174-7d86181b8a7a",
            Self::Balanced => "00000000-0000-0000-0000-000000000000",
            Self::Performance => "ded574b5-45a0-4f42-8737-46345c09c238",
        }
    }

    pub fn from_overlay_guid(text: &str) -> Option<Self> {
        let lower = text.to_ascii_lowercase();
        Self::ALL
            .into_iter()
            .find(|mode| lower.contains(mode.overlay_guid()))
    }
}

#[cfg(windows)]
mod win {
    use super::*;
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::System::Power::{
        PowerGetActiveScheme, PowerReadACValueIndex, PowerReadDCValueIndex, PowerSetActiveScheme,
        PowerWriteACValueIndex, PowerWriteDCValueIndex,
    };
    use windows::core::GUID;

    // GUIDs from the Windows processor power subgroup.
    const SUB_PROCESSOR: GUID = GUID::from_u128(0x5453_3251_82be_4824_96c1_47b6_0b74_0d00);
    const PROC_FREQ_MAX: GUID = GUID::from_u128(0x75b0_ae3f_bce0_45a7_8c89_c961_1c25_e100);
    const PERF_BOOST_MODE: GUID = GUID::from_u128(0xbe33_7238_0d82_4146_a960_4f37_49d4_70c7);

    fn active_scheme() -> Result<GUID, CpuTuneError> {
        let mut ptr: *mut GUID = std::ptr::null_mut();
        // SAFETY: `ptr` is a valid out-pointer; the returned buffer is freed below.
        let rc = unsafe { PowerGetActiveScheme(None, &mut ptr) };
        if rc.0 != 0 || ptr.is_null() {
            return Err(CpuTuneError::PowerApi(rc.0));
        }
        // SAFETY: PowrProf allocated this GUID with LocalAlloc.
        let guid = unsafe { *ptr };
        // SAFETY: the pointer came from PowerGetActiveScheme and is no longer used.
        unsafe {
            LocalFree(Some(HLOCAL(ptr.cast())));
        }
        Ok(guid)
    }

    fn read_index(guid: &GUID, setting: &GUID) -> Result<(u32, u32), CpuTuneError> {
        let mut ac = 0u32;
        let mut dc = 0u32;
        // SAFETY: all pointers are valid for the duration of the calls.
        let rc_ac = unsafe {
            PowerReadACValueIndex(
                None,
                Some(guid),
                Some(&SUB_PROCESSOR),
                Some(setting),
                &mut ac,
            )
        };
        // SAFETY: same as above.
        let rc_dc = unsafe {
            PowerReadDCValueIndex(
                None,
                Some(guid),
                Some(&SUB_PROCESSOR),
                Some(setting),
                &mut dc,
            )
        };
        if rc_ac.0 != 0 {
            return Err(CpuTuneError::PowerApi(rc_ac.0));
        }
        if rc_dc != 0 {
            return Err(CpuTuneError::PowerApi(rc_dc));
        }
        Ok((ac, dc))
    }

    fn write_index(guid: &GUID, setting: &GUID, value: u32) -> Result<(), CpuTuneError> {
        // SAFETY: the GUID pointers are valid stack addresses.
        let rc_ac = unsafe {
            PowerWriteACValueIndex(None, guid, Some(&SUB_PROCESSOR), Some(setting), value)
        };
        if rc_ac.0 != 0 {
            return Err(CpuTuneError::PowerApi(rc_ac.0));
        }
        // SAFETY: the GUID pointers are valid stack addresses.
        let rc_dc = unsafe {
            PowerWriteDCValueIndex(None, guid, Some(&SUB_PROCESSOR), Some(setting), value)
        };
        if rc_dc != 0 {
            return Err(CpuTuneError::PowerApi(rc_dc));
        }
        // SAFETY: `guid` was returned by the power API.
        let rc = unsafe { PowerSetActiveScheme(None, Some(guid)) };
        if rc.0 != 0 {
            return Err(CpuTuneError::PowerApi(rc.0));
        }
        Ok(())
    }

    fn write_and_verify(setting: &GUID, value: u32) -> Result<(), CpuTuneError> {
        let guid = active_scheme()?;
        write_index(&guid, setting, value)?;
        let (ac, dc) = read_index(&guid, setting)?;
        if ac != value || dc != value {
            return Err(CpuTuneError::ReadbackMismatch {
                target: value,
                actual: if dc != value { dc } else { ac },
            });
        }
        Ok(())
    }

    pub fn set_max_frequency(mhz: Option<u16>) -> Result<(), CpuTuneError> {
        if let Some(value) = mhz {
            validate_cpu_frequency(value)?;
        }
        // 0 means "no maximum" in the Windows processor power setting.
        write_and_verify(&PROC_FREQ_MAX, mhz.map(u32::from).unwrap_or(0))
    }

    pub fn read_max_frequency() -> Result<Option<u16>, CpuTuneError> {
        let guid = active_scheme()?;
        let (_, dc) = read_index(&guid, &PROC_FREQ_MAX)?;
        Ok((dc != 0).then_some(dc.min(u32::from(u16::MAX)) as u16))
    }

    /// 0 disables turbo boost; 2 restores the default "aggressive" boost mode.
    pub fn set_turbo_disabled(disabled: bool) -> Result<(), CpuTuneError> {
        write_and_verify(&PERF_BOOST_MODE, if disabled { 0 } else { 2 })
    }

    pub fn read_turbo_disabled() -> Result<bool, CpuTuneError> {
        let guid = active_scheme()?;
        let (_, dc) = read_index(&guid, &PERF_BOOST_MODE)?;
        Ok(dc == 0)
    }
}

#[cfg(not(windows))]
mod win {
    use super::*;
    pub fn set_max_frequency(_mhz: Option<u16>) -> Result<(), CpuTuneError> {
        Err(CpuTuneError::PowerApi(0))
    }
    pub fn read_max_frequency() -> Result<Option<u16>, CpuTuneError> {
        Ok(None)
    }
    pub fn set_turbo_disabled(_disabled: bool) -> Result<(), CpuTuneError> {
        Err(CpuTuneError::PowerApi(0))
    }
    pub fn read_turbo_disabled() -> Result<bool, CpuTuneError> {
        Ok(false)
    }
}

/// Caps the CPU maximum frequency on the active power scheme (AC + DC).
/// `None` removes the cap (writes 0 = unlimited).
pub fn set_max_frequency(mhz: Option<u16>) -> Result<(), CpuTuneError> {
    win::set_max_frequency(mhz)
}

/// Reads the current CPU maximum frequency cap (`None` means unlimited).
pub fn read_max_frequency() -> Result<Option<u16>, CpuTuneError> {
    win::read_max_frequency()
}

/// Disables or restores Intel/AMD turbo boost via the processor boost mode setting.
pub fn set_turbo_disabled(disabled: bool) -> Result<(), CpuTuneError> {
    win::set_turbo_disabled(disabled)
}

pub fn read_turbo_disabled() -> Result<bool, CpuTuneError> {
    win::read_turbo_disabled()
}

fn hidden_command(program: &str) -> std::process::Command {
    let mut command = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

/// Reads the current Windows power mode overlay from the registry.
pub fn read_windows_power_mode() -> Option<WindowsPowerMode> {
    let output = hidden_command("reg")
        .args([
            "query",
            r"HKLM\SYSTEM\CurrentControlSet\Control\Power\User\PowerSchemes",
            "/v",
            "ActiveOverlayAcPowerScheme",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return Some(WindowsPowerMode::Balanced);
    }
    let text = String::from_utf8_lossy(&output.stdout);
    Some(WindowsPowerMode::from_overlay_guid(&text).unwrap_or(WindowsPowerMode::Balanced))
}

/// Switches the active Windows power mode overlay and verifies the registry value.
pub fn set_windows_power_mode(mode: WindowsPowerMode) -> Result<(), CpuTuneError> {
    let output = hidden_command("powercfg")
        .args(["/overlaysetactive", mode.overlay_alias()])
        .output()
        .map_err(|err| CpuTuneError::PowerMode(err.to_string()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let message = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("powercfg 退出码 {:?}", output.status.code())
        };
        return Err(CpuTuneError::PowerMode(message));
    }
    for attempt in 0..5 {
        if attempt > 0 {
            std::thread::sleep(std::time::Duration::from_millis(80));
        }
        if read_windows_power_mode() == Some(mode) {
            return Ok(());
        }
    }
    Err(CpuTuneError::PowerMode(format!(
        "读回电源模式失败（目标：{}）",
        mode.label_zh()
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cpu_frequency_validation_matches_old_bounds() {
        assert!(validate_cpu_frequency(1500).is_ok());
        assert!(validate_cpu_frequency(5400).is_ok());
        assert!(matches!(
            validate_cpu_frequency(1499),
            Err(CpuTuneError::OutOfRange { .. })
        ));
        assert!(matches!(
            validate_cpu_frequency(5401),
            Err(CpuTuneError::OutOfRange { .. })
        ));
    }

    #[test]
    fn power_mode_guids_round_trip() {
        for mode in WindowsPowerMode::ALL {
            assert_eq!(
                WindowsPowerMode::from_overlay_guid(mode.overlay_guid()),
                Some(mode)
            );
        }
        assert_eq!(
            WindowsPowerMode::from_overlay_guid(
                "ActiveOverlayAcPowerScheme    REG_SZ    ded574b5-45a0-4f42-8737-46345c09c238"
            ),
            Some(WindowsPowerMode::Performance)
        );
        assert_eq!(WindowsPowerMode::from_overlay_guid("nonsense"), None);
    }
}
