//! Startup pattern adapted from GPUI Kit Getting Started (Apache-2.0 examples):
//! https://gpui-kit.com/docs/getting-started
mod project_view;
mod root;
mod showcase;
mod start_screen;

use gpui_kit::*;
use plintel_ui::theme::ThemeMode;
use root::RootView;
use showcase::Showcase;

fn main() {
  tracing_subscriber::fmt()
    .with_env_filter(
      tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
    )
    .init();

  let showcase = std::env::args_os().any(|arg| arg == "--showcase");
  gpui_kit::application()
    .with_assets(plintel_ui::assets::Assets)
    .run(move |cx| {
      let mode = ThemeMode::Light;
      plintel_ui::init(cx, mode);
      if showcase {
        gpui_kit::open_window(Default::default(), cx, |window, cx| {
          cx.new(|cx| Showcase::new(window, cx))
        })
        .detach_and_log_err(cx);
      } else {
        let options = WindowOptions {
          window_min_size: Some(size(px(420.), px(320.))),
          ..Default::default()
        };
        gpui_kit::open_window(options, cx, move |window, cx| {
          window.set_window_title("Plintel");
          cx.new(|cx| RootView::new(mode, window, cx))
        })
        .detach_and_log_err(cx);
      }
    });
}
