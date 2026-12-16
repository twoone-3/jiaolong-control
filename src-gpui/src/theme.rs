//! Pure-black flat palette used by the new Rust shell (mirrors the WPF shell).

use gpui_kit::*;

pub const PAGE: u32 = 0x0A0A0A;
pub const SURFACE: u32 = 0x0D0D0D;
pub const CARD: u32 = 0x151515;
pub const CARD_ALT: u32 = 0x191919;
pub const CONTROL: u32 = 0x1F1F1F;
pub const BORDER: u32 = 0x2A2A2A;
pub const DIVIDER: u32 = 0x1E1E1E;
pub const TEXT: u32 = 0xF2F2F2;
pub const SECONDARY: u32 = 0xA6A6A6;
pub const MUTED: u32 = 0x6E6E6E;
pub const ACCENT: u32 = 0x4CC2FF;
pub const SUCCESS: u32 = 0x4ADE80;
pub const WARN: u32 = 0xFFB454;
pub const DANGER: u32 = 0xFF5252;
pub const VIOLET: u32 = 0xA78BFA;

pub fn c(hex: u32) -> Rgba {
    rgb(hex)
}

/// Converts a view-logic color into a GPUI color.
pub fn mode_color(value: jlc_view_logic::Rgb) -> Rgba {
    rgb(((value.0 as u32) << 16) | ((value.1 as u32) << 8) | value.2 as u32)
}

pub fn mode_tint(value: jlc_view_logic::Rgb) -> Rgba {
    mode_color(value).opacity(0.16)
}

pub const FONT: &str = "Microsoft YaHei UI";

pub fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(20.))
        .bg(c(CARD))
        .border_1()
        .border_color(c(BORDER))
        .rounded(px(2.))
}
