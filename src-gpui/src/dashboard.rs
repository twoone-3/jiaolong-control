//! The GPUI Kit dashboard view.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::component::TitleBar;
use gpui_kit::component::label::Label;
use gpui_kit::*;
use jlc_app::{
    AppSettings, CustomValues, GPU_CLOCK_DEFAULT, GPU_CLOCK_MAX, GPU_CLOCK_MIN, SPPT_MAX, SPPT_MIN,
    Sampler, Snapshot, TEMP_WALL_MAX, TEMP_WALL_MIN, spl_range,
};
use jlc_core::{AcType, PowerSource, SystemMode};
use jlc_view_logic::{self as vl, ModeId, ModeSpec};

use crate::theme::{self, c};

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
            // Custom mode is entered from the tuning page; opening the card
            // only navigates there so the user can review values first.
            self.page = Page::Custom;
            cx.notify();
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

    // ------------------------------------------------------------------
    // custom tuning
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
            "硬件接口已连接".to_string()
        } else if self.vendor_error_is_access_denied() {
            "需要管理员权限".to_string()
        } else {
            "标准模式（仅系统遥测）".to_string()
        }
    }

    fn vendor_dot(&self) -> Rgba {
        if self.snapshot.is_vendor_available() {
            c(theme::SUCCESS)
        } else if self.snapshot.is_loading() {
            c(theme::MUTED)
        } else {
            c(theme::WARN)
        }
    }

    fn title_bar(&self) -> TitleBar {
        let current = self.active_mode().map(vl::mode_spec);
        let mode_color = current
            .map(|spec| theme::mode_color(spec.color))
            .unwrap_or_else(|| c(theme::MUTED));
        let mode_label = current
            .map(|spec| spec.title_zh.to_string())
            .unwrap_or_else(|| "固件模式未连接".to_string());
        let mut mode_group = div().flex().items_center().gap(px(5.)).child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(mode_color)
                .child(mode_label),
        );
        if current.is_some() {
            mode_group = mode_group.child(
                div()
                    .text_size(px(8.5))
                    .text_color(c(theme::SECONDARY))
                    .child("模式"),
            );
        }

        TitleBar::new()
            .bg(c(theme::PAGE))
            .border_color(c(theme::DIVIDER))
            .text_color(c(theme::TEXT))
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
                                    .size(px(20.))
                                    .rounded(px(4.))
                                    .bg(c(theme::ACCENT))
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c(theme::PAGE))
                                    .child("JL"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        Label::new("蛟龙控制中心")
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::SEMIBOLD),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(7.))
                                            .text_color(c(theme::MUTED))
                                            .child("JIAOLONG · CONTROL CENTER"),
                                    ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(mode_group)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(5.))
                                    .child(div().size(px(5.)).rounded_full().bg(self.vendor_dot()))
                                    .child(
                                        div()
                                            .text_size(px(9.))
                                            .text_color(c(theme::SECONDARY))
                                            .child(self.vendor_label()),
                                    ),
                            ),
                    ),
            )
    }

    fn sidebar(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .flex_col()
            .justify_between()
            .w(px(200.))
            .h_full()
            .flex_shrink_0()
            .bg(c(theme::SURFACE))
            .border_r_1()
            .border_color(c(theme::DIVIDER))
            .py(px(18.))
            .px(px(12.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(self.nav_button(
                        "概览",
                        self.page == Page::Overview,
                        false,
                        Some(Page::Overview),
                        cx,
                    ))
                    .child(self.nav_button("性能模式", false, true, None, cx))
                    .child(self.nav_button("风扇曲线", false, true, None, cx))
                    .child(self.nav_button(
                        "自定义调参",
                        self.page == Page::Custom,
                        false,
                        Some(Page::Custom),
                        cx,
                    ))
                    .child(self.nav_button("设置", false, true, None, cx)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .pl(px(10.))
                    .child(
                        div()
                            .text_size(px(9.))
                            .text_color(c(theme::MUTED))
                            .child("v0.3.0 · 原生重写"),
                    )
                    .child(
                        div()
                            .text_size(px(8.5))
                            .text_color(c(theme::MUTED))
                            .child("Rust + GPUI Kit"),
                    ),
            )
    }

    fn nav_button(
        &self,
        label: &'static str,
        active: bool,
        soon: bool,
        target: Option<Page>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let base = div()
            .flex()
            .items_center()
            .justify_between()
            .h(px(34.))
            .px(px(10.))
            .rounded(px(2.))
            .text_size(px(11.5))
            .id(label);
        let item = if active {
            base.bg(c(theme::CARD))
                .border_l(px(2.))
                .border_color(c(theme::ACCENT))
                .text_color(c(theme::TEXT))
                .font_weight(FontWeight::MEDIUM)
                .child(label)
        } else {
            let item = base
                .text_color(if soon {
                    c(theme::MUTED)
                } else {
                    c(theme::SECONDARY)
                })
                .child(label);
            if soon {
                item.child(
                    div()
                        .text_size(px(7.5))
                        .text_color(c(theme::MUTED))
                        .child("SOON"),
                )
            } else {
                item
            }
        };
        match target {
            Some(page) if !active => item
                .cursor_pointer()
                .hover(|style| style.bg(c(theme::CARD)).text_color(c(theme::TEXT)))
                .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                    let mut changed = false;
                    if this.page != page {
                        this.page = page;
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                })),
            _ => item,
        }
    }

    fn hero(&self) -> Div {
        let host = &self.snapshot.host;
        let power = self.snapshot.telemetry.power;
        let (power_label, power_color) = match power.source {
            PowerSource::Ac => ("交流电源", c(theme::SUCCESS)),
            PowerSource::Battery => ("电池供电", c(theme::WARN)),
            PowerSource::Unknown => ("电源未知", c(theme::MUTED)),
        };
        let battery_suffix = match (power.source, power.battery_percent) {
            (PowerSource::Battery, Some(percent)) => format!(" · {percent}%"),
            _ => String::new(),
        };
        let subtitle = if host.hostname.is_empty() && host.os_name.is_empty() {
            "正在读取系统信息…".to_string()
        } else if host.os_version.is_empty() {
            format!("{} · {}", host.hostname, host.os_name)
        } else {
            format!("{} · {} {}", host.hostname, host.os_name, host.os_version)
        };
        let title = match self.page {
            Page::Overview => "系统概览",
            Page::Custom => "自定义调参",
        };

        div()
            .flex()
            .items_end()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(
                        div()
                            .text_size(px(22.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(theme::TEXT))
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(c(theme::SECONDARY))
                            .child(subtitle),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(pill(format!("{power_label}{battery_suffix}"), power_color))
                    .child(pill(self.vendor_label(), self.vendor_dot())),
            )
    }

    fn metric_cards(&self) -> Div {
        let t = &self.snapshot.telemetry;
        let host = &self.snapshot.host;

        let cpu = theme::card()
            .flex_1()
            .child(card_header("处理器", "PROCESSOR", c(theme::ACCENT)))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .mt(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(theme::TEXT))
                                    .child(vl::format_percent(t.cpu_usage_percent)),
                            )
                            .child(
                                div()
                                    .pb(px(4.))
                                    .text_size(px(10.))
                                    .text_color(c(theme::SECONDARY))
                                    .child(format!(
                                        "{:.2} GHz",
                                        t.cpu_frequency_mhz as f32 / 1000.0
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .pb(px(5.))
                            .text_size(px(9.5))
                            .text_color(c(theme::MUTED))
                            .child(core_label(host)),
                    ),
            )
            .child(
                div()
                    .mt(px(12.))
                    .child(progress(t.cpu_usage_percent / 100.0, c(theme::ACCENT))),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(9.5))
                    .text_color(c(theme::MUTED))
                    .child(if host.cpu_brand.is_empty() {
                        "正在读取处理器型号…".to_string()
                    } else {
                        host.cpu_brand.clone()
                    }),
            );

        let mem = theme::card()
            .flex_1()
            .child(card_header("内存", "MEMORY", c(theme::ACCENT)))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .mt(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(theme::TEXT))
                                    .child(vl::format_percent(t.memory_percent())),
                            )
                            .child(
                                div()
                                    .pb(px(4.))
                                    .text_size(px(10.))
                                    .text_color(c(theme::SECONDARY))
                                    .child(format!("{} GB", vl::format_gb(t.memory_total_bytes))),
                            ),
                    )
                    .child(
                        div()
                            .pb(px(5.))
                            .text_size(px(9.5))
                            .text_color(c(theme::MUTED))
                            .child(format!("已用 {} GB", vl::format_gb(t.memory_used_bytes))),
                    ),
            )
            .child(
                div()
                    .mt(px(12.))
                    .child(progress(t.memory_percent() / 100.0, c(theme::ACCENT))),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(9.5))
                    .text_color(c(theme::MUTED))
                    .child(format!(
                        "可用 {} GB · 交换 {} GB",
                        vl::format_gb(t.memory_total_bytes.saturating_sub(t.memory_used_bytes)),
                        vl::format_gb(t.swap_total_bytes)
                    )),
            );

        let disk = t.primary_disk.clone();
        let disk_card = theme::card()
            .flex_1()
            .child(card_header("主硬盘", "STORAGE", c(theme::ACCENT)))
            .child(
                div()
                    .flex()
                    .items_end()
                    .justify_between()
                    .mt(px(14.))
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .gap(px(8.))
                            .child(
                                div()
                                    .text_size(px(28.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c(theme::TEXT))
                                    .child(match &disk {
                                        Some(d) => vl::format_percent(d.used_percent()),
                                        None => "—".to_string(),
                                    }),
                            )
                            .child(
                                div()
                                    .pb(px(4.))
                                    .text_size(px(10.))
                                    .text_color(c(theme::SECONDARY))
                                    .child(match &disk {
                                        Some(d) => {
                                            format!("可用 {} GB", vl::format_gb(d.available_bytes))
                                        }
                                        None => "未检测到磁盘".to_string(),
                                    }),
                            ),
                    )
                    .child(
                        div()
                            .pb(px(5.))
                            .text_size(px(9.5))
                            .text_color(c(theme::MUTED))
                            .child(match &disk {
                                Some(d) => d.mount_point.clone(),
                                None => "—".to_string(),
                            }),
                    ),
            )
            .child(
                div().mt(px(12.)).child(progress(
                    disk.as_ref()
                        .map(|d| d.used_percent() / 100.0)
                        .unwrap_or(0.0),
                    c(theme::ACCENT),
                )),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(9.5))
                    .text_color(c(theme::MUTED))
                    .child(match &disk {
                        Some(d) => format!(
                            "总容量 {} GB · {}",
                            vl::format_gb(d.total_bytes),
                            d.file_system
                        ),
                        None => "—".to_string(),
                    }),
            );

        div()
            .flex()
            .gap(px(16.))
            .child(cpu)
            .child(mem)
            .child(disk_card)
    }

    fn device_card(&self) -> Div {
        let host = &self.snapshot.host;
        let t = &self.snapshot.telemetry;
        let cpu_brand = if host.cpu_brand.is_empty() {
            "正在读取…".to_string()
        } else {
            host.cpu_brand.clone()
        };
        let gpu = host
            .gpu_name
            .clone()
            .unwrap_or_else(|| "未检测到显卡信息".to_string());
        let os = if host.os_version.is_empty() {
            host.os_name.clone()
        } else {
            format!("{} {}", host.os_name, host.os_version)
        };
        let cores = match host.physical_cores {
            Some(physical) => format!("{physical} 核 / {} 线程", host.logical_cores),
            None => format!("{} 线程", host.logical_cores),
        };

        theme::card()
            .flex_1()
            .child(card_header("设备信息", "DEVICE", c(theme::ACCENT)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(9.))
                    .mt(px(16.))
                    .child(info_row("处理器", cpu_brand))
                    .child(info_row("显卡", gpu))
                    .child(info_row(
                        "操作系统",
                        if os.is_empty() { "—".to_string() } else { os },
                    ))
                    .child(info_row("核心 / 线程", cores))
                    .child(info_row(
                        "主机名",
                        if host.hostname.is_empty() {
                            "—".to_string()
                        } else {
                            host.hostname.clone()
                        },
                    ))
                    .child(info_row("运行时间", vl::format_uptime(t.uptime_secs))),
            )
    }

    fn modes_card(&self, cx: &mut Context<Self>) -> Div {
        let current = self.active_mode();
        let specs = vl::modes();

        theme::card()
            .w(px(440.))
            .flex_shrink_0()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(card_header("性能模式", "FIRMWARE MODE", c(theme::ACCENT)))
                    .child(self.mode_badge()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .mt(px(16.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.mode_card(specs[0], current, cx))
                            .child(self.mode_card(specs[1], current, cx)),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(self.mode_card(specs[2], current, cx))
                            .child(self.mode_card(specs[3], current, cx)),
                    ),
            )
            .child(
                div()
                    .mt(px(12.))
                    .text_size(px(9.))
                    .text_color(c(theme::MUTED))
                    .child("点击卡片切换固件模式，或进入自定义调参页；需要管理员权限并连接电源适配器（USB-C 供电时不支持）。"),
            )
    }

    fn mode_badge(&self) -> Div {
        let available = self.snapshot.is_vendor_available();
        div()
            .px(px(7.))
            .py(px(2.))
            .bg(c(theme::CONTROL))
            .border_1()
            .border_color(c(theme::BORDER))
            .rounded(px(2.))
            .text_size(px(8.5))
            .text_color(if available {
                c(theme::SUCCESS)
            } else {
                c(theme::SECONDARY)
            })
            .child(if available {
                "可切换"
            } else {
                "只读预览"
            })
    }

    fn mode_card(
        &self,
        spec: ModeSpec,
        current: Option<ModeId>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = Some(spec.id) == current;
        let color = theme::mode_color(spec.color);
        let bg = if selected {
            theme::mode_tint(spec.color)
        } else {
            c(theme::CARD_ALT)
        };
        let border = if selected { color } else { c(theme::BORDER) };

        let card = div()
            .flex()
            .flex_col()
            .gap(px(4.))
            .flex_1()
            .p(px(12.))
            .bg(bg)
            .border_1()
            .border_color(border)
            .rounded(px(2.))
            .id(spec.title_en)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().w(px(3.)).h(px(13.)).bg(color))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(if selected {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(color)
                            .child(spec.title_zh),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(7.5))
                            .text_color(c(theme::MUTED))
                            .child(spec.title_en),
                    ),
            )
            .child(
                div()
                    .text_size(px(9.))
                    .text_color(c(theme::SECONDARY))
                    .child(spec.description_zh),
            );

        let card = if spec.id == ModeId::Custom {
            card.child(
                div()
                    .text_size(px(8.))
                    .text_color(c(theme::MUTED))
                    .child("进入调参页 →"),
            )
        } else {
            card
        };

        let id = spec.id;
        card.cursor_pointer()
            .hover(move |style| style.border_color(color).bg(theme::mode_tint(spec.color)))
            .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                this.switch_mode(id, cx);
            }))
    }

    fn custom_card(&self, cx: &mut Context<Self>) -> Div {
        let values = self.clamped_draft();
        let active = self.snapshot.is_custom_active();
        let (spl_min, spl_max) = spl_range(&self.snapshot.host.cpu_brand);
        let (status_text, status_color) = if active {
            ("自定义模式运行中", c(theme::SUCCESS))
        } else {
            ("尚未应用", c(theme::SECONDARY))
        };

        let status_badge = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(3.))
            .bg(c(theme::CONTROL))
            .border_1()
            .border_color(c(theme::BORDER))
            .rounded(px(2.))
            .child(div().size(px(5.)).rounded_full().bg(status_color))
            .child(
                div()
                    .text_size(px(8.5))
                    .text_color(status_color)
                    .child(status_text),
            );

        let apply_label = if active {
            "应用更改"
        } else {
            "应用并进入自定义模式"
        };
        let apply_button = div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(34.))
            .px(px(16.))
            .bg(c(theme::VIOLET))
            .rounded(px(2.))
            .cursor_pointer()
            .hover(|style| style.bg(c(theme::VIOLET).opacity(0.82)))
            .id("custom-apply")
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c(theme::PAGE))
                    .child(apply_label),
            )
            .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.apply_custom(cx);
            }));

        let exit_child_color = if active {
            c(theme::TEXT)
        } else {
            c(theme::MUTED)
        };
        let exit_base = div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(34.))
            .px(px(16.))
            .bg(c(theme::CONTROL))
            .border_1()
            .border_color(c(theme::BORDER))
            .rounded(px(2.))
            .id("custom-leave")
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(exit_child_color)
                    .child("退出自定义模式"),
            );
        let exit_button = if active {
            exit_base
                .cursor_pointer()
                .hover(|style| style.border_color(c(theme::DANGER)))
                .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
                    this.leave_custom(cx);
                }))
        } else {
            exit_base
        };

        let reset_button = div()
            .flex()
            .items_center()
            .justify_center()
            .h(px(34.))
            .px(px(16.))
            .bg(c(theme::CARD_ALT))
            .border_1()
            .border_color(c(theme::BORDER))
            .rounded(px(2.))
            .cursor_pointer()
            .hover(|style| style.border_color(c(theme::VIOLET)))
            .id("custom-reset")
            .child(
                div()
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(theme::SECONDARY))
                    .child("恢复默认"),
            )
            .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.reset_custom(cx);
            }));

        theme::card()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(card_header("自定义调参", "CUSTOM TUNING", c(theme::VIOLET)))
                    .child(status_badge),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(9.5))
                    .text_color(c(theme::MUTED))
                    .child("调整 CPU 温度墙、长时 / 短时功耗墙与显卡核心时钟偏移；未处于自定义模式时点击“应用并进入自定义模式”。"),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .mt(px(16.))
                    .child(self.custom_tile(
                        CustomField::TempWall,
                        "CPU 温度墙",
                        "TEMP WALL",
                        format!("{} ℃", values.temp_wall),
                        u32::from(TEMP_WALL_MIN),
                        u32::from(TEMP_WALL_MAX),
                        u32::from(values.temp_wall),
                        "℃",
                        cx,
                    ))
                    .child(self.custom_tile(
                        CustomField::Spl,
                        "长时功耗墙 SPL",
                        "LONG POWER LIMIT",
                        format!("{} W", values.spl),
                        u32::from(spl_min),
                        u32::from(spl_max),
                        u32::from(values.spl),
                        "W",
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .mt(px(12.))
                    .child(self.custom_tile(
                        CustomField::Sppt,
                        "短时功耗墙 SPPT",
                        "SHORT POWER LIMIT",
                        format!("{} W", values.sppt),
                        u32::from(SPPT_MIN),
                        u32::from(SPPT_MAX),
                        u32::from(values.sppt),
                        "W",
                        cx,
                    ))
                    .child(self.custom_tile(
                        CustomField::GpuClock,
                        "显卡核心时钟偏移",
                        "GPU CORE CLOCK",
                        format!("{} MHz", values.gpu_core_clock),
                        u32::from(GPU_CLOCK_MIN),
                        u32::from(GPU_CLOCK_MAX),
                        u32::from(values.gpu_core_clock),
                        "MHz",
                        cx,
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .mt(px(16.))
                    .child(apply_button)
                    .child(exit_button)
                    .child(reset_button),
            )
    }

    #[allow(clippy::too_many_arguments)]
    fn custom_tile(
        &self,
        field: CustomField,
        label: &'static str,
        kicker: &'static str,
        value_text: String,
        min: u32,
        max: u32,
        value: u32,
        unit: &'static str,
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
            .gap(px(10.))
            .flex_1()
            .p(px(16.))
            .bg(c(theme::CARD_ALT))
            .border_1()
            .border_color(c(theme::BORDER))
            .rounded(px(2.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .child(div().w(px(3.)).h(px(12.)).bg(c(theme::VIOLET)).mr(px(8.)))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(c(theme::TEXT))
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(7.5))
                            .text_color(c(theme::MUTED))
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
                            .text_size(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c(theme::TEXT))
                            .child(value_text),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(self.step_button(kicker, "−", field, -1, cx))
                            .child(self.step_button(kicker, "+", field, 1, cx)),
                    ),
            )
            .child(progress(fraction, c(theme::VIOLET)))
            .child(
                div()
                    .text_size(px(9.))
                    .text_color(c(theme::MUTED))
                    .child(format!("范围 {min}–{max} {unit} · 步进 1")),
            )
    }

    fn step_button(
        &self,
        kicker: &'static str,
        glyph: &'static str,
        field: CustomField,
        delta: i32,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.))
            .bg(c(theme::CONTROL))
            .border_1()
            .border_color(c(theme::BORDER))
            .rounded(px(2.))
            .cursor_pointer()
            .hover(|style| style.border_color(c(theme::VIOLET)).bg(c(theme::CARD)))
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(c(theme::TEXT))
                    .child(glyph),
            )
            .id(SharedString::from(format!("step-{kicker}-{delta}")))
            .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                this.step_custom(field, delta, cx);
            }))
    }

    fn custom_info_card(&self) -> Div {
        theme::card()
            .child(card_header("调参说明", "TUNING NOTES", c(theme::VIOLET)))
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
                        "长时功耗 SPL 按 CPU 型号（R7 75–85 W / R9 95–105 W），短时功耗 SPPT 105–120 W。",
                    ))
                    .child(note_row(
                        "显卡核心时钟",
                        "0–200 MHz，100 为默认值；通过 KaronOC.dll 写入，需要把该 DLL 放在程序目录。",
                    ))
                    .child(note_row(
                        "退出行为",
                        "切换到其他模式或点击“退出自定义模式”会关闭自定义功耗并恢复默认显卡时钟。",
                    ))
                    .child(note_row(
                        "前提条件",
                        "需要管理员权限、连接交流电源，且不能是 USB-C 供电。",
                    )),
            )
    }

    fn fan_power_card(&self) -> Div {
        let v = &self.snapshot.vendor;
        let t = &self.snapshot.telemetry;

        let cpu_fan = v
            .cpu_fan_rpm
            .map(|rpm| format!("{rpm} RPM"))
            .unwrap_or_else(|| "—".to_string());
        let gpu_fan = v
            .gpu_fan_rpm
            .map(|rpm| format!("{rpm} RPM"))
            .unwrap_or_else(|| "—".to_string());
        let max_fan = v
            .max_fan_level
            .map(|level| format!("{level} 档"))
            .unwrap_or_else(|| "—".to_string());
        let power_label = match (v.ac_type, t.power.source) {
            (Some(AcType::TypeC), _) => "USB-C 供电".to_string(),
            (Some(AcType::CircularJack), _) => "圆口适配器".to_string(),
            (None, PowerSource::Ac) => "交流电源".to_string(),
            (None, PowerSource::Battery) => "电池供电".to_string(),
            (None, PowerSource::Unknown) => "—".to_string(),
        };
        let fan_note = if let Some(rpm) = v.cpu_fan_rpm {
            let percent = (rpm as f32 / 60.0).round();
            format!("当前约 {percent:.0}%")
        } else {
            "等待厂商接口数据".to_string()
        };

        let status_line = if v.available {
            "厂商 ACPI-WMI 接口已连接 · 模式与风扇状态每 3 秒刷新".to_string()
        } else if self.vendor_error_is_access_denied() {
            "厂商 ACPI-WMI 接口需要管理员权限：以管理员身份运行后可读取固件模式、风扇转速与上限。"
                .to_string()
        } else if let Some(err) = &v.error {
            format!("未检测到厂商 ACPI-WMI 接口：{err}")
        } else {
            "未检测到厂商 ACPI-WMI 接口（MICommonInterface）".to_string()
        };

        theme::card()
            .child(card_header("风扇与供电", "FAN & POWER", c(theme::ACCENT)))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .mt(px(16.))
                    .child(stat_tile("CPU 风扇", cpu_fan, fan_note))
                    .child(stat_tile("GPU 风扇", gpu_fan, "厂商接口未报告".to_string()))
                    .child(stat_tile(
                        "风扇上限",
                        max_fan,
                        "当前模式允许的最高档位".to_string(),
                    ))
                    .child(stat_tile(
                        "供电方式",
                        power_label,
                        t.power
                            .battery_percent
                            .map(|p| format!("电池 {p}%"))
                            .unwrap_or_default(),
                    )),
            )
            .child(
                div()
                    .mt(px(12.))
                    .text_size(px(9.))
                    .text_color(c(theme::MUTED))
                    .child(status_line),
            )
    }
}

impl Render for Dashboard {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut content = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .p(px(24.))
            .child(self.hero());
        if let Some(notice) = &self.notice {
            content = content.child(notice_banner(notice));
        }
        let content = match self.page {
            Page::Overview => content
                .child(self.metric_cards())
                .child(
                    div()
                        .flex()
                        .gap(px(16.))
                        .items_stretch()
                        .child(self.device_card())
                        .child(self.modes_card(cx)),
                )
                .child(self.fan_power_card()),
            Page::Custom => content
                .child(self.custom_card(cx))
                .child(self.custom_info_card()),
        };

        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(c(theme::PAGE))
            .text_color(c(theme::TEXT))
            .font_family(theme::FONT)
            .child(self.title_bar())
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h(px(0.))
                    .child(self.sidebar(cx))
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
// Small building blocks
// ---------------------------------------------------------------------------

fn card_header(zh: &'static str, en: &'static str, accent: Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .child(div().w(px(3.)).h(px(15.)).bg(accent).mr(px(10.)))
        .child(
            div()
                .text_size(px(15.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(theme::TEXT))
                .child(zh),
        )
        .child(
            div()
                .text_size(px(9.))
                .text_color(c(theme::MUTED))
                .ml(px(10.))
                .mt(px(2.))
                .child(en),
        )
}

fn progress(fraction: f32, color: Rgba) -> Div {
    let fraction = fraction.clamp(0.0, 1.0);
    div()
        .h(px(4.))
        .w_full()
        .bg(c(theme::CONTROL))
        .rounded(px(2.))
        .child(
            div()
                .h_full()
                .w(relative(fraction))
                .bg(color)
                .rounded(px(2.)),
        )
}

fn info_row(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(16.))
        .child(
            div()
                .w(px(84.))
                .flex_shrink_0()
                .text_size(px(10.))
                .text_color(c(theme::MUTED))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(10.5))
                .text_color(c(theme::TEXT))
                .child(value),
        )
}

fn stat_tile(label: &'static str, value: String, note: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .flex_1()
        .p(px(14.))
        .bg(c(theme::CARD_ALT))
        .border_1()
        .border_color(c(theme::BORDER))
        .rounded(px(2.))
        .child(
            div()
                .text_size(px(9.5))
                .text_color(c(theme::MUTED))
                .child(label),
        )
        .child(
            div()
                .text_size(px(17.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c(theme::TEXT))
                .child(value),
        )
        .child(
            div()
                .text_size(px(9.))
                .text_color(c(theme::MUTED))
                .child(note),
        )
}

fn pill(label: String, dot: Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(10.))
        .py(px(5.))
        .bg(c(theme::CARD_ALT))
        .border_1()
        .border_color(c(theme::BORDER))
        .rounded(px(999.))
        .child(div().size(px(5.)).rounded_full().bg(dot))
        .child(
            div()
                .text_size(px(9.5))
                .text_color(c(theme::SECONDARY))
                .child(label),
        )
}

fn notice_banner(notice: &Notice) -> Div {
    let color = match notice.kind {
        NoticeKind::Info => c(theme::ACCENT),
        NoticeKind::Success => c(theme::SUCCESS),
        NoticeKind::Error => c(theme::DANGER),
    };
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(12.))
        .py(px(9.))
        .bg(c(theme::CARD_ALT))
        .border_1()
        .border_color(color.opacity(0.5))
        .rounded(px(2.))
        .child(div().size(px(6.)).rounded_full().bg(color))
        .child(
            div()
                .text_size(px(10.5))
                .text_color(c(theme::TEXT))
                .child(notice.text.clone()),
        )
}

fn system_mode_for(id: ModeId) -> Option<SystemMode> {
    match id {
        ModeId::Performance => Some(SystemMode::Performance),
        ModeId::Balance => Some(SystemMode::Balance),
        ModeId::Quiet => Some(SystemMode::Quiet),
        ModeId::Custom => None,
    }
}

fn step_u8(value: u8, delta: i32, min: u8, max: u8) -> u8 {
    (i32::from(value) + delta).clamp(i32::from(min), i32::from(max)) as u8
}

fn step_u16(value: u16, delta: i32, min: u16, max: u16) -> u16 {
    (i32::from(value) + delta).clamp(i32::from(min), i32::from(max)) as u16
}

fn note_row(label: &'static str, text: &'static str) -> Div {
    div()
        .flex()
        .items_start()
        .gap(px(14.))
        .child(
            div()
                .w(px(84.))
                .flex_shrink_0()
                .text_size(px(10.))
                .text_color(c(theme::MUTED))
                .child(label),
        )
        .child(
            div()
                .flex_1()
                .text_size(px(10.5))
                .text_color(c(theme::SECONDARY))
                .child(text),
        )
}

fn core_label(host: &jlc_core::HostInfo) -> String {
    match host.physical_cores {
        Some(physical) => format!("{physical} 核 / {} 线程", host.logical_cores),
        None => format!("{} 线程", host.logical_cores),
    }
}
