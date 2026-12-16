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
    AcType, HostInfo, PowerSource, SystemMode, SystemSampler, Telemetry, VendorInfo, VendorWmi,
    power,
};
use serde::{Deserialize, Serialize};

/// An immutable point-in-time view of everything the dashboard shows.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub host: HostInfo,
    pub telemetry: Telemetry,
    pub vendor: VendorInfo,
    pub sampled_at_unix_ms: u64,
}

impl Snapshot {
    pub fn is_loading(&self) -> bool {
        self.sampled_at_unix_ms == 0
    }

    pub fn is_vendor_available(&self) -> bool {
        self.vendor.available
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
    #[error("固件未接受模式切换：{0}")]
    Rejected(String),
    #[error("固件响应超时，请重试")]
    Timeout,
    #[error("控制线程不可用")]
    WorkerGone,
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

fn map_vendor_error(err: VendorError) -> ControlError {
    let text = err.to_string();
    if text.contains("0x80041003") || text.to_ascii_lowercase().contains("access denied") {
        ControlError::VendorUnavailable
    } else {
        ControlError::Rejected(text)
    }
}

fn apply_system_mode(
    mode: SystemMode,
    vendor: &Option<VendorWmi>,
    vendor_info: &mut VendorInfo,
) -> Result<(), ControlError> {
    validate_mode_change(
        vendor_info.available,
        power::power_status().source,
        vendor_info.ac_type,
    )?;
    let connection = vendor.as_ref().ok_or(ControlError::VendorUnavailable)?;

    connection.set_system_mode(mode).map_err(map_vendor_error)?;

    // Read back instead of trusting the write: the UI must only show a mode
    // that the firmware actually reports.
    let info = connection.read_info();
    let actual = info.mode;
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
    Ok(())
}

enum Command {
    SetSystemMode {
        mode: SystemMode,
        reply: SyncSender<Result<(), ControlError>>,
    },
}

/// Background sampler and control worker.
pub struct Sampler {
    latest: Arc<RwLock<Arc<Snapshot>>>,
    stop: Arc<AtomicBool>,
    commands: mpsc::Sender<Command>,
    handle: Option<JoinHandle<()>>,
}

impl Sampler {
    /// Spawns the worker thread. `interval` is clamped to at least 250 ms.
    pub fn start(interval: Duration) -> Self {
        let interval = interval.max(Duration::from_millis(250));
        let latest = Arc::new(RwLock::new(Arc::new(Snapshot::default())));
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, command_rx) = mpsc::channel();

        let latest_for_thread = Arc::clone(&latest);
        let stop_for_thread = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("jlc-sampler".into())
            .spawn(move || run_sampler(latest_for_thread, stop_for_thread, interval, command_rx))
            .ok();

        Self {
            latest,
            stop,
            commands,
            handle,
        }
    }

    /// Returns the newest snapshot without blocking for long.
    pub fn latest(&self) -> Arc<Snapshot> {
        self.latest
            .read()
            .map(|guard| Arc::clone(&guard))
            .unwrap_or_default()
    }

    /// Switches the firmware performance mode. Blocks until the worker answers
    /// (or a 5 second timeout expires) so callers get a definite result.
    pub fn set_system_mode(&self, mode: SystemMode) -> Result<(), ControlError> {
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        self.commands
            .send(Command::SetSystemMode {
                mode,
                reply: reply_tx,
            })
            .map_err(|_| ControlError::WorkerGone)?;
        reply_rx
            .recv_timeout(Duration::from_secs(5))
            .map_err(|_| ControlError::Timeout)?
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

fn run_sampler(
    latest: Arc<RwLock<Arc<Snapshot>>>,
    stop: Arc<AtomicBool>,
    interval: Duration,
    commands: Receiver<Command>,
) {
    let mut system = SystemSampler::new();
    let host = system.host().clone();

    // The vendor ACPI-WMI connection is bound to this thread. If the firmware
    // interface is missing (other laptop models, non-admin session, ...) the
    // sampler keeps running and reports the interface as unavailable.
    let vendor = VendorWmi::connect().ok();
    let mut vendor_info = match &vendor {
        Some(connection) => connection.read_info(),
        None => VendorInfo {
            error: Some("未检测到厂商 ACPI-WMI 接口 (MICommonInterface)".into()),
            ..VendorInfo::default()
        },
    };
    let mut last_vendor_poll = Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let tick = Instant::now();

        while let Ok(command) = commands.try_recv() {
            handle_command(
                command,
                &vendor,
                &mut vendor_info,
                &latest,
                &mut last_vendor_poll,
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
                    &vendor,
                    &mut vendor_info,
                    &latest,
                    &mut last_vendor_poll,
                ),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(remaining.min(Duration::from_millis(100)));
                }
            }
        }
    }
}

fn handle_command(
    command: Command,
    vendor: &Option<VendorWmi>,
    vendor_info: &mut VendorInfo,
    latest: &Arc<RwLock<Arc<Snapshot>>>,
    last_vendor_poll: &mut Instant,
) {
    match command {
        Command::SetSystemMode { mode, reply } => {
            let result = apply_system_mode(mode, vendor, vendor_info);
            if result.is_ok() {
                *last_vendor_poll = Instant::now();
                publish_vendor(latest, vendor_info);
            }
            let _ = reply.send(result);
        }
    }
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

/// Persisted user preferences.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppSettings {
    /// Sampling interval in milliseconds (clamped when applied).
    pub refresh_interval_ms: u64,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            refresh_interval_ms: 1000,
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
        };
        settings.save_to(&path).unwrap();
        assert_eq!(AppSettings::load_from(&path), Some(settings.clone()));
        assert_eq!(settings.interval(), Duration::from_millis(1500));

        let fast = AppSettings {
            refresh_interval_ms: 1,
        };
        assert_eq!(fast.interval(), Duration::from_millis(250));
        let _ = std::fs::remove_file(&path);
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
