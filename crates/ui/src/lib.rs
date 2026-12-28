#![cfg_attr(
    not(any(feature = "gpui-ui", feature = "gtk-ui")),
    allow(dead_code, unused_imports)
)]

#[cfg(feature = "gtk-ui")]
pub(crate) mod app;
mod cli;
#[cfg(feature = "gtk-ui")]
mod config_preview;
#[cfg(feature = "gtk-ui")]
mod connection;
pub(crate) mod desktop;
#[cfg(feature = "gpui-ui")]
pub mod gpui_app;
#[cfg(all(test, feature = "gtk-ui"))]
mod gtk_test;
pub mod i18n;
pub(crate) mod logging;
#[cfg(feature = "gtk-ui")]
mod logs;
#[cfg(feature = "gtk-ui")]
mod nodes;
pub(crate) mod platform;
#[cfg(feature = "gtk-ui")]
mod preferences;
#[cfg(any(feature = "gtk-ui", feature = "gpui-ui"))]
pub(crate) mod qual_workload;
#[cfg(feature = "gtk-ui")]
mod subscriptions;
#[cfg(feature = "gtk-ui")]
mod wizard;

#[allow(unused_imports)]
pub(crate) use v2ray_rs_core::failure_streak;
pub use v2ray_rs_core::workspace::WorkspaceStore;
pub(crate) use v2ray_rs_core::{geodata_service, workspace};

#[cfg(feature = "gpui-ui")]
pub fn run() {
    if let Err(err) = gpui_app::run_production() {
        eprintln!("v2ray-rs startup failed: {err}");
        std::process::exit(1);
    }
}

#[cfg(all(feature = "gtk-ui", not(feature = "gpui-ui")))]
pub use app::run;

#[cfg(all(feature = "gtk-ui", feature = "gpui-ui"))]
pub use app::run as run_gtk;

#[cfg(not(any(feature = "gtk-ui", feature = "gpui-ui")))]
pub fn run() {
    if let Err(err) = run_no_frontend() {
        eprintln!("v2ray-rs startup failed: {err}");
        std::process::exit(1);
    }
}

#[cfg(not(any(feature = "gtk-ui", feature = "gpui-ui")))]
fn run_no_frontend() -> Result<(), String> {
    let ctx = platform::init_early_context()?;
    let _lock = platform::acquire_lock_or_exit(&ctx.paths)?;
    if platform::handle_reset_if_requested(&ctx)? {
        return Ok(());
    }
    Err(
        "no UI frontend compiled (enable `gtk-ui` or `gpui-ui` Cargo feature to launch the desktop UI)"
            .to_string(),
    )
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn active_window() -> Option<relm4::gtk::Window> {
    use relm4::gtk::prelude::{Cast, GtkApplicationExt};
    relm4::gtk::gio::Application::default()
        .and_then(|app| app.downcast::<relm4::gtk::Application>().ok())
        .and_then(|app| app.active_window())
}
