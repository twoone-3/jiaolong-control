//! Fluent 2.0 slate + acrylic Bento dashboard.

use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants};
use gpui_kit::component::label::Label;
use gpui_kit::component::progress::ProgressCircle;
use gpui_kit::component::slider::{Slider, SliderEvent, SliderState, SliderValue};
use gpui_kit::component::{Icon, Sizable, Size, TitleBar};
use gpui_kit::*;
use jlc_app::{
    AppSettings, CPU_FREQ_MAX_MHZ, CPU_FREQ_MIN_MHZ, CPU_FREQ_STEP_MHZ, ClockSettings,
    CustomValues, GPU_CLOCK_DEFAULT, GPU_CLOCK_MAX, GPU_CLOCK_MAX_MHZ, GPU_CLOCK_MIN,
    GPU_CLOCK_MIN_MHZ, GPU_CLOCK_STEP_MHZ, SPPT_MAX, SPPT_MIN, Sampler, Snapshot, TEMP_WALL_MAX,
    TEMP_WALL_MIN, WindowsPowerMode, spl_range,
};
use jlc_core::{AcType, PowerSource, SystemMode};
use jlc_view_logic::{self as vl, ModeId, ModeSpec};

use crate::theme;
use crate::tray;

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
    Clocks,
    Settings,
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
    fan_slider: Entity<SliderState>,
    temp_slider: Entity<SliderState>,
    spl_slider: Entity<SliderState>,
    sppt_slider: Entity<SliderState>,
    gpu_slider: Entity<SliderState>,
    gpu_limit_slider: Entity<SliderState>,
    gpu_lock_slider: Entity<SliderState>,
    cpu_max_slider: Entity<SliderState>,
    /// Draft / confirmed clock state for the clocks page.
    clocks: ClockSettings,
    windows_power: WindowsPowerMode,
    /// Fan value while the slider is being dragged, before the write on release.
    fan_live: Option<u8>,
    /// True while the window is hidden in the tray (sampling is paused).
    in_tray: bool,
    allow_exit: bool,
    autostart_enabled: bool,
    tray: Option<tray::TrayHandle>,
    _subscriptions: Vec<Subscription>,
}

impl Dashboard {
    pub fn new(cx: &mut Context<Self>, start_hidden: bool) -> Self {
        let settings = AppSettings::load();
        let draft = settings.custom;
        let autostart = jlc_app::query_autostart();
        let autostart_enabled = autostart.exists && autostart.enabled;
        let page = std::env::var("JLC_START_PAGE")
            .ok()
            .and_then(|value| match value.trim().to_ascii_lowercase().as_str() {
                "overview" => Some(Page::Overview),
                "custom" => Some(Page::Custom),
                "clocks" => Some(Page::Clocks),
                "settings" => Some(Page::Settings),
                _ => None,
            })
            .unwrap_or(Page::Overview);
        let clocks = settings.clocks;
        let windows_power =
            jlc_app::read_windows_power_mode().unwrap_or(WindowsPowerMode::Balanced);
        let sampler = Sampler::start_with_gpu_clocks_paused(
            settings.interval(),
            clocks.gpu_limit(),
            clocks.gpu_lock(),
            start_hidden,
        );
        let snapshot = sampler.latest();

        let (spl_min, spl_max) = spl_range(&snapshot.host.cpu_brand);
        let fan_slider = cx.new(|_| {
            SliderState::new()
                .min(22.0)
                .max(58.0)
                .step(1.0)
                .default_value(53.0)
        });
        let temp_slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(TEMP_WALL_MIN))
                .max(f32::from(TEMP_WALL_MAX))
                .step(1.0)
                .default_value(f32::from(draft.temp_wall))
        });
        let spl_slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(spl_min))
                .max(f32::from(spl_max))
                .step(1.0)
                .default_value(f32::from(draft.spl))
        });
        let sppt_slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(SPPT_MIN))
                .max(f32::from(SPPT_MAX))
                .step(1.0)
                .default_value(f32::from(draft.sppt))
        });
        let gpu_slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(GPU_CLOCK_MIN))
                .max(f32::from(GPU_CLOCK_MAX))
                .step(1.0)
                .default_value(f32::from(draft.gpu_core_clock))
        });

        let gpu_limit_slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(GPU_CLOCK_MIN_MHZ))
                .max(f32::from(GPU_CLOCK_MAX_MHZ))
                .step(f32::from(GPU_CLOCK_STEP_MHZ))
                .default_value(f32::from(clocks.gpu_limit_mhz))
        });
        let gpu_lock_slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(GPU_CLOCK_MIN_MHZ))
                .max(f32::from(GPU_CLOCK_MAX_MHZ))
                .step(f32::from(GPU_CLOCK_STEP_MHZ))
                .default_value(f32::from(clocks.gpu_lock_mhz))
        });
        let cpu_max_slider = cx.new(|_| {
            SliderState::new()
                .min(f32::from(CPU_FREQ_MIN_MHZ))
                .max(f32::from(CPU_FREQ_MAX_MHZ))
                .step(f32::from(CPU_FREQ_STEP_MHZ))
                .default_value(f32::from(clocks.cpu_max_mhz))
        });

        let mut subscriptions = Vec::new();
        subscriptions.push(
            cx.subscribe(&fan_slider, |this, _slider, event: &SliderEvent, cx| {
                this.on_fan_slider_event(event, cx);
            }),
        );
        subscriptions.push(
            cx.subscribe(&temp_slider, |this, _slider, event: &SliderEvent, cx| {
                this.on_custom_slider_event(CustomField::TempWall, event, cx);
            }),
        );
        subscriptions.push(
            cx.subscribe(&spl_slider, |this, _slider, event: &SliderEvent, cx| {
                this.on_custom_slider_event(CustomField::Spl, event, cx);
            }),
        );
        subscriptions.push(
            cx.subscribe(&sppt_slider, |this, _slider, event: &SliderEvent, cx| {
                this.on_custom_slider_event(CustomField::Sppt, event, cx);
            }),
        );
        subscriptions.push(
            cx.subscribe(&gpu_slider, |this, _slider, event: &SliderEvent, cx| {
                this.on_custom_slider_event(CustomField::GpuClock, event, cx);
            }),
        );
        subscriptions.push(cx.subscribe(
            &gpu_limit_slider,
            |this, _slider, event: &SliderEvent, cx| {
                this.on_gpu_limit_slider_event(event, cx);
            },
        ));
        subscriptions.push(cx.subscribe(
            &gpu_lock_slider,
            |this, _slider, event: &SliderEvent, cx| {
                this.on_gpu_lock_slider_event(event, cx);
            },
        ));
        subscriptions.push(cx.subscribe(
            &cpu_max_slider,
            |this, _slider, event: &SliderEvent, cx| {
                this.on_cpu_max_slider_event(event, cx);
            },
        ));

        // Mirror the latest immutable snapshot into the view, and service tray
        // commands. While hidden in the tray we do not read snapshots at all;
        // the sampler thread is paused as well.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(120))
                    .await;
                let alive = this.update(cx, |this, cx| {
                    let pending = tray::take_pending();
                    if pending & tray::PENDING_SHOW != 0 {
                        this.resume_from_tray(cx);
                    }
                    if pending & tray::PENDING_EXIT != 0 {
                        this.sampler.set_paused(true);
                        cx.quit();
                        return;
                    }
                    if this.in_tray {
                        return;
                    }
                    let next = this.sampler.latest();
                    if next.sampled_at_unix_ms == this.snapshot.sampled_at_unix_ms {
                        return;
                    }
                    let previous_mode = this.snapshot.vendor.mode;
                    let was_available = this.snapshot.vendor.available;
                    let was_custom = this.snapshot.is_custom_active();
                    this.snapshot = next;
                    cx.notify();

                    // Follow firmware-side mode switches (hotkey / OSD) with the
                    // saved fan ceiling of the new mode, like the old control center.
                    let now_custom = this.snapshot.is_custom_active();
                    if was_available
                        && this.snapshot.vendor.available
                        && !was_custom
                        && !now_custom
                        && this.snapshot.vendor.mode != previous_mode
                        && let Some(id) = this.active_mode()
                    {
                        let title = vl::mode_spec(id).title_zh;
                        match this.sync_saved_fan(id) {
                            Ok(level) => this.set_notice(
                                Notice::success(format!(
                                    "已切换到{title} · 转速上限 {} RPM",
                                    vl::fan_level_rpm(level)
                                )),
                                cx,
                            ),
                            Err(err) => this.set_notice(
                                Notice::error(format!(
                                    "已切换到{title}，但转速上限同步失败：{err}"
                                )),
                                cx,
                            ),
                        }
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
            page,
            settings,
            draft,
            fan_slider,
            temp_slider,
            spl_slider,
            sppt_slider,
            gpu_slider,
            gpu_limit_slider,
            gpu_lock_slider,
            cpu_max_slider,
            clocks,
            windows_power,
            fan_live: None,
            in_tray: start_hidden,
            allow_exit: false,
            autostart_enabled,
            tray: None,
            _subscriptions: subscriptions,
        }
    }

    // ------------------------------------------------------------------
    // fan + settings state
    // ------------------------------------------------------------------

    fn saved_fan_for(&self, id: ModeId) -> u8 {
        let (mode, custom) = fan_preset_key(id);
        self.settings.fan.get(mode, custom)
    }

    fn save_fan_for(&mut self, id: ModeId, value: u8) {
        let (mode, custom) = fan_preset_key(id);
        self.settings.fan.set(mode, custom, value);
        let _ = self.settings.save();
    }

    fn current_fan_level(&self) -> Option<u8> {
        let id = self.active_mode()?;
        let (min, max) = vl::fan_level_range(id);
        let saved = self.saved_fan_for(id).clamp(min, max);
        let raw = self.snapshot.vendor.max_fan_level.unwrap_or(saved);
        // Mirror the old control center: use the firmware value while it is
        // legal for this mode, otherwise fall back to the saved preset.
        Some(if (min..=max).contains(&raw) {
            raw
        } else {
            saved
        })
    }

    fn display_fan_level(&self) -> Option<u8> {
        self.fan_live.or_else(|| self.current_fan_level())
    }

    fn clamp_fan_slider(&self, value: f32) -> u8 {
        let (min, max) = self
            .active_mode()
            .map(vl::fan_level_range)
            .unwrap_or((22, 58));
        (value.round() as i32).clamp(i32::from(min), i32::from(max)) as u8
    }

    fn on_fan_slider_event(&mut self, event: &SliderEvent, cx: &mut Context<Self>) {
        match event {
            SliderEvent::Change(SliderValue::Single(value)) => {
                self.fan_live = Some(self.clamp_fan_slider(*value));
                cx.notify();
            }
            SliderEvent::Release(SliderValue::Single(value)) => {
                let level = self.clamp_fan_slider(*value);
                self.fan_live = None;
                self.commit_fan_slider(level, cx);
            }
            _ => {}
        }
    }

    fn commit_fan_slider(&mut self, level: u8, cx: &mut Context<Self>) {
        let Some(id) = self.active_mode() else {
            self.set_notice(
                Notice::error("厂商 ACPI-WMI 接口不可用，请以管理员身份运行程序"),
                cx,
            );
            return;
        };
        let (min, max) = vl::fan_level_range(id);
        let level = level.clamp(min, max);
        if self.current_fan_level() == Some(level) {
            cx.notify();
            return;
        }
        self.apply_fan_value(id, level, cx);
    }

    fn sync_sliders(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (fan_min, fan_max) = self
            .active_mode()
            .map(vl::fan_level_range)
            .unwrap_or((22, 58));
        let fan_target = self
            .display_fan_level()
            .map(f32::from)
            .unwrap_or(53.0)
            .clamp(f32::from(fan_min), f32::from(fan_max));
        let fan_slider = self.fan_slider.clone();
        fan_slider.update(cx, |state, cx| {
            sync_slider_state(
                state,
                f32::from(fan_min),
                f32::from(fan_max),
                fan_target,
                window,
                cx,
            );
        });

        let values = self.clamped_draft();
        let (spl_min, spl_max) = spl_range(&self.snapshot.host.cpu_brand);
        let sliders = [
            (
                self.temp_slider.clone(),
                f32::from(TEMP_WALL_MIN),
                f32::from(TEMP_WALL_MAX),
                f32::from(values.temp_wall),
            ),
            (
                self.spl_slider.clone(),
                f32::from(spl_min),
                f32::from(spl_max),
                f32::from(values.spl),
            ),
            (
                self.sppt_slider.clone(),
                f32::from(SPPT_MIN),
                f32::from(SPPT_MAX),
                f32::from(values.sppt),
            ),
            (
                self.gpu_slider.clone(),
                f32::from(GPU_CLOCK_MIN),
                f32::from(GPU_CLOCK_MAX),
                f32::from(values.gpu_core_clock),
            ),
        ];
        for (entity, min, max, value) in sliders {
            entity.update(cx, |state, cx| {
                sync_slider_state(state, min, max, value, window, cx);
            });
        }

        let clocks = self.clocks;
        let clock_sliders = [
            (
                self.gpu_limit_slider.clone(),
                f32::from(GPU_CLOCK_MIN_MHZ),
                f32::from(GPU_CLOCK_MAX_MHZ),
                f32::from(clocks.gpu_limit_mhz),
            ),
            (
                self.gpu_lock_slider.clone(),
                f32::from(GPU_CLOCK_MIN_MHZ),
                f32::from(GPU_CLOCK_MAX_MHZ),
                f32::from(clocks.gpu_lock_mhz),
            ),
            (
                self.cpu_max_slider.clone(),
                f32::from(CPU_FREQ_MIN_MHZ),
                f32::from(CPU_FREQ_MAX_MHZ),
                f32::from(clocks.cpu_max_mhz),
            ),
        ];
        for (entity, min, max, value) in clock_sliders {
            entity.update(cx, |state, cx| {
                sync_slider_state(state, min, max, value, window, cx);
            });
        }
    }

    /// Writes a fan ceiling and remembers it for the current mode.
    fn apply_fan_value(&mut self, id: ModeId, level: u8, cx: &mut Context<Self>) {
        match self.sampler.set_fan_level(level) {
            Ok(()) => {
                self.save_fan_for(id, level);
                self.snapshot = self.sampler.latest();
                let title = vl::mode_spec(id).title_zh;
                self.set_notice(
                    Notice::success(format!(
                        "{title}转速上限已设为 {} RPM",
                        vl::fan_level_rpm(level)
                    )),
                    cx,
                );
            }
            Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
        }
    }

    fn step_fan(&mut self, delta: i32, cx: &mut Context<Self>) {
        let Some(id) = self.active_mode() else {
            self.set_notice(
                Notice::error("厂商 ACPI-WMI 接口不可用，请以管理员身份运行程序"),
                cx,
            );
            return;
        };
        let (min, max) = vl::fan_level_range(id);
        let current = self
            .current_fan_level()
            .unwrap_or_else(|| self.saved_fan_for(id).clamp(min, max));
        let next = step_u8(current, delta, min, max);
        if next == current {
            return;
        }
        self.apply_fan_value(id, next, cx);
    }

    /// Applies the saved fan ceiling of `id` after a mode transition.
    fn sync_saved_fan(&mut self, id: ModeId) -> Result<u8, String> {
        let (min, max) = vl::fan_level_range(id);
        let level = self.saved_fan_for(id).clamp(min, max);
        self.sampler
            .set_fan_level(level)
            .map_err(|err| err.to_string())?;
        self.save_fan_for(id, level);
        self.snapshot = self.sampler.latest();
        Ok(level)
    }

    // ------------------------------------------------------------------
    // clocks state + handlers
    // ------------------------------------------------------------------

    fn commit_clocks(&mut self, next: ClockSettings) {
        self.clocks = next;
        self.settings.clocks = next;
        let _ = self.settings.save();
    }

    fn on_gpu_limit_slider_event(&mut self, event: &SliderEvent, cx: &mut Context<Self>) {
        match event {
            SliderEvent::Change(SliderValue::Single(value)) => {
                let mhz = snap_step_u16(
                    *value,
                    GPU_CLOCK_MIN_MHZ,
                    GPU_CLOCK_MAX_MHZ,
                    GPU_CLOCK_STEP_MHZ,
                );
                if self.clocks.gpu_limit_mhz != mhz {
                    self.clocks.gpu_limit_mhz = mhz;
                    cx.notify();
                }
            }
            SliderEvent::Release(SliderValue::Single(value)) => {
                let mut next = self.clocks;
                next.gpu_limit_mhz = snap_step_u16(
                    *value,
                    GPU_CLOCK_MIN_MHZ,
                    GPU_CLOCK_MAX_MHZ,
                    GPU_CLOCK_STEP_MHZ,
                );
                self.finish_gpu_clock_change(next, cx);
            }
            _ => {}
        }
    }

    fn on_gpu_lock_slider_event(&mut self, event: &SliderEvent, cx: &mut Context<Self>) {
        match event {
            SliderEvent::Change(SliderValue::Single(value)) => {
                let mhz = snap_step_u16(
                    *value,
                    GPU_CLOCK_MIN_MHZ,
                    GPU_CLOCK_MAX_MHZ,
                    GPU_CLOCK_STEP_MHZ,
                );
                if self.clocks.gpu_lock_mhz != mhz {
                    self.clocks.gpu_lock_mhz = mhz;
                    cx.notify();
                }
            }
            SliderEvent::Release(SliderValue::Single(value)) => {
                let mut next = self.clocks;
                next.gpu_lock_mhz = snap_step_u16(
                    *value,
                    GPU_CLOCK_MIN_MHZ,
                    GPU_CLOCK_MAX_MHZ,
                    GPU_CLOCK_STEP_MHZ,
                );
                self.finish_gpu_clock_change(next, cx);
            }
            _ => {}
        }
    }

    fn finish_gpu_clock_change(&mut self, next: ClockSettings, cx: &mut Context<Self>) {
        if next == self.settings.clocks {
            cx.notify();
            return;
        }
        // Changing a value that is not in effect (toggle off, or shadowed by
        // the lock) only needs to persist the preference.
        if effective_gpu_range(&next) == effective_gpu_range(&self.settings.clocks) {
            self.commit_clocks(next);
            cx.notify();
            return;
        }
        match self
            .sampler
            .set_gpu_clock(next.gpu_limit(), next.gpu_lock())
        {
            Ok(()) => {
                let message = match effective_gpu_range(&next) {
                    Some((true, lock)) => format!("已锁定显卡频率 {lock} MHz"),
                    Some((false, limit)) => format!("显卡频率上限已设为 {limit} MHz"),
                    None => "已解除显卡频率限制".to_string(),
                };
                self.commit_clocks(next);
                self.set_notice(Notice::success(message), cx);
            }
            Err(err) => {
                self.clocks = self.settings.clocks;
                self.set_notice(Notice::error(err.to_string()), cx);
            }
        }
    }

    fn toggle_gpu_limit(&mut self, cx: &mut Context<Self>) {
        let mut next = self.clocks;
        next.gpu_limit_enabled = !self.clocks.gpu_limit_enabled;
        self.finish_gpu_clock_change(next, cx);
    }

    fn toggle_gpu_lock(&mut self, cx: &mut Context<Self>) {
        let mut next = self.clocks;
        next.gpu_lock_enabled = !self.clocks.gpu_lock_enabled;
        self.finish_gpu_clock_change(next, cx);
    }

    fn on_cpu_max_slider_event(&mut self, event: &SliderEvent, cx: &mut Context<Self>) {
        match event {
            SliderEvent::Change(SliderValue::Single(value)) => {
                let mhz = snap_step_u16(
                    *value,
                    CPU_FREQ_MIN_MHZ,
                    CPU_FREQ_MAX_MHZ,
                    CPU_FREQ_STEP_MHZ,
                );
                if self.clocks.cpu_max_mhz != mhz {
                    self.clocks.cpu_max_mhz = mhz;
                    cx.notify();
                }
            }
            SliderEvent::Release(SliderValue::Single(value)) => {
                let mut next = self.clocks;
                next.cpu_max_mhz = snap_step_u16(
                    *value,
                    CPU_FREQ_MIN_MHZ,
                    CPU_FREQ_MAX_MHZ,
                    CPU_FREQ_STEP_MHZ,
                );
                self.finish_cpu_max_change(next, cx);
            }
            _ => {}
        }
    }

    fn finish_cpu_max_change(&mut self, next: ClockSettings, cx: &mut Context<Self>) {
        let before = self.settings.clocks.cpu_max();
        let after = next.cpu_max();
        if next.cpu_max_enabled == self.settings.clocks.cpu_max_enabled && before == after {
            if next != self.settings.clocks {
                self.commit_clocks(next);
            }
            cx.notify();
            return;
        }
        match self.sampler.set_cpu_max_frequency(after) {
            Ok(()) => {
                let message = match after {
                    Some(mhz) => format!("CPU 最高频率已设为 {mhz} MHz"),
                    None => "已取消 CPU 最高频率限制".to_string(),
                };
                self.commit_clocks(next);
                self.set_notice(Notice::success(message), cx);
            }
            Err(err) => {
                self.clocks = self.settings.clocks;
                self.set_notice(Notice::error(err.to_string()), cx);
            }
        }
    }

    fn toggle_cpu_max(&mut self, cx: &mut Context<Self>) {
        let mut next = self.clocks;
        next.cpu_max_enabled = !self.clocks.cpu_max_enabled;
        self.finish_cpu_max_change(next, cx);
    }

    fn toggle_turbo(&mut self, cx: &mut Context<Self>) {
        let disabled = !self.settings.clocks.turbo_disabled;
        match self.sampler.set_turbo_disabled(disabled) {
            Ok(()) => {
                let mut next = self.settings.clocks;
                next.turbo_disabled = disabled;
                self.commit_clocks(next);
                self.set_notice(
                    Notice::success(if disabled {
                        "已关闭睿频"
                    } else {
                        "已恢复睿频"
                    }),
                    cx,
                );
            }
            Err(err) => {
                self.clocks = self.settings.clocks;
                self.set_notice(Notice::error(err.to_string()), cx);
            }
        }
    }

    fn select_power_mode(&mut self, mode: WindowsPowerMode, cx: &mut Context<Self>) {
        if mode == self.windows_power {
            return;
        }
        match self.sampler.set_windows_power_mode(mode) {
            Ok(()) => {
                self.windows_power = mode;
                self.set_notice(
                    Notice::success(format!("Windows 电源模式已设为「{}」", mode.label_zh())),
                    cx,
                );
            }
            Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
        }
    }

    fn reset_clocks(&mut self, cx: &mut Context<Self>) {
        let defaults = ClockSettings::default();
        let mut next = self.settings.clocks;
        let mut errors = Vec::new();

        if effective_gpu_range(&next).is_some() {
            match self.sampler.set_gpu_clock(None, None) {
                Ok(()) => {
                    next.gpu_limit_enabled = false;
                    next.gpu_lock_enabled = false;
                }
                Err(err) => errors.push(err.to_string()),
            }
        } else {
            next.gpu_limit_enabled = false;
            next.gpu_lock_enabled = false;
        }
        next.gpu_limit_mhz = defaults.gpu_limit_mhz;
        next.gpu_lock_mhz = defaults.gpu_lock_mhz;

        if next.cpu_max_enabled {
            match self.sampler.set_cpu_max_frequency(None) {
                Ok(()) => next.cpu_max_enabled = false,
                Err(err) => errors.push(err.to_string()),
            }
        }
        next.cpu_max_mhz = defaults.cpu_max_mhz;

        if next.turbo_disabled {
            match self.sampler.set_turbo_disabled(false) {
                Ok(()) => next.turbo_disabled = false,
                Err(err) => errors.push(err.to_string()),
            }
        }

        if self.windows_power != WindowsPowerMode::Balanced {
            match self
                .sampler
                .set_windows_power_mode(WindowsPowerMode::Balanced)
            {
                Ok(()) => self.windows_power = WindowsPowerMode::Balanced,
                Err(err) => errors.push(err.to_string()),
            }
        }

        self.commit_clocks(next);
        if errors.is_empty() {
            self.set_notice(Notice::success("已恢复默认频率与电源设置"), cx);
        } else {
            self.set_notice(Notice::error(errors.join("；")), cx);
        }
    }

    fn apply_refresh_interval(&mut self, ms: u64, cx: &mut Context<Self>) {
        match self.sampler.set_refresh_interval(ms) {
            Ok(()) => {
                self.settings.refresh_interval_ms = ms;
                let _ = self.settings.save();
                self.set_notice(
                    Notice::success(format!("刷新间隔已设为 {:.1} 秒", ms as f32 / 1000.0)),
                    cx,
                );
            }
            Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
        }
    }

    fn reset_all_settings(&mut self, cx: &mut Context<Self>) {
        let defaults = AppSettings::default();
        let _ = self
            .sampler
            .set_refresh_interval(defaults.refresh_interval_ms);
        let clocks = self.clocks;
        let silent_start = self.settings.silent_start;
        let close_to_tray = self.settings.close_to_tray;
        self.settings = defaults.clone();
        self.draft = defaults.custom;
        // Frequency controls have their own reset action and may be enforced on
        // hardware; startup / tray preferences also stay as they are.
        self.settings.clocks = clocks;
        self.settings.silent_start = silent_start;
        self.settings.close_to_tray = close_to_tray;
        let _ = self.settings.save();
        self.set_notice(
            Notice::success("已恢复默认设置（未向硬件写入任何参数）"),
            cx,
        );
    }

    fn open_config_folder(&mut self, cx: &mut Context<Self>) {
        let path = jlc_app::default_settings_path();
        let folder = path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| path.clone());
        let _ = std::fs::create_dir_all(&folder);
        #[cfg(target_os = "windows")]
        let result = std::process::Command::new("explorer").arg(&folder).spawn();
        #[cfg(not(target_os = "windows"))]
        let result: Result<std::process::Child, std::io::Error> =
            Err(std::io::Error::other("unsupported platform"));
        if let Err(err) = result {
            self.set_notice(Notice::error(format!("无法打开配置目录：{err}")), cx);
        } else {
            cx.notify();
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
                match self.sync_saved_fan(id) {
                    Ok(level) => self.set_notice(
                        Notice::success(format!(
                            "已切换到{title} · 转速上限 {} RPM",
                            vl::fan_level_rpm(level)
                        )),
                        cx,
                    ),
                    Err(err) => self.set_notice(
                        Notice::error(format!("已切换到{title}，但转速上限同步失败：{err}")),
                        cx,
                    ),
                }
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

    fn with_custom_field(&self, field: CustomField, value: u32) -> CustomValues {
        let mut next = self.clamped_draft();
        let (spl_min, spl_max) = spl_range(&self.snapshot.host.cpu_brand);
        match field {
            CustomField::TempWall => {
                next.temp_wall =
                    value.clamp(u32::from(TEMP_WALL_MIN), u32::from(TEMP_WALL_MAX)) as u8;
            }
            CustomField::Spl => {
                next.spl = value.clamp(u32::from(spl_min), u32::from(spl_max)) as u8;
            }
            CustomField::Sppt => {
                next.sppt = value.clamp(u32::from(SPPT_MIN), u32::from(SPPT_MAX)) as u8;
            }
            CustomField::GpuClock => {
                next.gpu_core_clock =
                    value.clamp(u32::from(GPU_CLOCK_MIN), u32::from(GPU_CLOCK_MAX)) as u16;
            }
        }
        next
    }

    fn on_custom_slider_event(
        &mut self,
        field: CustomField,
        event: &SliderEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            SliderEvent::Change(SliderValue::Single(value)) => {
                let next = self.with_custom_field(field, value.round().max(0.0) as u32);
                if next != self.clamped_draft() {
                    self.draft = next;
                    cx.notify();
                }
            }
            SliderEvent::Release(SliderValue::Single(value)) => {
                let next = self.with_custom_field(field, value.round().max(0.0) as u32);
                self.commit_custom_values(next, cx);
            }
            _ => {}
        }
    }

    fn commit_custom_values(&mut self, next: CustomValues, cx: &mut Context<Self>) {
        if self.snapshot.is_custom_active() {
            match self.sampler.update_custom(next) {
                Ok(()) => {
                    self.draft = next;
                    self.settings.custom = next;
                    let _ = self.settings.save();
                    self.snapshot = self.sampler.latest();
                    self.set_notice(Notice::success("已更新自定义参数"), cx);
                }
                Err(err) => {
                    self.draft = self.settings.custom;
                    self.set_notice(Notice::error(err.to_string()), cx);
                }
            }
        } else {
            self.store_draft(next, cx);
        }
    }

    fn step_custom(&mut self, field: CustomField, delta: i32, cx: &mut Context<Self>) {
        let current = self.clamped_draft();
        let value = match field {
            CustomField::TempWall => i32::from(current.temp_wall) + delta,
            CustomField::Spl => i32::from(current.spl) + delta,
            CustomField::Sppt => i32::from(current.sppt) + delta,
            CustomField::GpuClock => i32::from(current.gpu_core_clock) + delta,
        };
        let next = self.with_custom_field(field, value.max(0) as u32);
        if next == current {
            return;
        }
        self.commit_custom_values(next, cx);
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
                if active {
                    self.set_notice(Notice::success("已应用自定义参数"), cx);
                } else {
                    match self.sync_saved_fan(ModeId::Custom) {
                        Ok(level) => self.set_notice(
                            Notice::success(format!(
                                "已进入自定义模式 · 转速上限 {} RPM",
                                vl::fan_level_rpm(level)
                            )),
                            cx,
                        ),
                        Err(err) => self.set_notice(
                            Notice::error(format!("已进入自定义模式，但转速上限同步失败：{err}")),
                            cx,
                        ),
                    }
                }
            }
            Err(err) => self.set_notice(Notice::error(err.to_string()), cx),
        }
    }

    fn leave_custom(&mut self, cx: &mut Context<Self>) {
        match self.sampler.leave_custom() {
            Ok(()) => {
                self.snapshot = self.sampler.latest();
                match self.active_mode().map(|id| self.sync_saved_fan(id)) {
                    Some(Ok(level)) => self.set_notice(
                        Notice::success(format!(
                            "已退出自定义模式 · 转速上限 {} RPM",
                            vl::fan_level_rpm(level)
                        )),
                        cx,
                    ),
                    Some(Err(err)) => self.set_notice(
                        Notice::error(format!("已退出自定义模式，但转速上限同步失败：{err}")),
                        cx,
                    ),
                    None => {
                        self.set_notice(Notice::success("已退出自定义模式并恢复默认显卡时钟"), cx)
                    }
                }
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
                                    .size(px(24.))
                                    .rounded(px(7.))
                                    .bg(theme::accent().opacity(0.14))
                                    .border_1()
                                    .border_color(theme::accent().opacity(0.4))
                                    .child(
                                        Icon::new(IconName::Zap)
                                            .with_size(Size::Size(px(15.)))
                                            .text_color(theme::accent()),
                                    ),
                            )
                            .child(
                                Label::new("蛟龙控制中心")
                                    .text_size(px(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text()),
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
            .justify_start()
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
                    .gap(px(10.))
                    .child(self.rail_button(
                        "rail-overview",
                        IconName::LayoutDashboard,
                        "概览",
                        self.page == Page::Overview,
                        Page::Overview,
                        cx,
                    ))
                    .child(self.rail_button(
                        "rail-custom",
                        IconName::SlidersHorizontal,
                        "自定义调参",
                        self.page == Page::Custom,
                        Page::Custom,
                        cx,
                    ))
                    .child(self.rail_button(
                        "rail-clocks",
                        IconName::Gauge,
                        "频率调节",
                        self.page == Page::Clocks,
                        Page::Clocks,
                        cx,
                    ))
                    .child(self.rail_button(
                        "rail-settings",
                        IconName::Settings,
                        "设置",
                        self.page == Page::Settings,
                        Page::Settings,
                        cx,
                    )),
            )
    }

    fn rail_button(
        &self,
        id: &'static str,
        icon: IconName,
        label: &'static str,
        active: bool,
        target: Page,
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
            .size(px(44.))
            .child(
                Icon::new(icon)
                    .with_size(Size::Size(px(21.)))
                    .text_color(tint),
            );
        let inner = if active {
            inner
        } else {
            inner.on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                if this.page != target {
                    this.page = target;
                    cx.notify();
                }
            }))
        };
        let wrap = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(44.))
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
            Page::Custom => "温度墙、功耗与显卡时钟".to_string(),
            Page::Clocks => "显卡锁频、CPU 频率与电源模式".to_string(),
            Page::Settings => "采样、配置与系统".to_string(),
        };
        let title = match self.page {
            Page::Overview => "概览",
            Page::Custom => "自定义调参",
            Page::Clocks => "频率调节",
            Page::Settings => "设置",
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
                            .text_size(px(23.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(title),
                    )
                    .child(
                        div()
                            .text_size(px(14.))
                            .text_color(theme::secondary())
                            .child(subtitle),
                    ),
            )
            .child(chip_with_dot(power_text, power_dot, theme::secondary()))
    }

    fn render_inner(&mut self, cx: &mut Context<Self>) -> Div {
        let content = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .p(px(20.))
            .child(self.page_header());
        match self.page {
            Page::Overview => content
                .child(self.overview_row_one(cx))
                .child(self.overview_row_two(cx))
                .child(self.device_bar()),
            Page::Custom => content
                .child(self.custom_tiles(cx))
                .child(self.custom_actions(cx))
                .child(self.custom_summary()),
            Page::Clocks => content
                .child(self.clocks_row_one(cx))
                .child(self.power_mode_card(cx)),
            Page::Settings => content
                .child(self.settings_row_one(cx))
                .child(self.settings_startup_card(cx))
                .child(self.settings_row_two()),
        }
    }
}

impl Dashboard {
    fn overview_row_one(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(14.))
            .items_stretch()
            .child(self.cpu_card().flex_1().min_w(px(0.)))
            .child(self.gpu_card().flex_1().min_w(px(0.)))
            .child(self.fan_card(cx).w(px(352.)).flex_shrink_0())
    }

    fn overview_row_two(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(14.))
            .items_stretch()
            .child(self.modes_card(cx).flex_1())
            .child(self.memory_card().w(px(272.)).flex_shrink_0())
            .child(self.storage_card().w(px(252.)).flex_shrink_0())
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
            // Drop the "with Radeon Graphics" suffix so the name stays on one line.
            host.cpu_brand
                .split(" with ")
                .next()
                .unwrap_or(&host.cpu_brand)
                .to_string()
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
                    .gap(px(12.))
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
                                    .text_size(px(13.))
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
                                    .text_size(px(13.5))
                                    .text_color(theme::muted())
                                    .child(core_label(host)),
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
                    .gap(px(12.))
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
                                    .text_size(px(13.))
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
                                            .text_size(px(13.5))
                                            .text_color(theme::muted())
                                            .child("显存"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .text_color(theme::secondary())
                                            .child(vram_text),
                                    ),
                            ),
                    ),
            )
    }

    fn fan_card(&self, cx: &mut Context<Self>) -> Div {
        let v = &self.snapshot.vendor;
        let cpu_fan = v.cpu_fan_rpm;
        let fan_percent = cpu_fan.map(|rpm| (rpm as f32 / 60.0).clamp(0.0, 100.0));
        let gpu_fan = v
            .gpu_fan_rpm
            .map(|rpm| format!("{rpm} RPM"))
            .unwrap_or_else(|| "—".to_string());
        let current = self.display_fan_level();
        let limit_value = current
            .map(|level| vl::fan_level_rpm(level).to_string())
            .unwrap_or_else(|| "—".to_string());

        theme::panel()
            .child(panel_header(IconName::Fan, "风扇", "FANS", theme::accent()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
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
                            .gap(px(10.))
                            .flex_1()
                            .min_w(px(0.))
                            .child(metric_row("GPU 风扇", gpu_fan))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .text_color(theme::muted())
                                            .child("转速上限"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(8.))
                                            .child(self.fan_step_button("minus", -1, cx))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_1()
                                                    .items_end()
                                                    .justify_center()
                                                    .gap(px(3.))
                                                    .child(
                                                        div()
                                                            .font_family(theme::numeric_font())
                                                            .text_size(px(22.))
                                                            .font_weight(FontWeight::SEMIBOLD)
                                                            .text_color(if current.is_some() {
                                                                theme::text()
                                                            } else {
                                                                theme::muted()
                                                            })
                                                            .child(limit_value),
                                                    )
                                                    .child(
                                                        div()
                                                            .pb(px(3.))
                                                            .text_size(px(13.))
                                                            .text_color(theme::muted())
                                                            .child("RPM"),
                                                    ),
                                            )
                                            .child(self.fan_step_button("plus", 1, cx)),
                                    )
                                    .child(
                                        div().w_full().child(
                                            Slider::new(&self.fan_slider)
                                                .horizontal()
                                                .bg(theme::accent())
                                                .text_color(theme::text()),
                                        ),
                                    ),
                            ),
                    ),
            )
    }

    fn fan_step_button(
        &self,
        kind: &'static str,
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
            .size(px(30.))
            .flex_shrink_0()
            .bg(theme::white(0.04))
            .border_1()
            .border_color(theme::white(0.07))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|style| style.border_color(theme::accent().opacity(0.7)))
            .child(
                Icon::new(icon)
                    .with_size(Size::Size(px(14.)))
                    .text_color(theme::secondary()),
            )
            .id(SharedString::from(format!("fan-step-{kind}")))
            .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                this.step_fan(delta, cx);
            }))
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
            .gap(px(14.))
            .flex_1()
            .h(px(78.))
            .px(px(16.))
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
                    .size(px(38.))
                    .rounded(px(10.))
                    .bg(icon_bg)
                    .child(
                        Icon::new(icon)
                            .with_size(Size::Size(px(20.)))
                            .text_color(icon_color),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .text_size(px(15.5))
                    .font_weight(if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(label_color)
                    .child(spec.title_zh),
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
        let available = t.memory_total_bytes.saturating_sub(t.memory_used_bytes);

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
                    .mt(px(14.))
                    .child(
                        div()
                            .font_family(theme::numeric_font())
                            .text_size(px(36.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme::text())
                            .child(vl::format_percent(percent)),
                    )
                    .child(
                        div()
                            .pb(px(4.))
                            .font_family(theme::numeric_font())
                            .text_size(px(13.5))
                            .text_color(theme::secondary())
                            .child(format!(
                                "{} / {} GB",
                                vl::format_gb(t.memory_used_bytes),
                                vl::format_gb(t.memory_total_bytes)
                            )),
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
                    .text_size(px(13.5))
                    .text_color(theme::muted())
                    .child(format!("可用 {} GB", vl::format_gb(available))),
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
                    .mt(px(14.))
                    .child(
                        div()
                            .font_family(theme::numeric_font())
                            .text_size(px(36.))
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
                            .text_size(px(13.5))
                            .text_color(theme::secondary())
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
                    .mt(px(10.))
                    .child(thin_bar(percent / 100.0, theme::accent())),
            )
            .child(
                div()
                    .mt(px(10.))
                    .text_size(px(13.5))
                    .text_color(theme::muted())
                    .child(match &disk {
                        Some(d) => format!(
                            "总容量 {} GB · {} {}",
                            vl::format_gb(d.total_bytes),
                            d.mount_point,
                            d.file_system
                        ),
                        None => "—".to_string(),
                    }),
            )
    }

    fn device_bar(&self) -> Div {
        let t = &self.snapshot.telemetry;
        let adapter = match self.snapshot.vendor.ac_type {
            Some(AcType::TypeC) => "USB-C",
            Some(AcType::CircularJack) => "圆口",
            None => "—",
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
                        .child(device_item("运行时间", vl::format_uptime(t.uptime_secs))),
                )
                .child(v_divider())
                .child(device_item("供电接口", adapter.to_string()))
                .child(v_divider())
                .child(device_item(
                    "版本",
                    format!("JiaoLong Control v{}", env!("CARGO_PKG_VERSION")),
                )),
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
                cx,
            ))
            .child(self.custom_tile(
                CustomField::Spl,
                IconName::PlugZap,
                "长时功耗墙",
                "SPL",
                format!("{}", values.spl),
                "W",
                u32::from(spl_min),
                u32::from(spl_max),
                cx,
            ))
            .child(self.custom_tile(
                CustomField::Sppt,
                IconName::Bolt,
                "短时功耗墙",
                "SPPT",
                format!("{}", values.sppt),
                "W",
                u32::from(SPPT_MIN),
                u32::from(SPPT_MAX),
                cx,
            ))
            .child(self.custom_tile(
                CustomField::GpuClock,
                IconName::Gauge,
                "显卡核心时钟",
                "GPU CLOCK",
                format!("{}", values.gpu_core_clock),
                "MHz",
                u32::from(GPU_CLOCK_MIN),
                u32::from(GPU_CLOCK_MAX),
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
        cx: &mut Context<Self>,
    ) -> Div {
        let slider = match field {
            CustomField::TempWall => &self.temp_slider,
            CustomField::Spl => &self.spl_slider,
            CustomField::Sppt => &self.sppt_slider,
            CustomField::GpuClock => &self.gpu_slider,
        };

        div()
            .flex()
            .flex_col()
            .justify_between()
            .gap(px(10.))
            .flex_1()
            .min_h(px(250.))
            .p(px(22.))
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
                            .text_size(px(14.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text())
                            .child(label),
                    )
                    .child(
                        div()
                            .ml_auto()
                            .text_size(px(13.))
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
                                    .text_size(px(36.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .child(value_text),
                            )
                            .child(
                                div()
                                    .pb(px(5.))
                                    .text_size(px(14.))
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
            .child(
                div().w_full().child(
                    Slider::new(slider)
                        .horizontal()
                        .bg(theme::accent())
                        .text_color(theme::text()),
                ),
            )
            .child(
                div()
                    .text_size(px(13.5))
                    .text_color(theme::muted())
                    .child(format!("{min}–{max} {unit} · 步进 1")),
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
            .size(px(32.))
            .bg(theme::white(0.04))
            .border_1()
            .border_color(theme::white(0.07))
            .rounded(px(8.))
            .cursor_pointer()
            .hover(|style| style.border_color(theme::accent().opacity(0.7)))
            .child(
                Icon::new(icon)
                    .with_size(Size::Size(px(14.)))
                    .text_color(theme::secondary()),
            )
            .id(SharedString::from(format!("step-{kicker}-{kind}")))
            .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                this.step_custom(field, delta, cx);
            }))
    }

    fn custom_actions(&self, cx: &mut Context<Self>) -> Div {
        let active = self.snapshot.is_custom_active();
        let (status_text, status_color) = if active {
            ("自定义模式运行中", theme::accent())
        } else {
            ("尚未应用", theme::secondary())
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
            .h(px(42.))
            .px(px(20.))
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
                    .text_size(px(14.5))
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
            .h(px(42.))
            .px(px(18.))
            .bg(theme::white(0.04))
            .border_1()
            .border_color(theme::white(0.08))
            .rounded(px(theme::radius_small()))
            .id("custom-leave")
            .child(
                div()
                    .text_size(px(14.))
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
            .h(px(42.))
            .px(px(18.))
            .bg(theme::white(0.04))
            .border_1()
            .border_color(theme::white(0.08))
            .rounded(px(theme::radius_small()))
            .cursor_pointer()
            .hover(|style| style.border_color(theme::accent().opacity(0.7)))
            .id("custom-reset")
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme::secondary())
                    .child("恢复默认"),
            )
            .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.reset_custom(cx);
            }));

        theme::panel().p(px(16.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .child(div().size(px(6.)).rounded_full().bg(status_color))
                .child(
                    div()
                        .text_size(px(14.))
                        .text_color(theme::secondary())
                        .child(status_text),
                )
                .child(div().flex_1())
                .child(apply)
                .child(exit)
                .child(reset),
        )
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
                "温度墙 {}℃ · SPL {}W · SPPT {}W · 显卡 {}MHz",
                values.temp_wall, values.spl, values.sppt, values.gpu_core_clock
            )
        } else {
            "自定义模式未启用".to_string()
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
                                        .text_size(px(13.))
                                        .text_color(theme::muted())
                                        .child("当前配置"),
                                )
                                .child(
                                    div()
                                        .font_family(theme::numeric_font())
                                        .text_size(px(14.))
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

    // ------------------------------------------------------------------
    // clocks page
    // ------------------------------------------------------------------

    fn clocks_row_one(&self, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .gap(px(14.))
            .items_stretch()
            .child(self.gpu_clock_card(cx).flex_1())
            .child(self.cpu_clock_card(cx).flex_1())
    }

    fn gpu_clock_card(&self, cx: &mut Context<Self>) -> Div {
        let live = self
            .snapshot
            .telemetry
            .gpu
            .clock_mhz
            .map(|mhz| format!("{mhz} MHz"))
            .unwrap_or_else(|| "—".to_string());
        let current = self.clocks;
        let limit_toggle = toggle_switch("gpu-limit-toggle", current.gpu_limit_enabled).on_click(
            cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.toggle_gpu_limit(cx);
            }),
        );
        let lock_toggle = toggle_switch("gpu-lock-toggle", current.gpu_lock_enabled).on_click(
            cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.toggle_gpu_lock(cx);
            }),
        );

        theme::panel()
            .min_h(px(246.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(panel_header(
                        IconName::Monitor,
                        "显卡频率",
                        "GPU CLOCK",
                        theme::accent(),
                    ))
                    .child(chip_with_dot(live, theme::accent(), theme::secondary())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .mt(px(22.))
                    .child(self.clock_slider_control(
                        "频率上限",
                        current.gpu_limit_mhz.to_string(),
                        &self.gpu_limit_slider,
                        limit_toggle,
                    ))
                    .child(self.clock_slider_control(
                        "锁定频率",
                        current.gpu_lock_mhz.to_string(),
                        &self.gpu_lock_slider,
                        lock_toggle,
                    )),
            )
    }

    fn cpu_clock_card(&self, cx: &mut Context<Self>) -> Div {
        let live = format!(
            "{:.2} GHz",
            self.snapshot.telemetry.cpu_frequency_mhz as f32 / 1000.0
        );
        let current = self.clocks;
        let max_toggle = toggle_switch("cpu-max-toggle", current.cpu_max_enabled).on_click(
            cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.toggle_cpu_max(cx);
            }),
        );
        let turbo_toggle = toggle_switch("turbo-toggle", current.turbo_disabled).on_click(
            cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.toggle_turbo(cx);
            }),
        );

        theme::panel()
            .min_h(px(246.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(panel_header(
                        IconName::Cpu,
                        "CPU 频率",
                        "CPU CLOCK",
                        theme::accent(),
                    ))
                    .child(chip_with_dot(live, theme::accent(), theme::secondary())),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(20.))
                    .mt(px(22.))
                    .child(self.clock_slider_control(
                        "最高频率",
                        current.cpu_max_mhz.to_string(),
                        &self.cpu_max_slider,
                        max_toggle,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .text_size(px(14.))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(theme::text())
                                    .child("关闭睿频"),
                            )
                            .child(turbo_toggle),
                    ),
            )
    }

    fn clock_slider_control(
        &self,
        label: &'static str,
        value_text: String,
        slider: &Entity<SliderState>,
        toggle: Stateful<Div>,
    ) -> Div {
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(14.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme::text())
                            .child(label),
                    )
                    .child(toggle),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(
                        div().flex_1().min_w(px(0.)).child(
                            Slider::new(slider)
                                .horizontal()
                                .bg(theme::accent())
                                .text_color(theme::text()),
                        ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_end()
                            .justify_end()
                            .gap(px(4.))
                            .w(px(92.))
                            .child(
                                div()
                                    .font_family(theme::numeric_font())
                                    .text_size(px(20.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme::text())
                                    .child(value_text),
                            )
                            .child(
                                div()
                                    .pb(px(2.))
                                    .text_size(px(13.))
                                    .text_color(theme::muted())
                                    .child("MHz"),
                            ),
                    ),
            )
    }

    fn power_mode_card(&self, cx: &mut Context<Self>) -> Div {
        let reset = outline_action("clocks-reset", IconName::RotateCcw, "恢复默认").on_click(
            cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.reset_clocks(cx);
            }),
        );

        theme::panel()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(panel_header(
                        IconName::Zap,
                        "Windows 电源模式",
                        "POWER MODE",
                        theme::accent(),
                    ))
                    .child(reset),
            )
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .mt(px(16.))
                    .child(self.power_mode_option(WindowsPowerMode::Efficiency, "省电优先", cx))
                    .child(self.power_mode_option(WindowsPowerMode::Balanced, "系统默认", cx))
                    .child(self.power_mode_option(WindowsPowerMode::Performance, "性能优先", cx)),
            )
    }

    fn power_mode_option(
        &self,
        mode: WindowsPowerMode,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.windows_power == mode;
        let accent = theme::accent();
        let base = div()
            .flex()
            .flex_col()
            .justify_center()
            .gap(px(4.))
            .flex_1()
            .h(px(72.))
            .px(px(16.))
            .bg(if selected {
                accent.opacity(0.12)
            } else {
                theme::white(0.03)
            })
            .border_1()
            .border_color(if selected {
                accent.opacity(0.6)
            } else {
                theme::white(0.06)
            })
            .rounded(px(10.))
            .id(SharedString::from(format!(
                "power-mode-{}",
                mode.label_zh()
            )))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(15.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if selected { accent } else { theme::text() })
                            .child(mode.label_zh()),
                    )
                    .child(div().size(px(8.)).rounded_full().bg(if selected {
                        accent
                    } else {
                        theme::white(0.1)
                    })),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::secondary())
                    .child(hint),
            );
        if selected {
            base
        } else {
            base.cursor_pointer()
                .hover(move |style| style.border_color(accent.opacity(0.5)))
                .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                    this.select_power_mode(mode, cx);
                }))
        }
    }

    // ------------------------------------------------------------------
    // startup + tray
    // ------------------------------------------------------------------

    pub fn attach_tray(&mut self, tray: tray::TrayHandle) {
        self.tray = Some(tray);
    }

    /// Called from the window's should-close hook. Returning `false` keeps the
    /// window alive; with close-to-tray on we hide it and pause sampling.
    pub fn on_close_requested(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.allow_exit || !self.settings.close_to_tray {
            return true;
        }
        self.enter_tray(window, cx);
        false
    }

    fn enter_tray(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.in_tray {
            return;
        }
        if let Some(hwnd) = tray::window_hwnd(window) {
            tray::hide_main_window(hwnd);
        }
        self.in_tray = true;
        self.sampler.set_paused(true);
        cx.notify();
    }

    pub fn resume_from_tray(&mut self, cx: &mut Context<Self>) {
        if !self.in_tray {
            return;
        }
        self.in_tray = false;
        self.sampler.set_paused(false);
        self.snapshot = self.sampler.latest();
        cx.notify();
    }

    fn toggle_autostart(&mut self, cx: &mut Context<Self>) {
        let want = !self.autostart_enabled;
        match jlc_app::set_autostart_enabled(want) {
            Ok(()) => {
                self.autostart_enabled = want;
                if want {
                    if let Err(err) = jlc_app::set_autostart_silent(self.settings.silent_start) {
                        self.set_notice(
                            Notice::error(format!("已开启开机自启，但静默参数同步失败：{err}")),
                            cx,
                        );
                        return;
                    }
                    self.set_notice(Notice::success("已开启开机自启（计划任务「蛟龙」）"), cx);
                } else {
                    self.set_notice(Notice::success("已关闭开机自启"), cx);
                }
            }
            Err(err) => self.set_notice(Notice::error(err), cx),
        }
    }

    fn toggle_silent_start(&mut self, cx: &mut Context<Self>) {
        let want = !self.settings.silent_start;
        match jlc_app::set_autostart_silent(want) {
            Ok(()) => {
                self.settings.silent_start = want;
                let _ = self.settings.save();
                self.set_notice(
                    Notice::success(if want {
                        "已开启静默启动（自启动时直接驻留托盘）"
                    } else {
                        "已关闭静默启动"
                    }),
                    cx,
                );
            }
            Err(err) => self.set_notice(Notice::error(err), cx),
        }
    }

    fn toggle_close_to_tray(&mut self, cx: &mut Context<Self>) {
        self.settings.close_to_tray = !self.settings.close_to_tray;
        let _ = self.settings.save();
        let on = self.settings.close_to_tray;
        self.set_notice(
            Notice::success(if on {
                "关闭窗口时将最小化到托盘并暂停采样"
            } else {
                "关闭窗口时将直接退出"
            }),
            cx,
        );
    }

    fn settings_startup_card(&self, cx: &mut Context<Self>) -> Div {
        let autostart = startup_tile(
            "startup-autostart",
            "开机自启",
            "登录后自动启动（计划任务「蛟龙」）",
            self.autostart_enabled,
        )
        .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
            this.toggle_autostart(cx);
        }));
        let silent = startup_tile(
            "startup-silent",
            "静默启动",
            "自启动时不显示窗口，直接驻留托盘",
            self.settings.silent_start,
        )
        .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
            this.toggle_silent_start(cx);
        }));
        let close_to_tray = startup_tile(
            "startup-tray",
            "关闭时最小化到托盘",
            "驻留托盘时暂停采样与遥测",
            self.settings.close_to_tray,
        )
        .on_click(cx.listener(|this, _event: &ClickEvent, _window, cx| {
            this.toggle_close_to_tray(cx);
        }));

        theme::panel()
            .child(panel_header(
                IconName::Power,
                "启动与托盘",
                "STARTUP & TRAY",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .gap(px(12.))
                    .mt(px(16.))
                    .child(autostart)
                    .child(silent)
                    .child(close_to_tray),
            )
    }

    // ------------------------------------------------------------------
    // settings page
    // ------------------------------------------------------------------

    fn settings_row_one(&self, cx: &mut Context<Self>) -> Div {
        let interval = theme::panel()
            .flex_1()
            .min_h(px(238.))
            .child(panel_header(
                IconName::RefreshCw,
                "刷新频率",
                "REFRESH",
                theme::accent(),
            ))
            .child(
                div().flex().flex_1().items_center().mt(px(8.)).child(
                    div()
                        .flex()
                        .gap(px(12.))
                        .w_full()
                        .child(self.interval_option(500, "0.5 秒", "更灵敏", cx))
                        .child(self.interval_option(1000, "1 秒", "推荐", cx))
                        .child(self.interval_option(2000, "2 秒", "低占用", cx)),
                ),
            );

        let config_path = jlc_app::default_settings_path();
        let open = outline_action("settings-open", IconName::FolderOpen, "打开配置目录").on_click(
            cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.open_config_folder(cx);
            }),
        );
        let reset = outline_action("settings-reset", IconName::RotateCcw, "恢复默认设置").on_click(
            cx.listener(|this, _event: &ClickEvent, _window, cx| {
                this.reset_all_settings(cx);
            }),
        );

        let config = theme::panel()
            .flex_1()
            .min_h(px(238.))
            .child(panel_header(
                IconName::FileCog,
                "配置文件",
                "CONFIG",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(16.))
                    .flex_1()
                    .mt(px(8.))
                    .child(
                        div()
                            .px(px(14.))
                            .py(px(12.))
                            .bg(theme::white(0.035))
                            .border_1()
                            .border_color(theme::white(0.07))
                            .rounded(px(10.))
                            .child(
                                div()
                                    .font_family(theme::numeric_font())
                                    .text_size(px(13.5))
                                    .text_color(theme::secondary())
                                    .child(config_path.display().to_string()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(open)
                            .child(reset)
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(theme::muted())
                                    .child("恢复默认仅重置本地配置"),
                            ),
                    ),
            );

        div()
            .flex()
            .gap(px(14.))
            .items_stretch()
            .child(interval)
            .child(config)
    }

    fn interval_option(
        &self,
        ms: u64,
        label: &'static str,
        hint: &'static str,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let selected = self.settings.refresh_interval_ms == ms;
        let accent = theme::accent();
        let base = div()
            .flex()
            .flex_col()
            .justify_between()
            .flex_1()
            .h(px(96.))
            .p(px(16.))
            .bg(if selected {
                accent.opacity(0.12)
            } else {
                theme::white(0.03)
            })
            .border_1()
            .border_color(if selected {
                accent.opacity(0.6)
            } else {
                theme::white(0.06)
            })
            .rounded(px(10.))
            .id(SharedString::from(format!("interval-{ms}")))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .font_family(theme::numeric_font())
                            .text_size(px(21.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if selected { accent } else { theme::text() })
                            .child(label),
                    )
                    .child(div().size(px(8.)).rounded_full().bg(if selected {
                        accent
                    } else {
                        theme::white(0.1)
                    })),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(theme::secondary())
                    .child(hint),
            );
        if selected {
            base
        } else {
            base.cursor_pointer()
                .hover(move |style| style.border_color(accent.opacity(0.5)))
                .on_click(cx.listener(move |this, _event: &ClickEvent, _window, cx| {
                    this.apply_refresh_interval(ms, cx);
                }))
        }
    }

    fn settings_row_two(&self) -> Div {
        let vendor_value = self.vendor_label();
        let gpu_driver = if self.snapshot.gpu_clock_available {
            "KaronOC.dll 已加载"
        } else {
            "KaronOC.dll 未找到"
        };

        theme::panel()
            .min_h(px(252.))
            .child(panel_header(
                IconName::Info,
                "系统与权限",
                "SYSTEM",
                theme::accent(),
            ))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(20.))
                    .flex_1()
                    .mt(px(12.))
                    .child(
                        div()
                            .flex()
                            .gap(px(24.))
                            .child(
                                info_cell("适配机型", "机械革命 蛟龙 16 Pro".to_string()).flex_1(),
                            )
                            .child(
                                info_cell(
                                    "应用版本",
                                    format!("JiaoLong Control v{}", env!("CARGO_PKG_VERSION")),
                                )
                                .flex_1(),
                            )
                            .child(info_cell("开机自启", "计划任务「蛟龙」".to_string()).flex_1()),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(24.))
                            .child(info_cell("固件接口", vendor_value).flex_1())
                            .child(info_cell("显卡时钟驱动", gpu_driver.to_string()).flex_1())
                            .child(
                                info_cell("硬件写入前提", "管理员权限 + 交流电源".to_string())
                                    .flex_1(),
                            ),
                    ),
            )
    }
}

impl Render for Dashboard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_sliders(window, cx);
        let content = self.render_inner(cx);

        let root = div()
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
            );

        // Floating toast: overlays the page instead of pushing cards around.
        if let Some(notice) = &self.notice {
            root.child(notice_toast(notice))
        } else {
            root
        }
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
                .text_size(px(15.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme::text())
                .child(title),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(theme::muted())
                .ml(px(2.))
                .child(kicker),
        )
}

fn outline_action(id: &'static str, icon: IconName, label: &'static str) -> Stateful<Div> {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .h(px(42.))
        .px(px(18.))
        .bg(theme::white(0.04))
        .border_1()
        .border_color(theme::white(0.08))
        .rounded(px(theme::radius_small()))
        .cursor_pointer()
        .hover(|style| style.border_color(theme::accent().opacity(0.7)))
        .id(id)
        .child(
            Icon::new(icon)
                .with_size(Size::Size(px(16.)))
                .text_color(theme::secondary()),
        )
        .child(
            div()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme::text())
                .child(label),
        )
}

fn info_cell(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(5.))
        .child(
            div()
                .text_size(px(13.))
                .text_color(theme::muted())
                .child(label),
        )
        .child(
            div()
                .text_size(px(15.))
                .text_color(theme::text())
                .child(value),
        )
}

fn chip_with_dot(label: String, dot: Rgba, text_color: Rgba) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(11.))
        .bg(theme::white(0.04))
        .border_1()
        .border_color(theme::white(0.07))
        .rounded(px(999.))
        .child(div().size(px(5.)).rounded_full().bg(dot))
        .child(
            div()
                .text_size(px(13.5))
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
        .size(px(130.))
        .flex_shrink_0()
        .child(
            ProgressCircle::new(id)
                .value(mapped)
                .color(color)
                .with_size(Size::Size(px(170.)))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(1.))
                        .child(
                            div()
                                .font_family(theme::numeric_font())
                                .text_size(px(26.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(text_color)
                                .child(big),
                        )
                        .child(
                            div()
                                .text_size(px(13.))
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
                .text_size(px(13.))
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
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color)
                        .child(value),
                )
                .child(
                    div()
                        .pb(px(2.))
                        .text_size(px(13.))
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
                .text_size(px(13.5))
                .text_color(theme::muted())
                .child(label),
        )
        .child(
            div()
                .font_family(theme::numeric_font())
                .text_size(px(15.))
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
                .text_size(px(13.))
                .text_color(theme::muted())
                .child(label),
        )
        .child(
            div()
                .text_size(px(14.))
                .text_color(theme::text())
                .child(value),
        )
}

fn v_divider() -> Div {
    div()
        .w(px(1.))
        .h(px(30.))
        .bg(theme::white(0.06))
        .flex_shrink_0()
}

fn notice_toast(notice: &Notice) -> Div {
    let color = match notice.kind {
        NoticeKind::Info | NoticeKind::Success => theme::accent(),
        NoticeKind::Error => theme::amber(),
    };
    div()
        .absolute()
        .bottom(px(26.))
        .left(px(0.))
        .right(px(0.))
        .flex()
        .justify_center()
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .min_w(px(280.))
                .max_w(px(620.))
                .px(px(20.))
                .py(px(14.))
                .bg(rgb(0x232B38))
                .border_1()
                .border_color(color.opacity(0.5))
                .rounded(px(theme::radius()))
                .child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(color))
                .child(
                    div()
                        .text_size(px(14.5))
                        .text_color(theme::text())
                        .child(notice.text.clone()),
                ),
        )
}

/// Maps a UI mode to its saved fan preset slot (custom shares performance).
fn fan_preset_key(id: ModeId) -> (SystemMode, bool) {
    match id {
        ModeId::Performance => (SystemMode::Performance, false),
        ModeId::Balance => (SystemMode::Balance, false),
        ModeId::Quiet => (SystemMode::Quiet, false),
        ModeId::Custom => (SystemMode::Performance, true),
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

fn snap_step_u16(value: f32, min: u16, max: u16, step: u16) -> u16 {
    let step_i = i32::from(step).max(1);
    let min_i = i32::from(min);
    let max_i = i32::from(max);
    let clamped = (value.round() as i32).clamp(min_i, max_i);
    let steps = ((clamped - min_i) as f32 / step_i as f32).round() as i32;
    (min_i + steps * step_i).clamp(min_i, max_i) as u16
}

fn effective_gpu_range(settings: &ClockSettings) -> Option<(bool, u16)> {
    if settings.gpu_lock_enabled {
        Some((true, settings.gpu_lock_mhz))
    } else if settings.gpu_limit_enabled {
        Some((false, settings.gpu_limit_mhz))
    } else {
        None
    }
}

fn toggle_pill(on: bool) -> Div {
    let base = div()
        .flex()
        .items_center()
        .w(px(42.))
        .h(px(24.))
        .p(px(3.))
        .rounded_full()
        .bg(if on {
            theme::accent()
        } else {
            theme::white(0.12)
        });
    let base = if on {
        base.justify_end()
    } else {
        base.justify_start()
    };
    base.child(div().size(px(16.)).rounded_full().bg(if on {
        theme::on_accent()
    } else {
        theme::secondary()
    }))
}

fn startup_tile(
    id: &'static str,
    title: &'static str,
    hint: &'static str,
    on: bool,
) -> Stateful<Div> {
    let accent = theme::accent();
    div()
        .flex()
        .items_center()
        .justify_between()
        .flex_1()
        .h(px(72.))
        .px(px(16.))
        .bg(if on {
            accent.opacity(0.12)
        } else {
            theme::white(0.03)
        })
        .border_1()
        .border_color(if on {
            accent.opacity(0.6)
        } else {
            theme::white(0.06)
        })
        .rounded(px(10.))
        .cursor_pointer()
        .id(id)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(14.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(if on { accent } else { theme::text() })
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(theme::secondary())
                        .child(hint),
                ),
        )
        .child(toggle_pill(on))
}

fn toggle_switch(id: &'static str, on: bool) -> Stateful<Div> {
    let base = div()
        .flex()
        .items_center()
        .w(px(42.))
        .h(px(24.))
        .p(px(3.))
        .rounded_full()
        .bg(if on {
            theme::accent()
        } else {
            theme::white(0.12)
        })
        .cursor_pointer()
        .id(id);
    let base = if on {
        base.justify_end()
    } else {
        base.justify_start()
    };
    base.child(div().size(px(16.)).rounded_full().bg(if on {
        theme::on_accent()
    } else {
        theme::secondary()
    }))
}

fn sync_slider_state(
    state: &mut SliderState,
    min: f32,
    max: f32,
    value: f32,
    window: &mut Window,
    cx: &mut Context<SliderState>,
) {
    if (state.max_value() - max).abs() > f32::EPSILON {
        state.set_max(max, window, cx);
    }
    if (state.min_value() - min).abs() > f32::EPSILON {
        state.set_min(min, window, cx);
    }
    let current = match state.value() {
        SliderValue::Single(v) => v,
        SliderValue::Range(_, end) => end,
    };
    if (current - value).abs() > 0.01 {
        state.set_value(value, window, cx);
    }
}

fn step_u8(value: u8, delta: i32, min: u8, max: u8) -> u8 {
    (i32::from(value) + delta).clamp(i32::from(min), i32::from(max)) as u8
}
