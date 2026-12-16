//! Fluent 2.0 inspired slate + acrylic palette.
//!
//! Main background `#13161C`, cards `#1C212B` with a 1px translucent light
//! border (`rgba(255,255,255,0.08)`) and 12px radius. Only two accent colors
//! exist: electric cyan `#00E5FF` and amber `#FF9100` (reserved for the
//! performance mode and high-temperature warnings).

use gpui_kit::*;

pub const PAGE: u32 = 0x13161C;
pub const RAIL: u32 = 0x0F1218;
pub const CARD: u32 = 0x1C212B;
pub const CARD_ALT: u32 = 0x222935;
pub const TEXT: u32 = 0xE9EFF8;
pub const SECONDARY: u32 = 0x98A6BA;
pub const MUTED: u32 = 0x64718A;
pub const CYAN: u32 = 0x00E5FF;
pub const AMBER: u32 = 0xFF9100;
pub const ON_ACCENT: u32 = 0x081118;

pub const FONT: &str = "Microsoft YaHei UI";
pub const NUM_FONT: &str = "Bahnschrift";
pub const RADIUS: f32 = 12.0;
pub const RADIUS_SMALL: f32 = 8.0;

pub fn c(hex: u32) -> Rgba {
    rgb(hex)
}

pub fn white(alpha: f32) -> Rgba {
    rgb(0xFFFFFF).opacity(alpha)
}

pub fn page() -> Rgba {
    c(PAGE)
}

pub fn rail() -> Rgba {
    c(RAIL)
}

pub fn card_fill() -> Rgba {
    c(CARD).opacity(0.9)
}

pub fn card_alt() -> Rgba {
    c(CARD_ALT)
}

/// 1px translucent light border used on cards (`rgba(255,255,255,0.08)`).
pub fn border() -> Rgba {
    white(0.08)
}

pub fn divider() -> Rgba {
    white(0.06)
}

pub fn text() -> Rgba {
    c(TEXT)
}

pub fn secondary() -> Rgba {
    c(SECONDARY)
}

pub fn muted() -> Rgba {
    c(MUTED)
}

pub fn accent() -> Rgba {
    c(CYAN)
}

pub fn amber() -> Rgba {
    c(AMBER)
}

pub fn on_accent() -> Rgba {
    c(ON_ACCENT)
}

pub fn radius() -> f32 {
    RADIUS
}

pub fn radius_small() -> f32 {
    RADIUS_SMALL
}

pub fn font() -> &'static str {
    FONT
}

/// Sans-serif technical font with tabular figures for hardware readings.
pub fn numeric_font() -> &'static str {
    NUM_FONT
}

/// Standard Bento card container: `#1C212B`, 1px white-8% border, 12px radius.
pub fn panel() -> Div {
    div()
        .flex()
        .flex_col()
        .p(px(20.))
        .bg(card_fill())
        .border_1()
        .border_color(border())
        .rounded(px(RADIUS))
}
