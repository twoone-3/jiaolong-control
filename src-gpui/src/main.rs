//! JiaoLong Control — native desktop shell built with Rust + GPUI Kit.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod dashboard;
mod theme;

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

    let mut options = TitleBar::window_options();
    options.window_bounds = Some(WindowBounds::Windowed(Bounds::new(
        point(px(140.), px(90.)),
        size(px(1320.), px(860.)),
    )));
    options.window_min_size = Some(size(px(1120.), px(720.)));
    options.titlebar = Some(TitlebarOptions {
        title: Some("JiaoLong Control".into()),
        appears_transparent: true,
        traffic_light_position: None,
    });

    application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            // GPUI Kit starts in Light mode; the shell is a pure-black theme.
            Theme::change(ThemeMode::Dark, None, cx);

            open_window(options, cx, |_window, cx| cx.new(dashboard::Dashboard::new))
                .detach_and_log_err(cx);
        });
}
