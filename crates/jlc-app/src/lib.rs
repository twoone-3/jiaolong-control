//! Application orchestration for JiaoLong Control.
//!
//! The sampler owns one background thread. It publishes immutable `Arc<Snapshot>`
//! values; the GPUI view only clones an `Arc` on its refresh tick, mirroring the
//! data-flow style used by Argus.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use jlc_core::{HostInfo, SystemSampler, Telemetry, VendorInfo, VendorWmi};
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

/// Background sampler that publishes snapshots at a fixed interval.
pub struct Sampler {
    latest: Arc<RwLock<Arc<Snapshot>>>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Sampler {
    /// Spawns the sampling thread. `interval` is clamped to at least 250 ms.
    pub fn start(interval: Duration) -> Self {
        let interval = interval.max(Duration::from_millis(250));
        let latest = Arc::new(RwLock::new(Arc::new(Snapshot::default())));
        let stop = Arc::new(AtomicBool::new(false));

        let latest_for_thread = Arc::clone(&latest);
        let stop_for_thread = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("jlc-sampler".into())
            .spawn(move || run_sampler(latest_for_thread, stop_for_thread, interval))
            .ok();

        Self {
            latest,
            stop,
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
}

impl Drop for Sampler {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn run_sampler(latest: Arc<RwLock<Arc<Snapshot>>>, stop: Arc<AtomicBool>, interval: Duration) {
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
    let mut last_vendor_poll = std::time::Instant::now();

    while !stop.load(Ordering::Relaxed) {
        let tick = std::time::Instant::now();

        // Re-read vendor values every 3 seconds; basic telemetry refreshes each tick.
        if vendor.is_some() && last_vendor_poll.elapsed() >= Duration::from_secs(3) {
            if let Some(connection) = &vendor {
                vendor_info = connection.read_info();
            }
            last_vendor_poll = std::time::Instant::now();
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

        // Sleep in short slices so dropping the sampler is responsive.
        let mut remaining = interval.saturating_sub(tick.elapsed());
        while !remaining.is_zero() && !stop.load(Ordering::Relaxed) {
            let slice = remaining.min(Duration::from_millis(100));
            std::thread::sleep(slice);
            remaining = remaining.saturating_sub(slice);
        }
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
    fn sampler_publishes_a_snapshot() {
        let sampler = Sampler::start(Duration::from_millis(250));
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            let snapshot = sampler.latest();
            if !snapshot.is_loading() {
                assert!(!snapshot.host.cpu_brand.is_empty() || !snapshot.host.os_name.is_empty());
                break;
            }
            if std::time::Instant::now() > deadline {
                panic!("sampler did not publish a snapshot in time");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
