//! JiaoLong Control — native desktop shell built with Rust + GPUI Kit.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dashboard;
mod theme;
mod tray;

use gpui_kit::component::{Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use tracing_subscriber::EnvFilter;

fn main() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    let _ = tracing_subscriber::fmt().with_env_filter(filter).try_init();
    tracing::info!(
        version = env!("CARGO_PKG_VERSION"),
        "starting JiaoLong Control"
    );

    // Silent start: the scheduled task passes `--silent` when the setting is on;
    // the window is created hidden and telemetry sampling starts paused.
    let settings = jlc_app::AppSettings::load();
    let silent = settings.silent_start && std::env::args().any(|arg| arg == jlc_app::SILENT_ARG);

    let mut options = TitleBar::window_options();
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(
        point(px(120.), px(70.)),
        size(px(1400.), px(880.)),
    )));
    options.window_min_size = Some(size(px(1200.), px(760.)));
    options.titlebar = Some(TitlebarOptions {
        title: Some("JiaoLong Control".into()),
        appears_transparent: true,
        traffic_light_position: None,
    });
    if silent {
        options.show = false;
        options.focus = false;
    }

    application()
        .with_assets(gpui_kit::assets::AllAssets)
        .run(move |cx| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);

            open_window(options, cx, move |window, cx| {
                let dashboard = cx.new(|cx| dashboard::Dashboard::new(cx, silent));
                let weak = dashboard.downgrade();
                window.on_window_should_close(cx, move |window, cx| {
                    weak.update(cx, |this, cx| this.on_close_requested(window, cx))
                        .unwrap_or(true)
                });
                match tray::window_hwnd(window).and_then(tray::spawn) {
                    Some(handle) => {
                        dashboard.update(cx, |this, _| this.attach_tray(handle));
                    }
                    None => {
                        // Never leave a silent launch invisible without a tray icon.
                        if let Some(hwnd) = tray::window_hwnd(window) {
                            tray::show_main_window(hwnd);
                        }
                        dashboard.update(cx, |this, cx| this.resume_from_tray(cx));
                    }
                }
                dashboard
            })
            .detach_and_log_err(cx);
        });
}
