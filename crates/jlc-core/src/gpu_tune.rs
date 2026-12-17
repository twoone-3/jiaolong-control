//! NVIDIA GPU clock range control through `nvidia-smi` (`-lgc` / `-rgc`).
//!
//! Mirrors the original control center: a maximum clock limit (`-lgc 0,max`)
//! and a hard clock lock (`-lgc lock,lock`). The lock wins when both are set.

use std::process::Command;

pub const GPU_CLOCK_MIN_MHZ: u16 = 400;
pub const GPU_CLOCK_MAX_MHZ: u16 = 2450;
pub const GPU_CLOCK_STEP_MHZ: u16 = 50;
pub const GPU_CLOCK_DEFAULT_LIMIT_MHZ: u16 = 2000;
pub const GPU_CLOCK_DEFAULT_LOCK_MHZ: u16 = 2300;

/// Allowed range for a GPU clock limit / lock, matching the old control center.
pub const GPU_CLOCK_READBACK_TOLERANCE_MHZ: u16 = 20;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GpuTuneError {
    #[error("未找到 nvidia-smi（请确认已安装 NVIDIA 显卡驱动）")]
    MissingTool,
    #[error("需要管理员权限才能修改显卡频率")]
    PermissionDenied,
    #[error("显卡频率设置失败：{0}")]
    CommandFailed(String),
    #[error("显卡频率超出允许范围：{value} MHz（允许 {min}–{max} MHz）")]
    OutOfRange { value: u16, min: u16, max: u16 },
    #[error("显卡频率读回校验失败：目标 {target} MHz，实际 {actual} MHz")]
    ReadbackMismatch { target: u16, actual: u16 },
}

/// Validates a GPU clock value (400–2450 MHz, same bounds as the old app).
pub fn validate_clock(value: u16) -> Result<(), GpuTuneError> {
    if (GPU_CLOCK_MIN_MHZ..=GPU_CLOCK_MAX_MHZ).contains(&value) {
        Ok(())
    } else {
        Err(GpuTuneError::OutOfRange {
            value,
            min: GPU_CLOCK_MIN_MHZ,
            max: GPU_CLOCK_MAX_MHZ,
        })
    }
}

/// Builds the `nvidia-smi` arguments for the combined lock/limit state.
/// Lock takes priority over the maximum limit, matching the old behavior.
pub fn clock_range_args(limit_mhz: Option<u16>, lock_mhz: Option<u16>) -> Vec<String> {
    if let Some(lock) = lock_mhz {
        vec!["-lgc".to_string(), format!("{lock},{lock}")]
    } else if let Some(limit) = limit_mhz {
        vec!["-lgc".to_string(), format!("0,{limit}")]
    } else {
        vec!["-rgc".to_string()]
    }
}

/// Live graphics clock reported by `nvidia-smi`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LiveGpuClock {
    pub current_mhz: u16,
    pub max_mhz: u16,
}

/// Applies the GPU clock range. `lock_mhz` wins over `limit_mhz`; with both
/// `None` the driver default is restored with `nvidia-smi -rgc`.
///
/// A lock is read back from `nvidia-smi --query-gpu=clocks.gr` (the locked
/// minimum must show up as the current clock); a max-only limit can only be
/// verified by the command's exit status.
pub fn apply_gpu_clock_range(
    limit_mhz: Option<u16>,
    lock_mhz: Option<u16>,
) -> Result<(), GpuTuneError> {
    if let Some(value) = limit_mhz {
        validate_clock(value)?;
    }
    if let Some(value) = lock_mhz {
        validate_clock(value)?;
    }
    let args = clock_range_args(limit_mhz, lock_mhz);
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    run_nvidia_smi(&arg_refs)?;

    if let Some(lock) = lock_mhz {
        let mut actual = None;
        for attempt in 0..5 {
            if attempt > 0 {
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            if let Ok(live) = query_live_clock() {
                actual = Some(live.current_mhz);
                if live.current_mhz.abs_diff(lock) <= GPU_CLOCK_READBACK_TOLERANCE_MHZ {
                    return Ok(());
                }
            }
        }
        if let Some(actual) = actual {
            return Err(GpuTuneError::ReadbackMismatch {
                target: lock,
                actual,
            });
        }
    }
    Ok(())
}

/// Queries the live graphics clock and the hardware maximum clock.
pub fn query_live_clock() -> Result<LiveGpuClock, GpuTuneError> {
    let output = run_nvidia_smi(&[
        "--query-gpu=clocks.gr,clocks.max.gr",
        "--format=csv,noheader,nounits",
    ])?;
    let line = output
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .ok_or_else(|| GpuTuneError::CommandFailed("nvidia-smi 没有返回显卡频率".into()))?;
    let mut parts = line.split(',');
    let current = parts
        .next()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .ok_or_else(|| GpuTuneError::CommandFailed(format!("无法解析显卡频率：{line}")))?;
    let max = parts
        .next()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .unwrap_or(current);
    Ok(LiveGpuClock {
        current_mhz: current.max(0.0).round() as u16,
        max_mhz: max.max(0.0).round() as u16,
    })
}

fn run_nvidia_smi(args: &[&str]) -> Result<String, GpuTuneError> {
    let mut command = Command::new("nvidia-smi");
    command.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().map_err(|err| {
        if err.kind() == std::io::ErrorKind::NotFound {
            GpuTuneError::MissingTool
        } else {
            GpuTuneError::CommandFailed(err.to_string())
        }
    })?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let message = if !stderr.is_empty() {
        stderr
    } else if !stdout.is_empty() {
        stdout
    } else {
        format!("nvidia-smi 退出码 {:?}", output.status.code())
    };
    let lower = message.to_ascii_lowercase();
    if lower.contains("permission") || lower.contains("admin") {
        return Err(GpuTuneError::PermissionDenied);
    }
    Err(GpuTuneError::CommandFailed(message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_range_args_prefer_lock_over_limit() {
        assert_eq!(clock_range_args(None, None), vec!["-rgc"]);
        assert_eq!(clock_range_args(Some(2000), None), vec!["-lgc", "0,2000"]);
        assert_eq!(
            clock_range_args(Some(1800), Some(1500)),
            vec!["-lgc", "1500,1500"]
        );
        assert_eq!(
            clock_range_args(None, Some(2300)),
            vec!["-lgc", "2300,2300"]
        );
    }

    #[test]
    fn clock_validation_matches_old_bounds() {
        assert!(validate_clock(400).is_ok());
        assert!(validate_clock(2450).is_ok());
        assert!(matches!(
            validate_clock(399),
            Err(GpuTuneError::OutOfRange { .. })
        ));
        assert!(matches!(
            validate_clock(2500),
            Err(GpuTuneError::OutOfRange { .. })
        ));
    }
}
