pub(crate) mod fixture;
pub(crate) mod lifecycle;
pub(crate) mod shell;

use gpui_kit::{AppContext as _, QuitMode, TaskExt as _, WindowOptions, px, size};

use crate::gpui_app::fixture::{build_fixture_state, fixture_callbacks};
use crate::gpui_app::lifecycle::CloseDecision;
use crate::gpui_app::shell::ShellView;
use crate::platform;

/// Stage 3 production entry guard when compiled with `--no-default-features --features gpui-ui`.
/// Preserves non-graphical CLI commands (`--help`, `--version`, `--reset-instance`)
/// without reading profiles or launching a graphical preview.
pub fn run_production_placeholder() -> Result<(), String> {
    let ctx = platform::init_early_context()?;
    let _lock = platform::acquire_lock_or_exit(&ctx.paths)?;
    if platform::handle_reset_if_requested(&ctx)? {
        return Ok(());
    }
    Err(
        "GPUI production entry is gated on workflow parity (Stage 4); run the fixture shell via \
         `cargo run -p v2ray-rs-ui --no-default-features --features gpui-ui,geodata-fetch --example gpui_shell`"
            .to_string(),
    )
}

/// Launches the fixture-only GPUI shell with guarded graphical display checks
/// and `QuitMode::Explicit` so window close routes through [`lifecycle::WindowLifecycle`].
pub fn run_fixture_shell() -> Result<(), String> {
    let _backend = platform::check_graphical_display_env()?;
    let state = build_fixture_state();
    let callbacks = fixture_callbacks();

    gpui_kit::application()
        .with_quit_mode(QuitMode::Explicit)
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            let options = WindowOptions {
                window_bounds: Some(gpui_kit::WindowBounds::Windowed(
                    gpui_kit::Bounds::centered(None, size(px(1000.0), px(720.0)), cx),
                )),
                ..WindowOptions::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                let view = cx.new(|cx| ShellView::new(state, callbacks, cx));
                let view_for_close = view.clone();
                window.on_window_should_close(cx, move |_window, cx| {
                    let decision = view_for_close.update(cx, |shell, _| {
                        let desktop = &shell.state.desktop;
                        let host_registered = shell.state.lifecycle.tray_host_registered;
                        shell
                            .state
                            .lifecycle
                            .on_close_requested(desktop, host_registered)
                    });
                    match decision {
                        CloseDecision::Hide => true,
                        CloseDecision::StartQuit => {
                            cx.quit();
                            true
                        }
                        CloseDecision::KeepVisibleForAttention => false,
                    }
                });
                view
            })
            .detach_and_log_err(cx);
        });

    Ok(())
}
