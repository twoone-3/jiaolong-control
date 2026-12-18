//! Application orchestration for JiaoLong Control.
//!
//! The sampler owns one background thread. It publishes immutable `Arc<Snapshot>`
//! values; the GPUI view only clones an `Arc` on its refresh tick, mirroring the
//! data-flow style used by Argus. Hardware writes travel as commands to the same
//! worker thread so the non-`Send` WMI connection never leaves it.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jlc_core::vendor::VendorError;
use jlc_core::{
    AcType, GpuClock, HostInfo, PowerSource, SystemMode, SystemSampler, Telemetry, VendorInfo,
    VendorWmi, cpu_tune, gpu_tune, power,
};
use jlc_view_logic::fan_level_rpm;
use serde::{Deserialize, Serialize};

pub use jlc_core::autostart::{
    AUTOSTART_TASK, AutostartState, SILENT_ARG, query_autostart, set_autostart_enabled,
    set_autostart_silent,
};
pub use jlc_core::cpu_tune::{
    CPU_FREQ_DEFAULT_MHZ, CPU_FREQ_MAX_MHZ, CPU_FREQ_MIN_MHZ, CPU_FREQ_STEP_MHZ, WindowsPowerMode,
};
pub use jlc_core::gpu_tune::{
    GPU_CLOCK_DEFAULT_LIMIT_MHZ, GPU_CLOCK_DEFAULT_LOCK_MHZ, GPU_CLOCK_MAX_MHZ, GPU_CLOCK_MIN_MHZ,
    GPU_CLOCK_STEP_MHZ,
};
pub use jlc_core::{query_live_clock, read_windows_power_mode};

/// Safe defaults and ranges for the custom power profile (R7 7745HX target).
pub const TEMP_WALL_MIN: u8 = 44;
pub const TEMP_WALL_MAX: u8 = 100;
pub const SPPT_MIN: u8 = 105;
pub const SPPT_MAX: u8 = 120;
pub const GPU_CLOCK_MIN: u16 = 0;
pub const GPU_CLOCK_MAX: u16 = 200;
pub const GPU_CLOCK_DEFAULT: u16 = 100;

/// Raw values of the firmware custom-power profile.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CustomValues {
    /// CPU temperature wall in °C (44–100).
    pub temp_wall: u8,
    /// Long-term package power limit SPL in watts (R7: 75–85, R9: 95–105).
    pub spl: u8,
    /// Short-term package power limit SPPT in watts (105–120).
    pub sppt: u8,
    /// GPU core clock offset in MHz (0–200, 100 = stock).
    pub gpu_core_clock: u16,
}

impl Default for CustomValues {
    fn default() -> Self {
        Self {
            temp_wall: 89,
            spl: 82,
            sppt: 105,
            gpu_core_clock: GPU_CLOCK_DEFAULT,
        }
    }
}

/// SPL range depends on the Ryzen class: R7 models use 75–85 W, R9 95–105 W.
pub fn spl_range(cpu_brand: &str) -> (u8, u8) {
    if cpu_brand.contains(" 9 ") {
        (95, 105)
    } else {
        (75, 85)
    }
}

/// An immutable point-in-time view of everything the dashboard shows.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub host: HostInfo,
    pub telemetry: Telemetry,
    pub vendor: VendorInfo,
    /// True when `KaronOC.dll` was found and loaded for the GPU clock offset.
    #[serde(default)]
    pub gpu_clock_available: bool,
    pub sampled_at_unix_ms: u64,
}

impl Snapshot {
    pub fn is_loading(&self) -> bool {
        self.sampled_at_unix_ms == 0
    }

    pub fn is_vendor_available(&self) -> bool {
        self.vendor.available
    }

    /// True while the firmware reports the custom power profile as active.
    pub fn is_custom_active(&self) -> bool {
        self.vendor.custom_mode == Some(true)
    }
}

/// Errors returned by hardware control commands.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ControlError {
    #[error("厂商 ACPI-WMI 接口不可用，请以管理员身份运行程序")]
    VendorUnavailable,
    #[error("当前为电池供电，请连接电源适配器后再切换性能模式")]
    BatteryOnly,
    #[error("无法确认电源状态，请连接电源适配器后再试")]
    PowerUnknown,
    #[error("当前为 USB-C 供电，暂不支持切换性能模式")]
    TypeCPower,
    #[error("参数超出允许范围：{0}")]
    InvalidParameter(String),
    #[error("当前固件模式未知，无法校验风扇上限")]
    CurrentModeUnknown,
    #[error("显卡核心时钟不可用：{0}")]
    GpuClock(String),
    #[error("固件未接受设置：{0}")]
    Rejected(String),
    #[error("固件响应超时，请重试")]
    Timeout,
    #[error("控制线程不可用")]
    WorkerGone,
    #[error("{0}")]
    Tune(String),
}

/// Pure safety gate for firmware mode changes. Mirrors the original control
/// center rules: only on AC power, and never while powered through USB-C.
fn validate_mode_change(
    vendor_available: bool,
    source: PowerSource,
    ac_type: Option<AcType>,
) -> Result<(), ControlError> {
    if !vendor_available {
        return Err(ControlError::VendorUnavailable);
    }
    match source {
        PowerSource::Ac => {}
        PowerSource::Battery => return Err(ControlError::BatteryOnly),
        PowerSource::Unknown => return Err(ControlError::PowerUnknown),
    }
    if ac_type == Some(AcType::TypeC) {
        return Err(ControlError::TypeCPower);
    }
    Ok(())
}

/// Pure validation for the custom profile values.
/// Allowed fan-limit range for the current firmware mode.
fn fan_range_for(mode: Option<SystemMode>, custom: bool) -> Option<(u8, u8)> {
    if custom {
        return Some((50, 58));
    }
    match mode {
        Some(SystemMode::Performance) => Some((50, 58)),
        Some(SystemMode::Balance) => Some((35, 50)),
        Some(SystemMode::Quiet) => Some((22, 35)),
        None => None,
    }
}

/// Pure safety gate for fan-limit writes.
fn validate_fan_change(
    vendor_available: bool,
    source: PowerSource,
    ac_type: Option<AcType>,
    mode: Option<SystemMode>,
    custom: bool,
    level: u8,
) -> Result<(), ControlError> {
    if !vendor_available {
        return Err(ControlError::VendorUnavailable);
    }
    match source {
        PowerSource::Ac => {}
        PowerSource::Battery => return Err(ControlError::BatteryOnly),
        PowerSource::Unknown => return Err(ControlError::PowerUnknown),
    }
    if ac_type == Some(AcType::TypeC) {
        return Err(ControlError::TypeCPower);
    }
    let (min, max) = fan_range_for(mode, custom).ok_or(ControlError::CurrentModeUnknown)?;
    if !(min..=max).contains(&level) {
        return Err(ControlError::InvalidParameter(format!(
            "当前模式下风扇转速上限需在 {}–{} RPM 之间（当前 {} RPM）",
            fan_level_rpm(min),
            fan_level_rpm(max),
            fan_level_rpm(level)
        )));
    }
    Ok(())
}

fn validate_custom_values(cpu_brand: &str, values: CustomValues) -> Result<(), ControlError> {
    if !(TEMP_WALL_MIN..=TEMP_WALL_MAX).contains(&values.temp_wall) {
        return Err(ControlError::InvalidParameter(format!(
            "CPU 温度墙需在 {TEMP_WALL_MIN}–{TEMP_WALL_MAX} ℃ 之间（当前 {}）",
            values.temp_wall
        )));
    }
    let (spl_min, spl_max) = spl_range(cpu_brand);
    if !(spl_min..=spl_max).contains(&values.spl) {
        return Err(ControlError::InvalidParameter(format!(
            "长时功耗墙 SPL 需在 {spl_min}–{spl_max} W 之间（当前 {}）",
            values.spl
        )));
    }
    if !(SPPT_MIN..=SPPT_MAX).contains(&values.sppt) {
        return Err(ControlError::InvalidParameter(format!(
            "短时功耗墙 SPPT 需在 {SPPT_MIN}–{SPPT_MAX} W 之间（当前 {}）",
            values.sppt
        )));
    }
    if !(GPU_CLOCK_MIN..=GPU_CLOCK_MAX).contains(&values.gpu_core_clock) {
        return Err(ControlError::InvalidParameter(format!(
            "显卡核心时钟偏移需在 {GPU_CLOCK_MIN}–{GPU_CLOCK_MAX} MHz 之间（当前 {}）",
            values.gpu_core_clock
        )));
    }
    Ok(())
}

fn map_vendor_error(err: VendorError) -> ControlError {
    let text = err.to_string();
    if text.contains("0x80041003") || text.to_ascii_lowercase().contains("access denied") {
        ControlError::VendorUnavailable
    } else {
        ControlError::Rejected(text)
    }
}

fn require_gpu(
    gpu_clock: &Option<GpuClock>,
    values: CustomValues,
) -> Result<Option<&GpuClock>, ControlError> {
    match gpu_clock {
        Some(gpu) => Ok(Some(gpu)),
        // 100 is the stock value; without the DLL it is already in effect.
        None if values.gpu_core_clock == GPU_CLOCK_DEFAULT => Ok(None),
        None => Err(ControlError::GpuClock(
            "未找到 KaronOC.dll，请将其放在程序目录后再调整显卡核心时钟".into(),
        )),
    }
}

fn apply_gpu_clock(gpu: Option<&GpuClock>, offset: u16) -> Result<(), ControlError> {
    if let Some(gpu) = gpu {
        gpu.apply_core_offset(offset)
            .map_err(|err| ControlError::GpuClock(err.to_string()))?;
    }
    Ok(())
}

fn apply_system_mode(
    mode: SystemMode,
    vendor: &Option<VendorWmi>,
    vendor_info: &mut VendorInfo,
    gpu_clock: &Option<GpuClock>,
) -> Result<(), ControlError> {
    let connection = vendor.as_ref().ok_or(ControlError::VendorUnavailable)?;

    // Switching away from custom mode restores the stock GPU clock first.
    if vendor_info.custom_mode == Some(true) {
        leave_custom_internal(vendor, vendor_info, gpu_clock)?;
    }

    validate_mode_change(
        vendor_info.available,
        power::power_status().source,
        vendor_info.ac_type,
    )?;

    connection.set_system_mode(mode).map_err(map_vendor_error)?;

    // Read back instead of trusting the write: the UI must only show a mode
    // that the firmware actually reports.
    let info = connection.read_info();
    let actual = info.mode;
    let custom = info.custom_mode;
    let available = info.available;
    *vendor_info = info;
    if !available {
        return Err(ControlError::VendorUnavailable);
    }
    if actual != Some(mode) {
        return Err(ControlError::Rejected(format!(
            "读回的模式为 {}",
            actual.map(SystemMode::label).unwrap_or("未知")
        )));
    }
    if custom == Some(true) {
        return Err(ControlError::Rejected(
            "固件仍报告自定义模式处于开启状态".into(),
        ));
    }
    Ok(())
}

fn apply_fan_level(
    level: u8,
    vendor: &Option<VendorWmi>,
    vendor_info: &mut VendorInfo,
) -> Result<(), ControlError> {
    let custom = vendor_info.custom_mode == Some(true);
    validate_fan_change(
        vendor_info.available,
        power::power_status().source,
        vendor_info.ac_type,
        vendor_info.mode,
        custom,
        level,
    )?;
    let connection = vendor.as_ref().ok_or(ControlError::VendorUnavailable)?;

    connection
        .set_max_fan_switch(true)
        .map_err(map_vendor_error)?;
    connection
        .set_max_fan_level(level)
        .map_err(map_vendor_error)?;

    let info = connection.read_info();
    let actual = info.max_fan_level;
    let available = info.available;
    *vendor_info = info;
    if !available {
        return Err(ControlError::VendorUnavailable);
    }
    if actual != Some(level) {
        return Err(ControlError::Rejected(format!(
            "读回的风扇转速上限为 {}",
            actual
                .map(|v| format!("{} RPM", fan_level_rpm(v)))
                .unwrap_or_else(|| "未知".to_string())
        )));
    }
    Ok(())
}

fn enter_custom_internal(
    values: CustomValues,
    cpu_brand: &str,
    vendor: &Option<VendorWmi>,
    vendor_info: &mut VendorInfo,
    gpu_clock: &Option<GpuClock>,
) -> Result<(), ControlError> {
    validate_mode_change(
        vendor_info.available,
        power::power_status().source,
        vendor_info.ac_type,
    )?;
    validate_custom_values(cpu_brand, values)?;
    let gpu = require_gpu(gpu_clock, values)?;
    let connection = vendor.as_ref().ok_or(ControlError::VendorUnavailable)?;

    // Apply the GPU clock before touching CPU power, so a missing/failed
    // KaronOC call leaves the firmware profile untouched.
    apply_gpu_clock(gpu, values.gpu_core_clock)?;

    connection
        .set_custom_state(true)
        .map_err(map_vendor_error)?;
    connection
        .set_cpu_temp_wall(values.temp_wall)
        .map_err(map_vendor_error)?;
    connection.set_spl(values.spl).map_err(map_vendor_error)?;
    connection.set_sppt(values.sppt).map_err(map_vendor_error)?;

    let info = connection.read_info();
    let active = info.custom_mode;
    let available = info.available;
    *vendor_info = info;
    if !available {
        return Err(ControlError::VendorUnavailable);
    }
    if active != Some(true) {
        return Err(ControlError::Rejected("固件未报告自定义模式已开启".into()));
    }
    Ok(())
}

fn update_custom_internal(
    values: CustomValues,
    cpu_brand: &str,
    vendor: &Option<VendorWmi>,
    vendor_info: &mut VendorInfo,
    gpu_clock: &Option<GpuClock>,
) -> Result<(), ControlError> {
    validate_mode_change(
        vendor_info.available,
        power::power_status().source,
        vendor_info.ac_type,
    )?;
    validate_custom_values(cpu_brand, values)?;
    let gpu = require_gpu(gpu_clock, values)?;
    let connection = vendor.as_ref().ok_or(ControlError::VendorUnavailable)?;

    apply_gpu_clock(gpu, values.gpu_core_clock)?;
    connection
        .set_cpu_temp_wall(values.temp_wall)
        .map_err(map_vendor_error)?;
    connection.set_spl(values.spl).map_err(map_vendor_error)?;
    connection.set_sppt(values.sppt).map_err(map_vendor_error)?;

    let info = connection.read_info();
    let active = info.custom_mode;
    let available = info.available;
    *vendor_info = info;
    if !available {
        return Err(ControlError::VendorUnavailable);
    }
    if active != Some(true) {
        return Err(ControlError::Rejected(
            "自定义模式已结束，请重新应用".into(),
        ));
    }
    Ok(())
}

fn leave_custom_internal(
    vendor: &Option<VendorWmi>,
    vendor_info: &mut VendorInfo,
    gpu_clock: &Option<GpuClock>,
) -> Result<(), ControlError> {
    let connection = vendor.as_ref().ok_or(ControlError::VendorUnavailable)?;
    let mut first_error: Option<ControlError> = None;

    if let Err(err) = connection.set_custom_state(false) {
        first_error = Some(map_vendor_error(err));
    }
    if let Some(gpu) = gpu_clock
        && let Err(err) = gpu.reset()
        && first_error.is_none()
    {
        first_error = Some(ControlError::GpuClock(err.to_string()));
    }

    let info = connection.read_info();
    let available = info.available;
    let still_active = info.custom_mode == Some(true);
    *vendor_info = info;
    if let Some(err) = first_error {
        return Err(err);
    }
    if !available {
        return Err(ControlError::VendorUnavailable);
    }
    if still_active {
        return Err(ControlError::Rejected(
            "固件仍报告自定义模式处于开启状态".into(),
        ));
    }
    Ok(())
}

enum Command {
    SetSystemMode {
        mode: SystemMode,
        reply: SyncSender<Result<(), ControlError>>,
    },
    EnterCustom {
        values: CustomValues,
        reply: SyncSender<Result<(), ControlError>>,
    },
    UpdateCustom {
        values: CustomValues,
        reply: SyncSender<Result<(), ControlError>>,
    },
    LeaveCustom {
        reply: SyncSender<Result<(), ControlError>>,
    },
    SetFanLevel {
        level: u8,
        reply: SyncSender<Result<(), ControlError>>,
    },
    SetRefreshInterval {
        interval_ms: u64,
        reply: SyncSender<Result<(), ControlError>>,
    },
    SetGpuClock {
        limit_mhz: Option<u16>,
        lock_mhz: Option<u16>,
        reply: SyncSender<Result<(), ControlError>>,
    },
    SetCpuMaxFrequency {
        mhz: Option<u16>,
        reply: SyncSender<Result<(), ControlError>>,
    },
    SetTurboDisabled {
        disabled: bool,
        reply: SyncSender<Result<(), ControlError>>,
    },
    SetWindowsPowerMode {
        mode: WindowsPowerMode,
        reply: SyncSender<Result<(), ControlError>>,
    },
}

/// Background sampler and control worker.
pub struct Sampler {
    latest: Arc<RwLock<Arc<Snapshot>>>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    commands: mpsc::Sender<Command>,
    handle: Option<JoinHandle<()>>,
}

impl Sampler {
    /// Spawns the worker thread. `interval` is clamped to at least 250 ms.
    pub fn start(interval: Duration) -> Self {
        Self::start_internal(interval, None, None, false)
    }

    /// Like [`Sampler::start`], and re-applies saved GPU clock limit/lock
    /// settings once on startup (nvidia-smi clock locks do not survive a reboot).
    pub fn start_with_gpu_clocks(
        interval: Duration,
        limit_mhz: Option<u16>,
        lock_mhz: Option<u16>,
    ) -> Self {
        Self::start_internal(interval, limit_mhz, lock_mhz, false)
    }

    /// Like [`Sampler::start_with_gpu_clocks`], but starts paused (silent
    /// launch to the tray: no telemetry, NVML or ACPI-WMI reads until resumed).
    pub fn start_with_gpu_clocks_paused(
        interval: Duration,
        limit_mhz: Option<u16>,
        lock_mhz: Option<u16>,
        paused: bool,
    ) -> Self {
        Self::start_internal(interval, limit_mhz, lock_mhz, paused)
    }

    fn start_internal(
        interval: Duration,
        limit_mhz: Option<u16>,
        lock_mhz: Option<u16>,
        start_paused: bool,
    ) -> Self {
        let interval = interval.max(Duration::from_millis(250));
        let latest = Arc::new(RwLock::new(Arc::new(Snapshot::default())));
        let stop = Arc::new(AtomicBool::new(false));
        let paused = Arc::new(AtomicBool::new(start_paused));
        let (commands, command_rx) = mpsc::channel();

        let latest_for_thread = Arc::clone(&latest);
        let stop_for_thread = Arc::clone(&stop);
        let paused_for_thread = Arc::clone(&paused);
        let handle = std::thread::Builder::new()
            .name("jlc-sampler".into())
            .spawn(move || {
                run_sampler(
                    latest_for_thread,
                    stop_for_thread,
                    paused_for_thread,
                    interval,
                    command_rx,
                    limit_mhz,
                    lock_mhz,
                )
            })
            .ok();

        Self {
            latest,
            stop,
            paused,
            commands,
            handle,
        }
    }

    /// Pauses or resumes telemetry / firmware sampling (used while hidden in
    /// the system tray). Commands are still processed while paused.
    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
    }

    /// Returns the newest snapshot without blocking for long.
    pub fn latest(&self) -> Arc<Snapshot> {
        self.latest
            .read()
            .map(|guard| Arc::clone(&guard))
            .unwrap_or_default()
    }

    fn send(
        &self,
        make: impl FnOnce(SyncSender<Result<(), ControlError>>) -> Command,
    ) -> Result<(), ControlError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.commands
            .send(make(reply_tx))
            .map_err(|_| ControlError::WorkerGone)?;
        reply_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| ControlError::Timeout)?
    }

    /// Switches the firmware performance mode (leaves custom mode first).
    pub fn set_system_mode(&self, mode: SystemMode) -> Result<(), ControlError> {
        self.send(|reply| Command::SetSystemMode { mode, reply })
    }

    /// Applies the custom profile and enters custom mode.
    pub fn enter_custom(&self, values: CustomValues) -> Result<(), ControlError> {
        self.send(|reply| Command::EnterCustom { values, reply })
    }

    /// Updates the custom profile while custom mode is active.
    pub fn update_custom(&self, values: CustomValues) -> Result<(), ControlError> {
        self.send(|reply| Command::UpdateCustom { values, reply })
    }

    /// Closes custom mode and restores the stock GPU clock.
    pub fn leave_custom(&self) -> Result<(), ControlError> {
        self.send(|reply| Command::LeaveCustom { reply })
    }

    /// Enables manual fan control and writes the maximum fan level (mode range
    /// is validated by the worker and read back from the firmware).
    pub fn set_fan_level(&self, level: u8) -> Result<(), ControlError> {
        self.send(|reply| Command::SetFanLevel { level, reply })
    }

    /// Changes the sampling interval at runtime (250–10 000 ms).
    pub fn set_refresh_interval(&self, interval_ms: u64) -> Result<(), ControlError> {
        self.send(|reply| Command::SetRefreshInterval { interval_ms, reply })
    }

    /// Applies the GPU clock limit / lock through `nvidia-smi`.
    pub fn set_gpu_clock(
        &self,
        limit_mhz: Option<u16>,
        lock_mhz: Option<u16>,
    ) -> Result<(), ControlError> {
        self.send(|reply| Command::SetGpuClock {
            limit_mhz,
            lock_mhz,
            reply,
        })
    }

    /// Caps the CPU maximum frequency (`None` removes the cap).
    pub fn set_cpu_max_frequency(&self, mhz: Option<u16>) -> Result<(), ControlError> {
        self.send(|reply| Command::SetCpuMaxFrequency { mhz, reply })
    }

    /// Disables or restores turbo boost.
    pub fn set_turbo_disabled(&self, disabled: bool) -> Result<(), ControlError> {
        self.send(|reply| Command::SetTurboDisabled { disabled, reply })
    }

    /// Switches the Windows 11 power mode overlay.
    pub fn set_windows_power_mode(&self, mode: WindowsPowerMode) -> Result<(), ControlError> {
        self.send(|reply| Command::SetWindowsPowerMode { mode, reply })
    }
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_sampler(
    latest: Arc<RwLock<Arc<Snapshot>>>,
    stop: Arc<AtomicBool>,
    paused: Arc<AtomicBool>,
    mut interval: Duration,
    commands: Receiver<Command>,
    initial_gpu_limit_mhz: Option<u16>,
    initial_gpu_lock_mhz: Option<u16>,
) {
    // Re-apply a saved GPU clock range once; CPU limits and the Windows power
    // mode live in the power scheme and already persist across reboots.
    if initial_gpu_limit_mhz.is_some() || initial_gpu_lock_mhz.is_some() {
        let _ = gpu_tune::apply_gpu_clock_range(initial_gpu_limit_mhz, initial_gpu_lock_mhz);
    }
    let mut system = SystemSampler::new();
    let host = system.host().clone();
    let cpu_brand = host.cpu_brand.clone();

    // The vendor ACPI-WMI connection is bound to this thread. If the firmware
    // interface is missing (other laptop models, non-admin session, ...) the
    // sampler keeps running and reports the interface as unavailable.
    let start_paused = paused.load(Ordering::Relaxed);
    let vendor = VendorWmi::connect().ok();
    let mut vendor_info = match &vendor {
        Some(connection) if !start_paused => connection.read_info(),
        Some(_) => VendorInfo::default(),
        None => VendorInfo {
            error: Some("未检测到厂商 ACPI-WMI 接口 (MICommonInterface)".into()),
            ..VendorInfo::default()
        },
    };
    // Optional vendor DLL for the GPU core clock offset.
    let gpu_clock = GpuClock::load().ok();
    let mut last_vendor_poll = Instant::now();
    let mut was_paused = false;

    while !stop.load(Ordering::Relaxed) {
        // While paused (hidden in the tray or silent startup) do not touch
        // sysinfo, NVML or the vendor ACPI-WMI interface; only process commands.
        if paused.load(Ordering::Relaxed) {
            was_paused = true;
            match commands.recv_timeout(Duration::from_millis(100)) {
                Ok(command) => handle_command(
                    command,
                    &cpu_brand,
                    &vendor,
                    &mut vendor_info,
                    &gpu_clock,
                    &latest,
                    &mut last_vendor_poll,
                    &mut interval,
                ),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            continue;
        }
        if was_paused {
            was_paused = false;
            // Refresh vendor data on the first tick after resuming.
            last_vendor_poll = Instant::now() - Duration::from_secs(10);
        }

        let tick = Instant::now();

        while let Ok(command) = commands.try_recv() {
            handle_command(
                command,
                &cpu_brand,
                &vendor,
                &mut vendor_info,
                &gpu_clock,
                &latest,
                &mut last_vendor_poll,
                &mut interval,
            );
        }

        // Re-read vendor values every 3 seconds; basic telemetry refreshes each tick.
        if vendor.is_some() && last_vendor_poll.elapsed() >= Duration::from_secs(3) {
            if let Some(connection) = &vendor {
                vendor_info = connection.read_info();
            }
            last_vendor_poll = Instant::now();
        }

        let snapshot = Snapshot {
            host: host.clone(),
            telemetry: system.sample(),
            vendor: vendor_info.clone(),
            gpu_clock_available: gpu_clock.is_some(),
            sampled_at_unix_ms: unix_ms_now(),
        };
        if let Ok(mut guard) = latest.write() {
            *guard = Arc::new(snapshot);
        }

        // Wait for the next tick while staying responsive to control commands.
        let deadline = tick + interval;
        while !stop.load(Ordering::Relaxed) {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline.saturating_duration_since(now);
            match commands.recv_timeout(remaining.min(Duration::from_millis(100))) {
                Ok(command) => handle_command(
                    command,
                    &cpu_brand,
                    &vendor,
                    &mut vendor_info,
                    &gpu_clock,
                    &latest,
                    &mut last_vendor_poll,
                    &mut interval,
                ),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(remaining.min(Duration::from_millis(100)));
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_command(
    command: Command,
    cpu_brand: &str,
    vendor: &Option<VendorWmi>,
    vendor_info: &mut VendorInfo,
    gpu_clock: &Option<GpuClock>,
    latest: &Arc<RwLock<Arc<Snapshot>>>,
    last_vendor_poll: &mut Instant,
    interval: &mut Duration,
) {
    match command {
        Command::SetSystemMode { mode, reply } => {
            let result = apply_system_mode(mode, vendor, vendor_info, gpu_clock);
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
        Command::EnterCustom { values, reply } => {
            let result = enter_custom_internal(values, cpu_brand, vendor, vendor_info, gpu_clock);
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
        Command::UpdateCustom { values, reply } => {
            let result = update_custom_internal(values, cpu_brand, vendor, vendor_info, gpu_clock);
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
        Command::LeaveCustom { reply } => {
            let result = leave_custom_internal(vendor, vendor_info, gpu_clock);
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
        Command::SetFanLevel { level, reply } => {
            let result = apply_fan_level(level, vendor, vendor_info);
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
        Command::SetRefreshInterval { interval_ms, reply } => {
            *interval = Duration::from_millis(interval_ms.clamp(250, 10_000));
            finish_command(Ok(()), vendor_info, latest, last_vendor_poll, reply);
        }
        Command::SetGpuClock {
            limit_mhz,
            lock_mhz,
            reply,
        } => {
            let result = gpu_tune::apply_gpu_clock_range(limit_mhz, lock_mhz)
                .map_err(|err| ControlError::Tune(err.to_string()));
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
        Command::SetCpuMaxFrequency { mhz, reply } => {
            let result =
                cpu_tune::set_max_frequency(mhz).map_err(|err| ControlError::Tune(err.to_string()));
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
        Command::SetTurboDisabled { disabled, reply } => {
            let result = cpu_tune::set_turbo_disabled(disabled)
                .map_err(|err| ControlError::Tune(err.to_string()));
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
        Command::SetWindowsPowerMode { mode, reply } => {
            let result = cpu_tune::set_windows_power_mode(mode)
                .map_err(|err| ControlError::Tune(err.to_string()));
            finish_command(result, vendor_info, latest, last_vendor_poll, reply);
        }
    }
}

fn finish_command(
    result: Result<(), ControlError>,
    vendor_info: &VendorInfo,
    latest: &Arc<RwLock<Arc<Snapshot>>>,
    last_vendor_poll: &mut Instant,
    reply: SyncSender<Result<(), ControlError>>,
) {
    if result.is_ok() {
        *last_vendor_poll = Instant::now();
    }
    publish_vendor(latest, vendor_info);
    let _ = reply.send(result);
}

/// Replaces the vendor part of the newest snapshot so the UI reflects a write
/// immediately instead of waiting for the next sampling tick.
fn publish_vendor(latest: &Arc<RwLock<Arc<Snapshot>>>, vendor_info: &VendorInfo) {
    if let Ok(mut guard) = latest.write() {
        let mut next = (**guard).clone();
        next.vendor = vendor_info.clone();
        next.sampled_at_unix_ms = unix_ms_now();
        *guard = Arc::new(next);
    }
}

fn unix_ms_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Per-mode saved maximum fan speed in firmware units of 100 RPM (22–58,
/// shown in the UI as 2200–5800 RPM).
///
/// Performance and custom profiles share `fastest`; game and office modes have
/// their own slots, matching the original control center behaviour where
/// switching a mode also switches to that mode's saved fan speed.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct FanPresets {
    pub fastest: u8,
    pub playing: u8,
    pub work: u8,
}

impl Default for FanPresets {
    fn default() -> Self {
        Self {
            fastest: 53,
            playing: 43,
            work: 27,
        }
    }
}

impl FanPresets {
    /// Slot used for a firmware mode. `custom` always uses the fastest slot.
    pub fn get(&self, mode: SystemMode, custom: bool) -> u8 {
        if custom {
            return self.fastest;
        }
        match mode {
            SystemMode::Performance => self.fastest,
            SystemMode::Balance => self.playing,
            SystemMode::Quiet => self.work,
        }
    }

    pub fn set(&mut self, mode: SystemMode, custom: bool, value: u8) {
        if custom {
            self.fastest = value;
            return;
        }
        match mode {
            SystemMode::Performance => self.fastest = value,
            SystemMode::Balance => self.playing = value,
            SystemMode::Quiet => self.work = value,
        }
    }
}

/// GPU / CPU frequency controls (applied through nvidia-smi and the Windows
/// power scheme). Values are kept even while a toggle is off so re-enabling
/// restores the user's preferred clock.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ClockSettings {
    pub gpu_limit_enabled: bool,
    pub gpu_limit_mhz: u16,
    pub gpu_lock_enabled: bool,
    pub gpu_lock_mhz: u16,
    pub cpu_max_enabled: bool,
    pub cpu_max_mhz: u16,
    pub turbo_disabled: bool,
}

impl Default for ClockSettings {
    fn default() -> Self {
        Self {
            gpu_limit_enabled: false,
            gpu_limit_mhz: GPU_CLOCK_DEFAULT_LIMIT_MHZ,
            gpu_lock_enabled: false,
            gpu_lock_mhz: GPU_CLOCK_DEFAULT_LOCK_MHZ,
            cpu_max_enabled: false,
            cpu_max_mhz: CPU_FREQ_DEFAULT_MHZ,
            turbo_disabled: false,
        }
    }
}

impl ClockSettings {
    pub fn gpu_limit(&self) -> Option<u16> {
        self.gpu_limit_enabled.then_some(self.gpu_limit_mhz)
    }

    pub fn gpu_lock(&self) -> Option<u16> {
        self.gpu_lock_enabled.then_some(self.gpu_lock_mhz)
    }

    pub fn cpu_max(&self) -> Option<u16> {
        self.cpu_max_enabled.then_some(self.cpu_max_mhz)
    }
}

/// Persisted user preferences.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppSettings {
    /// Sampling interval in milliseconds (clamped when applied).
    pub refresh_interval_ms: u64,
    /// Last edited custom profile values (applied when entering custom mode).
    #[serde(default)]
    pub custom: CustomValues,
    /// Saved fan speed ceiling per performance mode.
    #[serde(default)]
    pub fan: FanPresets,
    /// GPU / CPU frequency controls.
    #[serde(default)]
    pub clocks: ClockSettings,
    /// When auto-starting at logon, start hidden in the tray (`--silent`).
    #[serde(default)]
    pub silent_start: bool,
    /// Closing the window hides it to the system tray instead of exiting.
    #[serde(default)]
    pub close_to_tray: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            refresh_interval_ms: 1000,
            custom: CustomValues::default(),
            fan: FanPresets::default(),
            clocks: ClockSettings::default(),
            silent_start: false,
            close_to_tray: false,
        }
    }
}

impl AppSettings {
    pub fn interval(&self) -> Duration {
        Duration::from_millis(self.refresh_interval_ms.clamp(250, 10_000))
    }

    /// Loads settings from disk, falling back to defaults when missing or corrupt.
    pub fn load() -> Self {
        Self::load_from(&default_settings_path()).unwrap_or_default()
    }

    pub fn load_from(path: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn save(&self) -> std::io::Result<()> {
        self.save_to(&default_settings_path())
    }

    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let text = serde_json::to_string_pretty(self)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
        std::fs::write(path, text)
    }
}

/// `%APPDATA%\JiaoLongControl\settings.json` on Windows.
pub fn default_settings_path() -> PathBuf {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("JiaoLongControl").join("settings.json")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_round_trip_and_interval_clamp() {
        let dir = std::env::temp_dir().join("jlc-settings-test");
        let path = dir.join("settings.json");
        let settings = AppSettings {
            refresh_interval_ms: 1500,
            custom: CustomValues {
                temp_wall: 90,
                spl: 80,
                sppt: 110,
                gpu_core_clock: 120,
            },
            fan: FanPresets {
                fastest: 55,
                playing: 42,
                work: 30,
            },
            clocks: ClockSettings {
                gpu_limit_enabled: true,
                gpu_limit_mhz: 1800,
                gpu_lock_enabled: false,
                gpu_lock_mhz: 1500,
                cpu_max_enabled: true,
                cpu_max_mhz: 3500,
                turbo_disabled: true,
            },
            silent_start: true,
            close_to_tray: true,
        };
        settings.save_to(&path).unwrap();
        assert_eq!(AppSettings::load_from(&path), Some(settings.clone()));
        assert_eq!(settings.interval(), Duration::from_millis(1500));

        let fast = AppSettings {
            refresh_interval_ms: 1,
            ..AppSettings::default()
        };
        assert_eq!(fast.interval(), Duration::from_millis(250));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn old_settings_without_custom_or_fan_fields_still_load() {
        let parsed: AppSettings = serde_json::from_str(r#"{"refresh_interval_ms": 1000}"#).unwrap();
        assert_eq!(parsed.custom, CustomValues::default());
        assert_eq!(parsed.fan, FanPresets::default());
        assert_eq!(parsed.clocks, ClockSettings::default());
        assert!(!parsed.silent_start);
        assert!(!parsed.close_to_tray);
    }

    #[test]
    fn clock_settings_defaults_and_optional_fields() {
        let clocks = ClockSettings::default();
        assert_eq!(clocks.gpu_limit_mhz, 2000);
        assert_eq!(clocks.gpu_lock_mhz, 2300);
        assert_eq!(clocks.cpu_max_mhz, 3000);
        assert_eq!(clocks.gpu_limit(), None);
        assert_eq!(clocks.gpu_lock(), None);
        assert_eq!(clocks.cpu_max(), None);
        assert!(!clocks.turbo_disabled);

        let parsed: ClockSettings =
            serde_json::from_str(r#"{"gpu_lock_enabled":true,"cpu_max_enabled":true}"#).unwrap();
        assert_eq!(parsed.gpu_lock(), Some(2300));
        assert_eq!(parsed.cpu_max(), Some(3000));
        assert_eq!(parsed.gpu_limit(), None);
    }

    #[test]
    fn fan_presets_are_stored_per_mode_and_custom_shares_fastest() {
        let mut fan = FanPresets::default();
        fan.set(SystemMode::Performance, false, 56);
        fan.set(SystemMode::Balance, false, 41);
        fan.set(SystemMode::Quiet, false, 28);
        assert_eq!(fan.fastest, 56);
        assert_eq!(fan.playing, 41);
        assert_eq!(fan.work, 28);
        assert_eq!(fan.get(SystemMode::Performance, false), 56);
        assert_eq!(fan.get(SystemMode::Balance, false), 41);
        assert_eq!(fan.get(SystemMode::Quiet, false), 28);
        assert_eq!(fan.get(SystemMode::Quiet, true), 56);

        fan.set(SystemMode::Quiet, true, 54);
        assert_eq!(fan.fastest, 54);
        assert_eq!(fan.get(SystemMode::Performance, false), 54);
        assert_eq!(fan.work, 28);
    }

    #[test]
    fn default_fan_presets_match_old_control_center_and_sit_inside_ranges() {
        let fan = FanPresets::default();
        assert_eq!((fan.fastest, fan.playing, fan.work), (53, 43, 27));
        for (mode, value) in [
            (SystemMode::Performance, fan.fastest),
            (SystemMode::Balance, fan.playing),
            (SystemMode::Quiet, fan.work),
        ] {
            let (min, max) = fan_range_for(Some(mode), false).unwrap();
            assert!((min..=max).contains(&value), "{mode:?} {value}");
        }
    }

    #[test]
    fn mode_switch_requires_admin_ac_power_and_non_type_c() {
        assert_eq!(
            validate_mode_change(false, PowerSource::Ac, Some(AcType::CircularJack)),
            Err(ControlError::VendorUnavailable)
        );
        assert_eq!(
            validate_mode_change(true, PowerSource::Battery, None),
            Err(ControlError::BatteryOnly)
        );
        assert_eq!(
            validate_mode_change(true, PowerSource::Unknown, None),
            Err(ControlError::PowerUnknown)
        );
        assert_eq!(
            validate_mode_change(true, PowerSource::Ac, Some(AcType::TypeC)),
            Err(ControlError::TypeCPower)
        );
        assert_eq!(
            validate_mode_change(true, PowerSource::Ac, Some(AcType::CircularJack)),
            Ok(())
        );
        assert_eq!(validate_mode_change(true, PowerSource::Ac, None), Ok(()));
    }

    #[test]
    fn custom_values_are_validated_against_cpu_class() {
        let r7 = "AMD Ryzen 7 7745HX with Radeon Graphics";
        let r9 = "AMD Ryzen 9 7945HX with Radeon Graphics";
        assert_eq!(spl_range(r7), (75, 85));
        assert_eq!(spl_range(r9), (95, 105));

        let good = CustomValues {
            temp_wall: 89,
            spl: 82,
            sppt: 105,
            gpu_core_clock: 100,
        };
        assert_eq!(validate_custom_values(r7, good), Ok(()));

        let mut bad = good;
        bad.temp_wall = 43;
        assert!(matches!(
            validate_custom_values(r7, bad),
            Err(ControlError::InvalidParameter(_))
        ));

        let mut bad = good;
        bad.spl = 86;
        assert!(matches!(
            validate_custom_values(r7, bad),
            Err(ControlError::InvalidParameter(_))
        ));

        let mut r9_values = good;
        r9_values.spl = 99;
        assert_eq!(validate_custom_values(r9, r9_values), Ok(()));

        let mut bad = good;
        bad.sppt = 121;
        assert!(matches!(
            validate_custom_values(r7, bad),
            Err(ControlError::InvalidParameter(_))
        ));

        let mut bad = good;
        bad.gpu_core_clock = 201;
        assert!(matches!(
            validate_custom_values(r7, bad),
            Err(ControlError::InvalidParameter(_))
        ));
    }

    #[test]
    fn fan_limit_requires_admin_ac_and_mode_specific_range() {
        let ac = PowerSource::Ac;
        let jack = Some(AcType::CircularJack);
        assert_eq!(
            validate_fan_change(false, ac, jack, Some(SystemMode::Balance), false, 40),
            Err(ControlError::VendorUnavailable)
        );
        assert_eq!(
            validate_fan_change(
                true,
                PowerSource::Battery,
                jack,
                Some(SystemMode::Balance),
                false,
                40
            ),
            Err(ControlError::BatteryOnly)
        );
        assert_eq!(
            validate_fan_change(
                true,
                ac,
                Some(AcType::TypeC),
                Some(SystemMode::Balance),
                false,
                40
            ),
            Err(ControlError::TypeCPower)
        );
        assert_eq!(
            validate_fan_change(true, ac, jack, None, false, 40),
            Err(ControlError::CurrentModeUnknown)
        );

        // Performance: 50-58, Balance: 35-50, Quiet: 22-35, Custom: 50-58.
        assert_eq!(
            validate_fan_change(true, ac, jack, Some(SystemMode::Performance), false, 50),
            Ok(())
        );
        assert_eq!(
            validate_fan_change(true, ac, jack, Some(SystemMode::Performance), false, 49),
            Err(ControlError::InvalidParameter(
                "当前模式下风扇转速上限需在 5000–5800 RPM 之间（当前 4900 RPM）".to_string()
            ))
        );
        assert_eq!(
            validate_fan_change(true, ac, jack, Some(SystemMode::Balance), false, 50),
            Ok(())
        );
        assert_eq!(
            validate_fan_change(true, ac, jack, Some(SystemMode::Quiet), false, 22),
            Ok(())
        );
        assert_eq!(
            validate_fan_change(true, ac, jack, Some(SystemMode::Quiet), false, 36),
            Err(ControlError::InvalidParameter(
                "当前模式下风扇转速上限需在 2200–3500 RPM 之间（当前 3600 RPM）".to_string()
            ))
        );
        assert_eq!(
            validate_fan_change(true, ac, jack, Some(SystemMode::Quiet), true, 55),
            Ok(())
        );
    }

    #[test]
    fn sampler_publishes_a_snapshot() {
        let sampler = Sampler::start(Duration::from_millis(250));
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let snapshot = sampler.latest();
            if !snapshot.is_loading() {
                assert!(!snapshot.host.cpu_brand.is_empty() || !snapshot.host.os_name.is_empty());
                break;
            }
            if Instant::now() > deadline {
                panic!("sampler did not publish a snapshot in time");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
