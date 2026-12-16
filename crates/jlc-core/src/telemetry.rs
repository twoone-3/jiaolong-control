//! System telemetry built on `sysinfo` plus a one-off WMI query for GPU names.

use serde::{Deserialize, Serialize};
use sysinfo::{Disks, System};

use crate::power::{self, PowerStatus};

/// Static information about the machine, collected once at startup.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct HostInfo {
    pub hostname: String,
    pub os_name: String,
    pub os_version: String,
    pub cpu_brand: String,
    pub cpu_arch: String,
    pub physical_cores: Option<u32>,
    pub logical_cores: u32,
    pub gpu_name: Option<String>,
}

/// One non-removable storage volume.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DiskInfo {
    pub name: String,
    pub mount_point: String,
    pub file_system: String,
    pub total_bytes: u64,
    pub available_bytes: u64,
    pub removable: bool,
}

impl DiskInfo {
    pub fn used_bytes(&self) -> u64 {
        self.total_bytes.saturating_sub(self.available_bytes)
    }

    pub fn used_percent(&self) -> f32 {
        if self.total_bytes == 0 {
            0.0
        } else {
            self.used_bytes() as f32 / self.total_bytes as f32 * 100.0
        }
    }
}

/// The mutable, periodically refreshed part of the telemetry snapshot.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Telemetry {
    pub cpu_usage_percent: f32,
    pub cpu_frequency_mhz: u64,
    pub memory_total_bytes: u64,
    pub memory_used_bytes: u64,
    pub swap_total_bytes: u64,
    pub swap_used_bytes: u64,
    pub uptime_secs: u64,
    pub primary_disk: Option<DiskInfo>,
    pub disks: Vec<DiskInfo>,
    pub power: PowerStatus,
}

impl Telemetry {
    pub fn memory_percent(&self) -> f32 {
        if self.memory_total_bytes == 0 {
            0.0
        } else {
            self.memory_used_bytes as f32 / self.memory_total_bytes as f32 * 100.0
        }
    }

    pub fn swap_percent(&self) -> f32 {
        if self.swap_total_bytes == 0 {
            0.0
        } else {
            self.swap_used_bytes as f32 / self.swap_total_bytes as f32 * 100.0
        }
    }
}

/// Owns the `sysinfo` handles. Create it on the thread that polls it.
pub struct SystemSampler {
    system: System,
    disks: Disks,
    host: HostInfo,
}

impl Default for SystemSampler {
    fn default() -> Self {
        Self::new()
    }
}

impl SystemSampler {
    pub fn new() -> Self {
        let mut system = System::new_all()
            .unwrap_or_else(|_| System::new().expect("failed to initialize sysinfo"));
        // The first CPU usage sample needs a short window to be meaningful.
        std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
        system.refresh_cpu_usage();

        let disks = Disks::new_with_refreshed_list()
            .unwrap_or_else(|_| Disks::new().expect("failed to initialize disk list"));
        let host = collect_host_info(&system);
        Self {
            system,
            disks,
            host,
        }
    }

    pub fn host(&self) -> &HostInfo {
        &self.host
    }

    /// Refreshes CPU, memory, disks and power state.
    pub fn sample(&mut self) -> Telemetry {
        self.system.refresh_cpu_usage();
        self.system.refresh_memory();
        self.disks.refresh(true);

        let cpu_frequency_mhz = self
            .system
            .cpus()
            .first()
            .map(|cpu| cpu.frequency())
            .unwrap_or(0);

        let mut disks: Vec<DiskInfo> = self
            .disks
            .iter()
            .filter(|disk| disk.total_space() > 0)
            .map(|disk| DiskInfo {
                name: disk.name().to_string_lossy().into_owned(),
                mount_point: disk.mount_point().to_string_lossy().into_owned(),
                file_system: disk.file_system().to_string_lossy().into_owned(),
                total_bytes: disk.total_space(),
                available_bytes: disk.available_space(),
                removable: disk.is_removable(),
            })
            .collect();
        disks.sort_by_key(|disk| std::cmp::Reverse(disk.total_bytes));

        let primary_disk = disks
            .iter()
            .find(|disk| {
                disk.mount_point
                    .trim_end_matches('\\')
                    .eq_ignore_ascii_case("C:")
            })
            .or_else(|| disks.first())
            .cloned();

        Telemetry {
            cpu_usage_percent: self.system.global_cpu_usage(),
            cpu_frequency_mhz,
            memory_total_bytes: self.system.total_memory(),
            memory_used_bytes: self.system.used_memory(),
            swap_total_bytes: self.system.total_swap(),
            swap_used_bytes: self.system.used_swap(),
            uptime_secs: System::uptime().unwrap_or(0),
            primary_disk,
            disks,
            power: power::power_status(),
        }
    }
}

fn collect_host_info(system: &System) -> HostInfo {
    let cpu_brand = system
        .cpus()
        .first()
        .map(|cpu| cpu.brand().trim().to_string())
        .unwrap_or_default();

    let os_name = System::long_os_version()
        .ok()
        .or_else(|| System::name().ok())
        .unwrap_or_else(|| "Windows".to_string());
    let os_version = System::os_version().unwrap_or_default();

    HostInfo {
        hostname: System::host_name().unwrap_or_default(),
        os_name,
        os_version,
        cpu_brand,
        cpu_arch: System::cpu_arch(),
        physical_cores: System::physical_core_count().ok().map(|n| n as u32),
        logical_cores: system.cpus().len() as u32,
        gpu_name: query_primary_gpu_name(),
    }
}

/// Reads GPU names from `Win32_VideoController` and prefers a discrete GPU.
fn query_primary_gpu_name() -> Option<String> {
    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct VideoController {
        name: String,
    }

    let connection = wmi::WMIConnection::with_namespace_path("ROOT\\CIMV2").ok()?;
    let controllers: Vec<VideoController> = connection
        .raw_query("SELECT Name FROM Win32_VideoController")
        .ok()?;
    let names: Vec<String> = controllers
        .into_iter()
        .map(|controller| controller.name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect();

    let is_discrete = |name: &str| {
        let lower = name.to_ascii_lowercase();
        lower.contains("nvidia")
            || lower.contains("geforce")
            || lower.contains("rtx")
            || lower.contains("radeon rx")
            || lower.contains("arc ")
    };

    names
        .iter()
        .find(|name| is_discrete(name))
        .or_else(|| names.first())
        .cloned()
}
