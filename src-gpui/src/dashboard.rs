//! Fluent 2.0 slate + acrylic Bento dashboard.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::{Icon, Sizable, Size, TitleBar};
use gpui_kit::*;
use jlc_app::{
    AppSettings, CustomValues, GPU_CLOCK_DEFAULT, GPU_CLOCK_MAX, GPU_CLOCK_MIN, SPPT_MAX, SPPT_MIN,
    Sampler, Snapshot, TEMP_WALL_MAX, TEMP_WALL_MIN, spl_range,
};
use jlc_core::{AcType, PowerSource, SystemMode};
use jlc_view_logic::{self as vl, ModeId, ModeSpec};

use crate::theme;

#[derive(Clone, Copy, PartialEq, Eq)]
enum NoticeKind {
    Info,
    Success,
    Error,
}

struct Notice {
    kind: NoticeKind,
    text: String,
}

impl Notice {
    fn info(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Info,
            text: text.into(),
        }
    }

    fn success(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Success,
            text: text.into(),
        }
    }

    fn error(text: impl Into<String>) -> Self {
        Self {
            kind: NoticeKind::Error,
            text: text.into(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Overview,
    Custom,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CustomField {
    TempWall,
    Spl,
    Sppt,
    GpuClock,
}

pub struct Dashboard {
    sampler: Sampler,
    snapshot: Arc<Snapshot>,
    notice: Option<Notice>,
    notice_seq: u64,
    page: Page,
    settings: AppSettings,
    draft: CustomValues,
}

impl Dashboard {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let settings = AppSettings::load();
        let draft = settings.custom;
        let sampler = Sampler::start(settings.interval());
        let snapshot = sampler.latest();

        // Mirror the latest immutable snapshot into the view at 2 Hz. The
        // sampler thread itself polls at the configured interval.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let next = this.sampler.latest();
                    if next.sampled_at_unix_ms != this.snapshot.sampled_at_unix_ms {
                        this.snapshot = next;
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();

        Self {
            sampler,
            snapshot,
            notice: None,
            notice_seq: 0,
            page: Page::Overview,
            settings,
            draft,
        }
    }

    // ------------------------------------------------------------------
    // feedback + navigation
    // ------------------------------------------------------------------

    fn set_notice(&mut self, notice: Notice, cx: &mut Context<Self>) {
        self.notice = Some(notice);
        self.notice_seq = self.notice_seq.wrapping_add(1);
        let seq = self.notice_seq;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            let _ = this.update(cx, |this, cx| {
                if this.notice_seq == seq {
                    this.notice = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn switch_mode(&mut self, id: ModeId, cx: &mut Context<Self>) {
        let Some(mode) = system_mode_for(id) else {
            // Custom tuning lives on its own page; the mode tile only opens it.
            if self.page != Page::Custom {
                self.page = Page::Custom;
                cx.notify();
            }
            return;
        };
        let title = vl::mode_spec(id).title_zh;
        if !self.snapshot.is_custom_active() && self.snapshot.vendor.mode == Some(mode) {
            self.set_notice(Notice::info(format!("当前已经是{title}")), cx);
            return;
        }
        match self.sampler.set_system_mode(mode) {
            Ok(()) => {
                self.snapshot = self.sampler.latest();
                self.set_notice(Notice::success(format!("已切换到{title}")), cx);
            }
            Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
        }
    }

    fn active_mode(&self) -> Option<ModeId> {
        if self.snapshot.is_custom_active() {
            return Some(ModeId::Custom);
        }
        self.snapshot.vendor.mode.map(|mode| match mode {
            SystemMode::Performance => ModeId::Performance,
            SystemMode::Balance => ModeId::Balance,
            SystemMode::Quiet => ModeId::Quiet,
        })
    }

    /// WMI returns `WBEM_E_ACCESS_DENIED` (0x80041003) when the vendor ACPI
    /// interface is present but the process is not elevated.
    fn vendor_error_is_access_denied(&self) -> bool {
        self.snapshot
            .vendor
            .error
            .as_deref()
            .map(|err| {
                err.contains("0x80041003") || err.to_ascii_lowercase().contains("access denied")
            })
            .unwrap_or(false)
    }

    fn vendor_label(&self) -> String {
        if self.snapshot.is_loading() {
            return "正在连接硬件…".to_string();
        }
        if self.snapshot.is_vendor_available() {
            "ACPI-WMI 已连接".to_string()
        } else if self.vendor_error_is_access_denied() {
            "需要管理员权限".to_string()
        } else {
            "仅系统遥测".to_string()
        }
    }

    fn vendor_dot(&self) -> Rgba {
        if self.snapshot.is_vendor_available() {
            theme::accent()
        } else {
            theme::muted()
        }
    }

    // ------------------------------------------------------------------
    // custom tuning state
    // ------------------------------------------------------------------

    fn clamp_values(&self, mut values: CustomValues) -> CustomValues {
        let (spl_min, spl_max) = spl_range(&self.snapshot.host.cpu_brand);
        values.temp_wall = values.temp_wall.clamp(TEMP_WALL_MIN, TEMP_WALL_MAX);
        values.spl = values.spl.clamp(spl_min, spl_max);
        values.sppt = values.sppt.clamp(SPPT_MIN, SPPT_MAX);
        values.gpu_core_clock = values.gpu_core_clock.clamp(GPU_CLOCK_MIN, GPU_CLOCK_MAX);
        values
    }

    fn clamped_draft(&self) -> CustomValues {
        self.clamp_values(self.draft)
    }

    fn default_values(&self) -> CustomValues {
        let (spl_min, _) = spl_range(&self.snapshot.host.cpu_brand);
        CustomValues {
            temp_wall: 89,
            spl: if spl_min >= 95 { 101 } else { 82 },
            sppt: 105,
            gpu_core_clock: GPU_CLOCK_DEFAULT,
        }
    }

    fn store_draft(&mut self, values: CustomValues, cx: &mut Context<Self>) {
        let values = self.clamp_values(values);
        self.draft = values;
        self.settings.custom = values;
        let _ = self.settings.save();
        cx.notify();
    }

    fn step_custom(&mut self, field: CustomField, delta: i32, cx: &mut Context<Self>) {
        let current = self.clamped_draft();
        let (spl_min, spl_max) = spl_range(&self.snapshot.host.cpu_brand);
        let next = match field {
            CustomField::TempWall => {
                let mut next = current;
                next.temp_wall = step_u8(current.temp_wall, delta, TEMP_WALL_MIN, TEMP_WALL_MAX);
                next
            }
            CustomField::Spl => {
                let mut next = current;
                next.spl = step_u8(current.spl, delta, spl_min, spl_max);
                next
            }
            CustomField::Sppt => {
                let mut next = current;
                next.sppt = step_u8(current.sppt, delta, SPPT_MIN, SPPT_MAX);
                next
            }
            CustomField::GpuClock => {
                let mut next = current;
                next.gpu_core_clock =
                    step_u16(current.gpu_core_clock, delta, GPU_CLOCK_MIN, GPU_CLOCK_MAX);
                next
            }
        };
        if next == self.clamped_draft() {
            return;
        }

        if self.snapshot.is_custom_active() {
            match self.sampler.update_custom(next) {
                Ok(()) => {
                    self.draft = next;
                    self.settings.custom = next;
                    let _ = self.settings.save();
                    self.snapshot = self.sampler.latest();
                    self.set_notice(Notice::success("已更新自定义参数"), cx);
                }
                Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
            }
        } else {
            self.store_draft(next, cx);
        }
    }

    fn apply_custom(&mut self, cx: &mut Context<Self>) {
        let values = self.clamped_draft();
        let active = self.snapshot.is_custom_active();
        let result = if active {
            self.sampler.update_custom(values)
        } else {
            self.sampler.enter_custom(values)
        };
        match result {
            Ok(()) => {
                self.draft = values;
                self.settings.custom = values;
                let _ = self.settings.save();
                self.snapshot = self.sampler.latest();
                let message = if active {
                    "已应用自定义参数"
                } else {
                    "已进入自定义模式"
                };
                self.set_notice(Notice::success(message), cx);
            }
            Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
        }
    }

    fn leave_custom(&mut self, cx: &mut Context<Self>) {
        match self.sampler.leave_custom() {
            Ok(()) => {
                self.snapshot = self.sampler.latest();
                self.set_notice(Notice::success("已退出自定义模式并恢复默认显卡时钟"), cx);
            }
            Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
        }
    }

    fn reset_custom(&mut self, cx: &mut Context<Self>) {
        let values = self.default_values();
        if self.snapshot.is_custom_active() {
            match self.sampler.update_custom(values) {
                Ok(()) => {
                    self.draft = values;
                    self.settings.custom = values;
                    let _ = self.settings.save();
                    self.snapshot = self.sampler.latest();
                    self.set_notice(Notice::success("已恢复默认自定义参数"), cx);
                }
                Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
            }
        } else {
            self.store_draft(values, cx);
            self.set_notice(Notice::info("已恢复默认参数（尚未应用）"), cx);
        }
    }

    // ------------------------------------------------------------------
    // shell chrome
    // ------------------------------------------------------------------

    fn title_bar(&self) -> TitleBar {
        let current = self.active_mode().map(vl::mode_spec);
        let mode_accent = current
            .map(|spec| mode_color(spec.id))
            .unwrap_or_else(theme::muted);
        let mode_label = current
            .map(|spec| spec.title_zh.to_string())
            .unwrap_or_else(|| "固件未连接".to_string());

        TitleBar::new()
            .bg(theme::page())
            .border_color(theme::divider())
            .text_color(theme::text())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .pr(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(22.))
                                    .rounded(px(7.))
                                    .bg(theme::accent().opacity(0.14))
                                    .border_1()
                                    .border_color(theme::accent().opacity(0.4))
                                    .child(
                                        Icon::new(IconName::Zap)
                                            .with_size(Size::Size(px(13.)))
                                            .text_color(theme::accent()),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        Label::new("蛟龙控制中心")
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(theme::text()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(7.))
                                            .text_color(theme::muted())
                                            .child("JIAOLONG 16 PRO · CONTROL CENTER"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(chip_with_dot(mode_label, mode_accent, mode_accent))
                            .child(chip_with_dot(
                                self.vendor_label(),
                                self.vendor_dot(),
                                theme::secondary(),
                            )),
                    ),
            )
    }

    fn rail(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .w(px(64.))
            .h_full()
            .flex_shrink_0()
            .bg(theme::rail())
            .border_r_1()
            .border_color(theme::divider())
            .py(px(14.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(self.rail_button(
                        "rail-overview",
                        IconName::LayoutDashboard,
                        "概览",
                        self.page == Page::Overview,
                        Some(Page::Overview),
                        None,
                        cx,
                    ))
                    .child(self.rail_button(
                        "rail-custom",
                        IconName::SlidersHorizontal,
                        "自定义调参",
                        self.page == Page::Custom,
                        Some(Page::Custom),
                        None,
                        cx,
                    ))
                    .child(self.rail_button(
                        "rail-fan",
                        IconName::Fan,
                        "风扇曲线",
                        false,
                        None,
                        Some("风扇曲线将在后续版本接入"),
                        cx,
                    ))
                    .child(self.rail_button(
                        "rail-settings",
                        IconName::Settings,
                        "设置",
                        false,
                        None,
                        Some("设置页将在后续版本接入"),
                        cx,
                    )),
            )
            .child(
                div()
                    .text_size(px(7.5))
                    .text_color(theme::muted())
                    .child("v0.4"),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn rail_button(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        active: bool,
        target: Option<Page>,
        notice: Option<&'static str>,
        cx: &mut Context<Self>,
    ) -> Div {
        let tint = if active {
            theme::accent()
        } else {
            theme::secondary()
        };
        let inner = Button::new(id)
            .ghost()
            .tooltip(label)
            .p(px(0.))
            .size(px(40.))
            .child(
                Icon::new(icon)
                    .with_size(Size::Size(px(19.)))
                    .text_color(tint),
            );
        let inner = match (target, notice) {
            (Some(page), _) if !active => {
                inner.on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                    if this.page != page {
                        this.page = page;
                        cx.notify();
                    }
                }))
            }
            (None, Some(message)) => {
                inner.on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                    this.set_notice(Notice::info(message), cx);
                }))
            }
            _ => inner,
        };
        let wrap = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(40.))
            .rounded(px(theme::radius_small()));
        if active {
            wrap.bg(theme::accent().opacity(0.14))
                .border_1()
                .border_color(theme::accent().opacity(0.35))
                .child(inner)
        } else {
            wrap.child(inner)
        }
    }

    fn page_header(&self) -> Div {
        let host = &self.snapshot.host;
        let power = self.snapshot.telemetry.power;
        let subtitle = match self.page {
            Page::Overview => {
                if host.hostname.is_empty() && host.os_name.is_empty() {
                    "正在读取系统信息…".to_string()
                } else if host.os_version.is_empty() {
                    format!("{} · {}", host.hostname, host.os_name)
                } else {
                    format!("{} · {} {}", host.hostname, host.os_name, host.os_version)
                }
            }
            Page::Custom => "CPU 温度墙 · 功耗墙 · 显卡核心时钟".to_string(),
        };
        let title = match self.page {
            Page::Overview => "概览",
            Page::Custom => "自定义调参",
        };
        let (power_text, power_dot) = match power.source {
            PowerSource::Ac => (
                match power.battery_percent {
                    Some(percent) => format!("交流电源 · 电池 {percent}%"),
                    None => "交流电源".to_string(),
                },
                theme::accent(),
            ),
            PowerSource::Battery => (
                match power.battery_percent {
                    Some(percent) => format!("电池供电 · {percent}%"),
                    None => "电池供电".to_string(),
                },
                theme::secondary(),
            ),
            PowerSource::Unknown => ("电源未知".to_string(), theme::muted()),
        };

        div()
            .flex()
            .items_end()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(theme::secondary())
                            .child(subtitle),
                    ),
            )
            .child(chip_with_dot(power_text, power_dot, theme::secondary()))
    }

    fn render_inner(&mut self, cx: &mut Context<Self>) -> Div {
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(20.))
            .child(self.page_header());
        if let Some(notice) = &self.notice {
            content = content.child(notice_banner(notice));
        }
        match self.page {
            Page::Overview => content
                .child(self.overview_row_one())
                .child(self.overview_row_two(cx))
                .child(self.device_bar()),
            Page::Custom => {
                let tiles = self.custom_tiles(cx);
                let actions = self.custom_actions(cx);
                content
                    .child(tiles)
                    .child(actions)
                    .child(self.custom_summary())
            }
        }
    }
}

impl Dashboard {
    fn overview_row_one(&self) -> Div {
        div()
            .flex()
            .gap(px(14.))
            .items_stretch()
            .child(self.cpu_card().flex_1())
            .child(self.gpu_card().flex_1())
            .child(self.fan_card().w(px(296.)).flex_shrink_0())
    }

    fn overview_row_two(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(14.))
            .items_stretch()
            .child(self.modes_card(cx).flex_1())
            .child(self.memory_card().w(px(246.)).flex_shrink_0())
            .child(self.storage_card().w(px(232.)).flex_shrink_0())
    }

    fn cpu_card(&self) -> Div {
        let t = &self.snapshot.telemetry;
        let host = &self.snapshot.host;
        let usage = t.cpu_usage_percent.clamp(0.0, 100.0);
        let temp = self.snapshot.vendor.cpu_temp_c;
        let hot = temp.map(|v| v >= 90).unwrap_or(false);
        let temp_color = if hot { theme::amber() } else { theme::text() };
        let brand = if host.cpu_brand.is_empty() {
            "正在读取处理器型号…".to_string()
        } else {
            host.cpu_brand.clone()
        };

        theme::panel()
            .child(panel_header(
                IconName::Cpu,
                "处理器",
                "PROCESSOR",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .mt(px(16.))
                    .child(ring_gauge(
                        "cpu-ring",
                        Some(usage),
                        theme::accent(),
                        vl::format_percent(usage),
                        "使用率",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .flex_1()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::secondary())
                                    .child(brand),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap(px(22.))
                                    .child(metric_block(
                                        "频率",
                                        format!("{:.2}", t.cpu_frequency_mhz as f32 / 1000.0),
                                        "GHz",
                                        theme::text(),
                                    ))
                                    .child(metric_block(
                                        "温度",
                                        temp.map(|v| v.to_string())
                                            .unwrap_or_else(|| "—".to_string()),
                                        "°C",
                                        temp_color,
                                    ))
                                    .child(metric_block(
                                        "线程",
                                        host.logical_cores.to_string(),
                                        "线程",
                                        theme::text(),
                                    )),
                            )
                            .child(thin_bar(usage / 100.0, theme::accent()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(9.))
                                            .text_color(theme::muted())
                                            .child(core_label(host)),
                                    )
                                    .child(
                                        div().text_size(px(9.)).text_color(theme::muted()).child(
                                            if self.snapshot.is_vendor_available() {
                                                "固件传感器"
                                            } else {
                                                "系统遥测"
                                            },
                                        ),
                                    ),
                            ),
                    ),
            )
    }

    fn gpu_card(&self) -> Div {
        let t = &self.snapshot.telemetry;
        let host = &self.snapshot.host;
        let gpu = &t.gpu;
        let usage = gpu.utilization_percent;
        let temp = gpu.temperature_c;
        let hot = temp.map(|v| v >= 85).unwrap_or(false);
        let temp_color = if hot { theme::amber() } else { theme::text() };
        let name = gpu
            .name
            .clone()
            .or_else(|| host.gpu_name.clone())
            .unwrap_or_else(|| "未检测到 NVIDIA 显卡".to_string());

        let vram_fraction = match (gpu.memory_used_bytes, gpu.memory_total_bytes) {
            (Some(used), Some(total)) if total > 0 => used as f32 / total as f32,
            _ => 0.0,
        };
        let vram_text = match (gpu.memory_used_bytes, gpu.memory_total_bytes) {
            (Some(used), Some(total)) => {
                format!("{} / {} GB", vl::format_gb(used), vl::format_gb(total))
            }
            _ => "—".to_string(),
        };
        let clock_text = gpu
            .clock_mhz
            .map(|mhz| format!("{:.2}", mhz as f32 / 1000.0))
            .unwrap_or_else(|| "—".to_string());
        let power_text = gpu
            .power_watts
            .map(|w| format!("{w:.1}"))
            .unwrap_or_else(|| "—".to_string());

        theme::panel()
            .child(panel_header(
                IconName::Monitor,
                "显卡",
                "GRAPHICS",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .mt(px(16.))
                    .child(ring_gauge(
                        "gpu-ring",
                        usage,
                        theme::accent(),
                        usage
                            .map(vl::format_percent)
                            .unwrap_or_else(|| "—".to_string()),
                        "使用率",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .flex_1()
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(10.5))
                                    .text_color(theme::secondary())
                                    .child(name),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_end()
                                    .gap(px(20.))
                                    .child(metric_block(
                                        "温度",
                                        temp.map(|v| v.to_string())
                                            .unwrap_or_else(|| "—".to_string()),
                                        "°C",
                                        temp_color,
                                    ))
                                    .child(metric_block("功耗", power_text, "W", theme::text()))
                                    .child(metric_block("核心", clock_text, "GHz", theme::text())),
                            )
                            .child(thin_bar(vram_fraction, theme::accent()))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(9.))
                                            .text_color(theme::muted())
                                            .child("显存"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(9.))
                                            .text_color(theme::secondary())
                                            .child(vram_text),
                                    ),
                            ),
                    ),
            )
    }

    fn fan_card(&self) -> Div {
        let v = &self.snapshot.vendor;
        let cpu_fan = v.cpu_fan_rpm;
        let fan_percent = cpu_fan.map(|rpm| (rpm as f32 / 60.0).clamp(0.0, 100.0));
        let gpu_fan = v
            .gpu_fan_rpm
            .map(|rpm| format!("{rpm} RPM"))
            .unwrap_or_else(|| "—".to_string());
        let max_fan = v
            .max_fan_level
            .map(|level| format!("{level} 档"))
            .unwrap_or_else(|| "—".to_string());

        theme::panel()
            .child(panel_header(IconName::Fan, "风扇", "FANS", theme::accent()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .mt(px(16.))
                    .child(ring_gauge(
                        "fan-ring",
                        fan_percent,
                        theme::accent(),
                        cpu_fan
                            .map(|rpm| rpm.to_string())
                            .unwrap_or_else(|| "—".to_string()),
                        "CPU RPM",
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(12.))
                            .flex_1()
                            .child(metric_row("GPU 风扇", gpu_fan))
                            .child(metric_row("上限", max_fan))
                            .child(div().text_size(px(8.5)).text_color(theme::muted()).child(
                                if v.available {
                                    "固件每 3 秒刷新"
                                } else {
                                    "需要管理员权限"
                                },
                            )),
                    ),
            )
    }

    fn modes_card(&self, cx: &mut Context<Self>) -> Div {
        let current = self.active_mode();
        let specs = vl::modes();
        let right = match current {
            Some(id) => {
                let spec = vl::mode_spec(id);
                chip_with_dot(spec.title_zh.to_string(), mode_color(id), mode_color(id))
            }
            None => chip_with_dot("固件未连接".to_string(), theme::muted(), theme::muted()),
        };

        theme::panel()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(panel_header(
                        IconName::Zap,
                        "性能模式",
                        "PERFORMANCE MODE",
                        theme::accent(),
                    ))
                    .child(right),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(10.))
                    .mt(px(16.))
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(self.mode_tile(specs[0], current, cx))
                            .child(self.mode_tile(specs[1], current, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(10.))
                            .child(self.mode_tile(specs[2], current, cx))
                            .child(self.mode_tile(specs[3], current, cx)),
                    ),
            )
            .child(
                div()
                    .mt(px(12.))
                    .text_size(px(9.))
                    .text_color(theme::muted())
                    .child("点击切换固件模式；自定义模式进入调参页 · 需要管理员权限与电源适配器（USB-C 不支持切换）"),
            )
    }

    fn mode_tile(
        &self,
        spec: ModeSpec,
        current: Option<ModeId>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = Some(spec.id) == current;
        let accent = mode_color(spec.id);
        let icon = mode_icon(spec.id);
        let bg = if selected {
            accent.opacity(0.12)
        } else {
            theme::white(0.03)
        };
        let border = if selected {
            accent.opacity(0.55)
        } else {
            theme::white(0.06)
        };
        let label_color = if selected { accent } else { theme::text() };
        let icon_color = if selected || spec.id == ModeId::Performance {
            accent
        } else {
            theme::secondary()
        };
        let icon_bg = if selected {
            accent.opacity(0.18)
        } else {
            theme::white(0.05)
        };

        let tile = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .flex_1()
            .h(px(68.))
            .px(px(14.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .rounded(px(10.))
            .id(spec.title_en)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(34.))
                    .rounded(px(9.))
                    .bg(icon_bg)
                    .child(
                        Icon::new(icon)
                            .with_size(Size::Size(px(17.)))
                            .text_color(icon_color),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w(px(0.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(label_color)
                            .child(spec.title_zh),
                    )
                    .child(
                        div()
                            .text_size(px(8.5))
                            .text_color(theme::muted())
                            .child(spec.description_zh),
                    ),
            );
        let tile = if selected {
            tile.child(div().size(px(6.)).rounded_full().bg(accent))
        } else {
            tile.child(div().size(px(6.)).rounded_full().bg(theme::white(0.08)))
        };

        let id = spec.id;
        tile.cursor_pointer()
            .hover(move |style| style.border_color(accent.opacity(0.5)))
            .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                this.switch_mode(id, cx);
            }))
    }

    fn memory_card(&self) -> Div {
        let t = &self.snapshot.telemetry;
        let percent = t.memory_percent();

        theme::panel()
            .p(px(18.))
            .justify_between()
            .child(panel_header(
                IconName::MemoryStick,
                "内存",
                "MEMORY",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .mt(px(16.))
                    .child(
                        div()
                            .font_family(theme::numeric_font())
                            .text_size(px(30.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(vl::format_percent(percent)),
                    )
                    .child(
                        div()
                            .pb(px(4.))
                            .text_size(px(9.5))
                            .text_color(theme::secondary())
                            .child(format!("{} GB", vl::format_gb(t.memory_total_bytes))),
                    ),
            )
            .child(
                div()
                    .mt(px(10.))
                    .child(thin_bar(percent / 100.0, theme::accent())),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(9.5))
                    .text_color(theme::secondary())
                    .child(format!(
                        "已用 {} GB · 可用 {} GB",
                        vl::format_gb(t.memory_used_bytes),
                        vl::format_gb(t.memory_total_bytes.saturating_sub(t.memory_used_bytes))
                    )),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(9.))
                    .text_color(theme::muted())
                    .child(format!("交换 {}", vl::format_gb(t.swap_total_bytes))),
            )
    }

    fn storage_card(&self) -> Div {
        let disk = self.snapshot.telemetry.primary_disk.clone();
        let percent = disk.as_ref().map(|d| d.used_percent()).unwrap_or(0.0);

        theme::panel()
            .p(px(18.))
            .justify_between()
            .child(panel_header(
                IconName::HardDrive,
                "存储",
                "STORAGE",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .mt(px(16.))
                    .child(
                        div()
                            .font_family(theme::numeric_font())
                            .text_size(px(30.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(match &disk {
                                Some(_) => vl::format_percent(percent),
                                None => "—".to_string(),
                            }),
                    )
                    .child(
                        div()
                            .pb(px(4.))
                            .text_size(px(9.5))
                            .text_color(theme::secondary())
                            .child(match &disk {
                                Some(d) => format!("可用 {} GB", vl::format_gb(d.available_bytes)),
                                None => "未检测到磁盘".to_string(),
                            }),
                    ),
            )
            .child(
                div()
                    .mt(px(10.))
                    .child(thin_bar(percent / 100.0, theme::accent())),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(9.5))
                    .text_color(theme::secondary())
                    .child(match &disk {
                        Some(d) => format!("总容量 {} GB", vl::format_gb(d.total_bytes)),
                        None => "—".to_string(),
                    }),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(9.))
                    .text_color(theme::muted())
                    .child(match &disk {
                        Some(d) => format!("{} · {}", d.mount_point, d.file_system),
                        None => "—".to_string(),
                    }),
            )
    }

    fn device_bar(&self) -> Div {
        let host = &self.snapshot.host;
        let t = &self.snapshot.telemetry;
        let os = if host.os_name.is_empty() && host.os_version.is_empty() {
            "—".to_string()
        } else if host.os_version.is_empty() {
            host.os_name.clone()
        } else {
            format!("{} {}", host.os_name, host.os_version)
        };
        let hostname = if host.hostname.is_empty() {
            "—".to_string()
        } else {
            host.hostname.clone()
        };
        let power = match (
            self.snapshot.telemetry.power.source,
            t.power.battery_percent,
        ) {
            (PowerSource::Ac, Some(percent)) => format!("交流电源 · 电池 {percent}%"),
            (PowerSource::Ac, None) => "交流电源".to_string(),
            (PowerSource::Battery, Some(percent)) => format!("电池供电 · {percent}%"),
            (PowerSource::Battery, None) => "电池供电".to_string(),
            (PowerSource::Unknown, _) => "—".to_string(),
        };
        let adapter = match self.snapshot.vendor.ac_type {
            Some(AcType::TypeC) => " · USB-C",
            Some(AcType::CircularJack) => " · 圆口",
            None => "",
        };

        theme::panel().p(px(14.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(18.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            Icon::new(IconName::Laptop)
                                .with_size(Size::Size(px(17.)))
                                .text_color(theme::accent()),
                        )
                        .child(device_item("系统", os)),
                )
                .child(v_divider())
                .child(device_item("主机名", hostname))
                .child(v_divider())
                .child(device_item("运行时间", vl::format_uptime(t.uptime_secs)))
                .child(v_divider())
                .child(device_item("供电", format!("{power}{adapter}")))
                .child(v_divider())
                .child(device_item("版本", "JiaoLong Control v0.4.0".to_string())),
        )
    }

    // ------------------------------------------------------------------
    // custom page
    // ------------------------------------------------------------------

    fn custom_tiles(&self, cx: &mut Context<Self>) -> Div {
        let values = self.clamped_draft();
        let (spl_min, spl_max) = spl_range(&self.snapshot.host.cpu_brand);

        div()
            .flex()
            .gap(px(14.))
            .items_stretch()
            .child(self.custom_tile(
                CustomField::TempWall,
                IconName::Thermometer,
                "CPU 温度墙",
                "TEMP WALL",
                format!("{}", values.temp_wall),
                "℃",
                u32::from(TEMP_WALL_MIN),
                u32::from(TEMP_WALL_MAX),
                u32::from(values.temp_wall),
                cx,
            ))
            .child(self.custom_tile(
                CustomField::Spl,
                IconName::PlugZap,
                "长时功耗墙 SPL",
                "SPL",
                format!("{}", values.spl),
                "W",
                u32::from(spl_min),
                u32::from(spl_max),
                u32::from(values.spl),
                cx,
            ))
            .child(self.custom_tile(
                CustomField::Sppt,
                IconName::Bolt,
                "短时功耗墙 SPPT",
                "SPPT",
                format!("{}", values.sppt),
                "W",
                u32::from(SPPT_MIN),
                u32::from(SPPT_MAX),
                u32::from(values.sppt),
                cx,
            ))
            .child(self.custom_tile(
                CustomField::GpuClock,
                IconName::Gauge,
                "显卡核心时钟偏移",
                "GPU CLOCK",
                format!("{}", values.gpu_core_clock),
                "MHz",
                u32::from(GPU_CLOCK_MIN),
                u32::from(GPU_CLOCK_MAX),
                u32::from(values.gpu_core_clock),
                cx,
            ))
    }

    #[allow(clippy::too_many_arguments)]
    fn custom_tile(
        &self,
        field: CustomField,
        icon: IconName,
        label: &'static str,
        kicker: &'static str,
        value_text: String,
        unit: &'static str,
        min: u32,
        max: u32,
        value: u32,
        cx: &mut Context<Self>,
    ) -> Div {
        let fraction = if max > min {
            value.saturating_sub(min) as f32 / (max - min) as f32
        } else {
            0.0
        };

        div()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(10.))
            .flex_1()
            .min_h(px(196.))
            .p(px(18.))
            .bg(theme::card_fill())
            .border_1()
            .border_color(theme::border())
            .rounded(px(theme::radius()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        Icon::new(icon)
                            .with_size(Size::Size(px(15.)))
                            .text_color(theme::accent()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text())
                            .child(label),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(8.))
                            .text_color(theme::muted())
                            .child(kicker),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(4.))
                            .child(
                                div()
                                    .font_family(theme::numeric_font())
                                    .text_size(px(30.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .child(value_text),
                            )
                            .child(
                                div()
                                    .pb(px(5.))
                                    .text_size(px(10.))
                                    .text_color(theme::secondary())
                                    .child(unit),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(self.step_button(kicker, "minus", field, -1, cx))
                            .child(self.step_button(kicker, "plus", field, 1, cx)),
                    ),
            )
            .child(thin_bar(fraction, theme::accent()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(theme::muted())
                            .child(format!("范围 {min}–{max} {unit} · 步进 1")),
                    )
                    .child(
                        div()
                            .text_size(px(8.5))
                            .text_color(theme::muted())
                            .child(step_hint(kicker)),
                    ),
            )
    }

    fn step_button(
        &self,
        kicker: &'static str,
        kind: &'static str,
        field: CustomField,
        delta: i32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let icon = if delta < 0 {
            IconName::Minus
        } else {
            IconName::Plus
        };
        div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.))
            .bg(theme::white(0.04))
            .border_1()
            .border_color(theme::white(0.07))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(|style| style.border_color(theme::accent().opacity(0.7)))
            .child(
                Icon::new(icon)
                    .with_size(Size::Size(px(12.)))
                    .text_color(theme::secondary()),
            )
            .id(SharedString::from(format!("step-{kicker}-{kind}")))
            .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                this.step_custom(field, delta, cx);
            }))
    }

    fn custom_summary(&self) -> Div {
        let values = self.clamped_draft();
        let active = self.snapshot.is_custom_active();
        let accent = if active {
            theme::accent()
        } else {
            theme::muted()
        };
        let summary = if active {
            format!(
                "温度墙 {}℃ · SPL {}W · SPPT {}W · GPU {}MHz",
                values.temp_wall, values.spl, values.sppt, values.gpu_core_clock
            )
        } else {
            "自定义模式未启用，当前使用固件性能模式".to_string()
        };

        theme::panel().p(px(14.)).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .child(
                            Icon::new(IconName::Activity)
                                .with_size(Size::Size(px(16.)))
                                .text_color(accent),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(px(2.))
                                .child(
                                    div()
                                        .text_size(px(8.5))
                                        .text_color(theme::muted())
                                        .child("当前配置"),
                                )
                                .child(
                                    div()
                                        .font_family(theme::numeric_font())
                                        .text_size(px(11.))
                                        .text_color(theme::text())
                                        .child(summary),
                                ),
                        ),
                )
                .child(chip_with_dot(
                    if active {
                        "已写入固件"
                    } else {
                        "未写入"
                    }
                    .to_string(),
                    accent,
                    if active {
                        theme::accent()
                    } else {
                        theme::secondary()
                    },
                )),
        )
    }

    fn custom_actions(&self, cx: &mut Context<Self>) -> Div {
        let active = self.snapshot.is_custom_active();
        let (status_text, status_color) = if active {
            (
                "自定义模式运行中：固件正在使用下方功耗配置",
                theme::accent(),
            )
        } else {
            (
                "尚未应用：点击右侧按钮后写入固件并进入自定义模式",
                theme::secondary(),
            )
        };
        let apply_label = if active {
            "应用更改"
        } else {
            "应用并进入自定义模式"
        };

        let apply = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .h(px(38.))
            .px(px(18.))
            .bg(theme::accent())
            .rounded(px(theme::radius_small()))
            .cursor_pointer()
            .hover(|style| style.bg(theme::accent().opacity(0.84)))
            .id("custom-apply")
            .child(
                Icon::new(IconName::Power)
                    .with_size(Size::Size(px(14.)))
                    .text_color(theme::on_accent()),
            )
            .child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::on_accent())
                    .child(apply_label),
            )
            .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.apply_custom(cx);
            }));

        let exit = div()
            .flex()
            .items_center()
            .justify_center()
            .gap(px(6.))
            .h(px(38.))
            .px(px(16.))
            .bg(theme::white(0.04))
            .border_1()
            .border_color(theme::white(0.08))
            .rounded(px(theme::radius_small()))
            .id("custom-leave")
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(if active {
                        theme::text()
                    } else {
                        theme::muted()
                    })
                    .child("退出自定义模式"),
            );
        let exit = if active {
            exit.cursor_pointer()
                .hover(|style| style.border_color(theme::amber().opacity(0.8)))
                .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
                    this.leave_custom(cx);
                }))
        } else {
            exit
        };

        let reset = div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(38.))
            .px(px(16.))
            .bg(theme::white(0.04))
            .border_1()
            .border_color(theme::white(0.08))
            .rounded(px(theme::radius_small()))
            .cursor_pointer()
            .hover(|style| style.border_color(theme::accent().opacity(0.7)))
            .id("custom-reset")
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::secondary())
                    .child("恢复默认"),
            )
            .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.reset_custom(cx);
            }));

        let control_card = theme::panel()
            .flex_1()
            .min_h(px(214.))
            .child(panel_header(
                IconName::SlidersHorizontal,
                "模式控制",
                "CONTROL",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .mt(px(16.))
                    .child(div().size(px(6.)).rounded_full().bg(status_color))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::secondary())
                            .child(status_text),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mt(px(18.))
                    .child(apply)
                    .child(exit)
                    .child(reset),
            )
            .child(
                div()
                    .mt(px(14.))
                    .text_size(px(9.))
                    .text_color(theme::muted())
                    .child("需要管理员权限、交流电源与非 USB-C 供电；参数会保存到本地配置。"),
            );

        let notes_card = theme::panel()
            .flex_1()
            .min_h(px(214.))
            .child(panel_header(
                IconName::Info,
                "调参说明",
                "NOTES",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .mt(px(14.))
                    .child(note_row(
                        "温度墙",
                        "44–100 ℃，限制 CPU 允许达到的最高温度。",
                    ))
                    .child(note_row(
                        "功耗墙",
                        "长时 SPL 按 CPU 型号（R7 75–85 W / R9 95–105 W）；短时 SPPT 105–120 W。",
                    ))
                    .child(note_row(
                        "显卡时钟",
                        "0–200 MHz，100 为默认值；运行时从程序目录加载 KaronOC.dll。",
                    ))
                    .child(note_row(
                        "退出行为",
                        "切换到其他模式或退出自定义模式时，会关闭自定义功耗并恢复默认显卡时钟。",
                    )),
            );

        div()
            .flex()
            .gap(px(14.))
            .items_stretch()
            .child(control_card)
            .child(notes_card)
    }
}

impl Render for Dashboard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = self.render_inner(cx);

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::page())
            .text_color(theme::text())
            .font_family(theme::font())
            .overflow_hidden()
            // Acrylic ambience: two very soft glows behind the translucent cards.
            .child(
                div()
                    .absolute()
                    .top(px(-260.))
                    .right(px(-120.))
                    .size(px(780.))
                    .rounded_full()
                    .bg(theme::accent().opacity(0.04)),
            )
            .child(
                div()
                    .absolute()
                    .bottom(px(-360.))
                    .left(px(120.))
                    .size(px(860.))
                    .rounded_full()
                    .bg(theme::white(0.018)),
            )
            .child(self.title_bar())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.rail(cx))
                    .child(
                        div()
                            .id("main-scroll")
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(0.))
                            .overflow_y_scroll()
                            .child(content),
                    ),
            )
    }
}

// ---------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------

fn mode_color(id: ModeId) -> Rgba {
    if id == ModeId::Performance {
        theme::amber()
    } else {
        theme::accent()
    }
}

fn mode_icon(id: ModeId) -> IconName {
    match id {
        ModeId::Performance => IconName::Rocket,
        ModeId::Balance => IconName::Gamepad2,
        ModeId::Quiet => IconName::Briefcase,
        ModeId::Custom => IconName::SlidersHorizontal,
    }
}

fn panel_header(icon: IconName, title: &'static str, kicker: &'static str, color: Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            Icon::new(icon)
                .with_size(Size::Size(px(16.)))
                .text_color(color),
        )
        .child(
            div()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(title),
        )
        .child(
            div()
                .text_size(px(8.))
                .text_color(theme::muted())
                .ml(px(2.))
                .child(kicker),
        )
}

fn chip_with_dot(label: String, dot: Rgba, text_color: Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(26.))
        .px(px(10.))
        .bg(theme::white(0.04))
        .border_1()
        .border_color(theme::white(0.07))
        .rounded(px(999.))
        .child(div().size(px(5.)).rounded_full().bg(dot))
        .child(
            div()
                .text_size(px(9.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(text_color)
                .child(label),
        )
}

fn ring_gauge(
    id: &'static str,
    value: Option<f32>,
    color: Rgba,
    big: String,
    caption: &'static str,
) -> Div {
    let mapped = value.unwrap_or(0.0).clamp(0.0, 100.0);
    let text_color = if value.is_some() {
        theme::text()
    } else {
        theme::muted()
    };
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(116.))
        .flex_shrink_0()
        .child(
            ProgressCircle::new(id)
                .value(mapped)
                .color(color)
                .with_size(Size::Size(px(152.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(1.))
                        .child(
                            div()
                                .font_family(theme::numeric_font())
                                .text_size(px(22.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_color)
                                .child(big),
                        )
                        .child(
                            div()
                                .text_size(px(8.))
                                .text_color(theme::muted())
                                .child(caption),
                        ),
                ),
        )
}

fn metric_block(label: &'static str, value: String, unit: &'static str, color: Rgba) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(8.5))
                .text_color(theme::muted())
                .child(label),
        )
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(3.))
                .child(
                    div()
                        .font_family(theme::numeric_font())
                        .text_size(px(16.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(value),
                )
                .child(
                    div()
                        .pb(px(2.))
                        .text_size(px(8.5))
                        .text_color(theme::muted())
                        .child(unit),
                ),
        )
}

fn metric_row(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .child(
            div()
                .text_size(px(9.5))
                .text_color(theme::muted())
                .child(label),
        )
        .child(
            div()
                .font_family(theme::numeric_font())
                .text_size(px(12.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text())
                .child(value),
        )
}

fn thin_bar(fraction: f32, color: Rgba) -> Div {
    let fraction = fraction.clamp(0.0, 1.0);
    div()
        .h(px(3.))
        .w_full()
        .bg(theme::white(0.07))
        .rounded(px(999.))
        .child(
            div()
                .h_full()
                .w(relative(fraction))
                .bg(color)
                .rounded(px(999.)),
        )
}

fn device_item(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(8.5))
                .text_color(theme::muted())
                .child(label),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text())
                .child(value),
        )
}

fn v_divider() -> Div {
    div()
        .w(px(1.))
        .h(px(26.))
        .bg(theme::white(0.06))
        .flex_shrink_0()
}

fn notice_banner(notice: &Notice) -> Div {
    let color = match notice.kind {
        NoticeKind::Info | NoticeKind::Success => theme::accent(),
        NoticeKind::Error => theme::amber(),
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(9.))
        .bg(theme::card_alt())
        .border_1()
        .border_color(color.opacity(0.35))
        .rounded(px(theme::radius_small()))
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(theme::text())
                .child(notice.text.clone()),
        )
}

fn note_row(label: &'static str, text: &'static str) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(14.))
        .child(
            div()
                .w(px(66.))
                .flex_shrink_0()
                .text_size(px(9.5))
                .text_color(theme::muted())
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(10.))
                .text_color(theme::secondary())
                .child(text),
        )
}

fn step_hint(kicker: &'static str) -> &'static str {
    match kicker {
        "TEMP WALL" => "建议 85–95",
        "SPL" => "R7 75–85",
        "SPPT" => "短时可高于 SPL",
        _ => "100 为默认",
    }
}

fn system_mode_for(id: ModeId) -> Option<SystemMode> {
    match id {
        ModeId::Performance => Some(SystemMode::Performance),
        ModeId::Balance => Some(SystemMode::Balance),
        ModeId::Quiet => Some(SystemMode::Quiet),
        ModeId::Custom => None,
    }
}

fn core_label(host: &jlc_core::HostInfo) -> String {
    match host.physical_cores {
        Some(physical) => format!("{physical} 核 / {} 线程", host.logical_cores),
        None => format!("{} 线程", host.logical_cores),
    }
}

fn step_u8(value: u8, delta: i32, min: u8, max: u8) -> u8 {
    (i32::from(value) + delta).clamp(i32::from(min), i32::from(max)) as u8
}

fn step_u16(value: u16, delta: i32, min: u16, max: u16) -> u16 {
    (i32::from(value) + delta).clamp(i32::from(min), i32::from(max)) as u16
}
