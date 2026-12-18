//! Core domain types, Windows telemetry and vendor ACPI-WMI access.
//!
//! This crate is deliberately UI-agnostic. The desktop shell (`src-gpui`) only
//! sees plain data structures and never calls Win32 or WMI directly.

pub mod autostart;
pub mod cpu_tune;
pub mod gpu;
pub mod gpu_tune;
pub mod mode;
pub mod power;
pub mod telemetry;
pub mod vendor;

pub use autostart::{
    AUTOSTART_TASK, AutostartState, SILENT_ARG, query_autostart, set_autostart_enabled,
    set_autostart_silent,
};
pub use cpu_tune::{
    CPU_FREQ_DEFAULT_MHZ, CPU_FREQ_MAX_MHZ, CPU_FREQ_MIN_MHZ, CPU_FREQ_STEP_MHZ, CpuTuneError,
    WindowsPowerMode, read_max_frequency, read_turbo_disabled, read_windows_power_mode,
    set_max_frequency, set_turbo_disabled, set_windows_power_mode,
};
pub use gpu::{GpuClock, GpuClockError};
pub use gpu_tune::{
    GPU_CLOCK_DEFAULT_LIMIT_MHZ, GPU_CLOCK_DEFAULT_LOCK_MHZ, GPU_CLOCK_MAX_MHZ, GPU_CLOCK_MIN_MHZ,
    GPU_CLOCK_STEP_MHZ, GpuTuneError, apply_gpu_clock_range, query_live_clock,
};
pub use mode::SystemMode;
pub use power::{PowerSource, PowerStatus};
pub use telemetry::{DiskInfo, GpuStats, HostInfo, SystemSampler, Telemetry};
pub use vendor::{AcType, VendorInfo, VendorWmi};
