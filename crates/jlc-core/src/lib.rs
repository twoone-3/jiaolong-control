//! Core domain types, Windows telemetry and vendor ACPI-WMI access.
//!
//! This crate is deliberately UI-agnostic. The desktop shell (`src-gpui`) only
//! sees plain data structures and never calls Win32 or WMI directly.

pub mod gpu;
pub mod mode;
pub mod power;
pub mod telemetry;
pub mod vendor;

pub use gpu::{GpuClock, GpuClockError};
pub use mode::SystemMode;
pub use power::{PowerSource, PowerStatus};
pub use telemetry::{DiskInfo, GpuStats, HostInfo, SystemSampler, Telemetry};
pub use vendor::{AcType, VendorInfo, VendorWmi};
