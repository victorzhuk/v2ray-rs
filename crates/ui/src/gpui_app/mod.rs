pub(crate) mod fixture;
pub(crate) mod lifecycle;
pub(crate) mod live;
pub(crate) mod preferences;
pub(crate) mod shell;
pub(crate) mod theme;
pub(crate) mod workflows;

use gpui_kit::{AppContext as _, QuitMode, TaskExt as _, TitlebarOptions, WindowOptions, px, size};

use crate::gpui_app::fixture::{build_fixture_state, fixture_callbacks};
use crate::gpui_app::lifecycle::CloseDecision;
use crate::gpui_app::shell::ShellView;
use crate::platform;

/// Production entry for `--no-default-features --features gpui-ui,geodata-fetch`.
pub fn run_production() -> Result<(), String> {
    live::run_production_gpui()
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
            shell::bind_global_keys(cx);
            theme::load_builtin_themes(cx);
            let options = WindowOptions {
                window_bounds: Some(gpui_kit::WindowBounds::Windowed(
                    gpui_kit::Bounds::centered(None, size(px(1000.0), px(720.0)), cx),
                )),
                titlebar: Some(TitlebarOptions {
                    title: Some("V2Ray Manager".into()),
                    ..TitlebarOptions::default()
                }),
                window_min_size: Some(size(px(640.0), px(480.0))),
                ..WindowOptions::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                theme::apply_theme_preference(&state.desktop.settings.appearance, Some(window), cx);
                let view = cx.new(|cx| ShellView::new(state, callbacks, window, cx));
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
