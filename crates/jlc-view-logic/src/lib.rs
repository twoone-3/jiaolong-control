//! Pure presentation logic shared by the JiaoLong Control UI.
//!
//! This crate deliberately has no dependency on GPUI, Windows APIs or the
//! application layer, so every rule in here can be unit-tested on any host.

use std::fmt;

/// One of the four performance modes shown in the control center.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModeId {
    Performance,
    Balance,
    Quiet,
    Custom,
}

impl ModeId {
    pub const ALL: [ModeId; 4] = [
        ModeId::Performance,
        ModeId::Balance,
        ModeId::Quiet,
        ModeId::Custom,
    ];

    /// Maps the vendor's ACPI-WMI `SystemPerMode` value to a UI mode.
    pub fn from_vendor_raw(raw: u8) -> Option<Self> {
        match raw {
            0 => Some(ModeId::Balance),
            1 => Some(ModeId::Performance),
            2 => Some(ModeId::Quiet),
            _ => None,
        }
    }
}

/// Allowed firmware fan-limit range for a mode (level values, not percent).
///
/// Performance and custom profiles allow the highest ceiling; game and office
/// modes keep progressively lower limits, matching the original control logic.
pub fn fan_level_range(mode: ModeId) -> (u8, u8) {
    match mode {
        ModeId::Performance | ModeId::Custom => (50, 58),
        ModeId::Balance => (35, 50),
        ModeId::Quiet => (22, 35),
    }
}

/// Converts the firmware's fan speed unit (hundreds of RPM) to RPM.
///
/// The old control center showed these values as `level * 100` RPM, e.g.
/// `27` → `2700 RPM` and `58` → `5800 RPM`.
pub fn fan_level_rpm(level: u8) -> u16 {
    u16::from(level) * 100
}

/// Default fan level used when the firmware has not reported one yet.
pub fn default_fan_level(mode: ModeId) -> u8 {
    match mode {
        ModeId::Performance | ModeId::Custom => 53,
        ModeId::Balance => 43,
        ModeId::Quiet => 27,
    }
}

/// Visual and textual description of a mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModeSpec {
    pub id: ModeId,
    pub title_zh: &'static str,
    pub title_en: &'static str,
    pub description_zh: &'static str,
    pub color: Rgb,
}

/// A small, dependency-free RGB color used by the UI layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn new(r: u8, g: u8, b: u8) -> Self {
        Self(r, g, b)
    }
}

impl fmt::Display for Rgb {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{:02X}{:02X}{:02X}", self.0, self.1, self.2)
    }
}

/// Returns the four mode cards in display order, each with its signature color.
pub fn modes() -> [ModeSpec; 4] {
    [
        ModeSpec {
            id: ModeId::Performance,
            title_zh: "狂飙模式",
            title_en: "PERFORMANCE",
            description_zh: "解锁最高性能与风扇上限",
            color: Rgb::new(0xFF, 0x52, 0x52),
        },
        ModeSpec {
            id: ModeId::Balance,
            title_zh: "游戏模式",
            title_en: "GAME",
            description_zh: "性能与噪音平衡",
            color: Rgb::new(0xFF, 0x8A, 0x5B),
        },
        ModeSpec {
            id: ModeId::Quiet,
            title_zh: "办公模式",
            title_en: "OFFICE",
            description_zh: "安静优先，续航更长",
            color: Rgb::new(0x4C, 0xC2, 0xFF),
        },
        ModeSpec {
            id: ModeId::Custom,
            title_zh: "自定义模式",
            title_en: "CUSTOM",
            description_zh: "手动调节温度墙与功耗墙",
            color: Rgb::new(0xA7, 0x8B, 0xFA),
        },
    ]
}

/// Looks up one mode in the display order.
pub fn mode_spec(id: ModeId) -> ModeSpec {
    modes()
        .into_iter()
        .find(|spec| spec.id == id)
        .expect("ModeId::ALL covers every variant")
}

/// Converts a byte count into a compact `GB` display value.
pub fn gb_from_bytes(bytes: u64) -> f64 {
    bytes as f64 / (1024.0 * 1024.0 * 1024.0)
}

/// Formats a byte count for the small telemetry cards (whole GB, one decimal
/// below 100 GB so that e.g. a 32 GB machine is not rounded to 31).
pub fn format_gb(bytes: u64) -> String {
    let gb = gb_from_bytes(bytes);
    if gb >= 100.0 {
        format!("{gb:.0}")
    } else {
        format!("{gb:.1}")
    }
}

/// Formats a percentage as an integer with a percent sign.
pub fn format_percent(value: f32) -> String {
    format!("{:.0}%", value.clamp(0.0, 100.0))
}

/// Formats an uptime in seconds as `3 天 4 小时` / `4 小时 12 分` / `12 分`.
pub fn format_uptime(total_secs: u64) -> String {
    let days = total_secs / 86_400;
    let hours = (total_secs % 86_400) / 3_600;
    let minutes = (total_secs % 3_600) / 60;
    if days > 0 {
        format!("{days} 天 {hours} 小时")
    } else if hours > 0 {
        format!("{hours} 小时 {minutes} 分")
    } else {
        format!("{minutes} 分")
    }
}

/// Human-readable status of a vendor WMI call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VendorReadiness {
    /// Vendor ACPI-WMI interface answered.
    Available,
    /// WMI exists but the ACPI interface is missing or refused access.
    Unavailable,
}

impl VendorReadiness {
    pub fn label_zh(self) -> &'static str {
        match self {
            VendorReadiness::Available => "硬件接口已连接",
            VendorReadiness::Unavailable => "标准模式（未检测到厂商 ACPI 接口）",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_four_modes_have_distinct_colors() {
        let specs = modes();
        assert_eq!(specs.len(), 4);
        for (i, a) in specs.iter().enumerate() {
            for b in specs.iter().skip(i + 1) {
                assert_ne!(
                    a.color, b.color,
                    "duplicate color for {:?} / {:?}",
                    a.id, b.id
                );
            }
        }
        assert_eq!(specs[0].color.to_string(), "#FF5252");
        assert_eq!(specs[1].color.to_string(), "#FF8A5B");
        assert_eq!(specs[2].color.to_string(), "#4CC2FF");
        assert_eq!(specs[3].color.to_string(), "#A78BFA");
    }

    #[test]
    fn vendor_raw_values_map_to_the_three_firmware_modes() {
        assert_eq!(ModeId::from_vendor_raw(0), Some(ModeId::Balance));
        assert_eq!(ModeId::from_vendor_raw(1), Some(ModeId::Performance));
        assert_eq!(ModeId::from_vendor_raw(2), Some(ModeId::Quiet));
        assert_eq!(ModeId::from_vendor_raw(3), None);
    }

    #[test]
    fn fan_ranges_follow_the_current_performance_mode() {
        assert_eq!(fan_level_range(ModeId::Performance), (50, 58));
        assert_eq!(fan_level_range(ModeId::Balance), (35, 50));
        assert_eq!(fan_level_range(ModeId::Quiet), (22, 35));
        assert_eq!(fan_level_range(ModeId::Custom), (50, 58));
        for mode in ModeId::ALL {
            let (min, max) = fan_level_range(mode);
            let default = default_fan_level(mode);
            assert!(min <= default && default <= max);
        }
        assert_eq!(fan_level_rpm(22), 2200);
        assert_eq!(fan_level_rpm(53), 5300);
        assert_eq!(fan_level_rpm(58), 5800);
    }

    #[test]
    fn formats_telemetry_like_the_wpf_shell() {
        assert_eq!(format_gb(32 * 1024 * 1024 * 1024), "32.0");
        assert_eq!(format_gb(512 * 1024 * 1024 * 1024), "512");
        assert_eq!(format_percent(42.4), "42%");
        assert_eq!(format_percent(140.0), "100%");
        assert_eq!(format_uptime(30), "0 分");
        assert_eq!(format_uptime(3_600 + 120), "1 小时 2 分");
        assert_eq!(format_uptime(2 * 86_400 + 3_600), "2 天 1 小时");
    }
}
