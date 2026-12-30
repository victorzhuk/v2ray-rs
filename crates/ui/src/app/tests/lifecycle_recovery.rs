//! GTK App lifecycle proof against an isolated `v2ray-rsd`.
//!
//! These tests launch the real `App` with the daemon bridge and a private
//! daemon fixture. They cover recovery gating, failed settings saves, stale
//! dialog conflicts, and the quit barrier without any local store.

use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use relm4::component::Connector;
use v2ray_rs_core::models::{
    AppSettings, BackendConfig, BackendType, HealthCheckSettings, ManualNode, ProxyNode,
    RealDelaySettings, TransportSettings, TunConfig, VlessConfig,
};
use v2ray_rs_core::persistence::{AppPaths, load_settings, save_manual_nodes, save_settings};
use v2ray_rs_core::profile::AppProfile;
use v2ray_rs_protocol::{DaemonClient, ExpectedIdentity, Method, SettingsUpdateResult};

use super::*;

const STEP: Duration = Duration::from_secs(30);
const FIXTURE_NODE_UUID: &str = "11111111-1111-4111-8111-111111111111";

const FAKE_BACKEND: &str = r#"#!/bin/sh
case "${1:-}" in
  version)
    printf 'Xray 26.6.27\n'
    exit 0
    ;;
  check)
    exit 0
    ;;
  run)
    if [ "${2:-}" = "-test" ]; then
      exit 0
    fi
    if [ -n "${FAKE_BACKEND_PID_FILE:-}" ]; then
      printf '%s\n' "$$" > "$FAKE_BACKEND_PID_FILE"
    fi
    trap 'exit 0' TERM INT
    while :; do
      sleep 0.05
    done
    ;;
esac
exit 1
"#;

struct Fixture {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    paths: AppPaths,
    socket: PathBuf,
    target: crate::platform::DaemonTarget,
    child: Child,
    notify: UnixDatagram,
    _listener: TcpListener,
    backend_pid_file: PathBuf,
}

fn write_executable(path: &Path, body: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn daemon_binary_source() -> PathBuf {
    let path = match std::env::var_os("V2RAY_RSD_PATH") {
        Some(path) => PathBuf::from(path),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/v2ray-rsd"),
    };
    assert!(
        path.is_file(),
        "daemon binary missing at {}; run cargo build -p v2ray-rs-daemon",
        path.display()
    );
    path
}

impl Fixture {
    fn start(antidpi_journal: bool) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        let paths = AppPaths::for_profile_in(AppProfile::Test, &root);
        paths.ensure_dirs().unwrap();
        let socket = paths.daemon_socket_path().to_path_buf();
        let pid_file = root.join("v2ray-rsd.pid");
        let backend_pid_file = root.join("backend.pid");
        let fake_backend = root.join("bin/fake-xray");
        write_executable(&fake_backend, FAKE_BACKEND);

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let socks_port = listener.local_addr().unwrap().port();
        let settings = AppSettings {
            backend: BackendConfig {
                backend_type: BackendType::Xray,
                binary_path: Some(fake_backend),
                ..BackendConfig::default()
            },
            socks_port,
            http_port: if socks_port == 1081 { 1082 } else { 1081 },
            onboarding_complete: true,
            minimize_to_tray: false,
            notifications_enabled: false,
            auto_update_subscriptions: false,
            auto_update_geodata: false,
            health_check: HealthCheckSettings {
                enabled: false,
                ..HealthCheckSettings::default()
            },
            real_delay: RealDelaySettings {
                enabled: false,
                ..RealDelaySettings::default()
            },
            tun: TunConfig {
                interface_name: "tun0".into(),
                ..TunConfig::default()
            },
            ..AppSettings::default()
        };
        save_settings(&paths, &settings).unwrap();

        let node = ProxyNode::Vless(VlessConfig {
            address: "127.0.0.1".into(),
            port: 443,
            uuid: FIXTURE_NODE_UUID.into(),
            encryption: None,
            flow: None,
            transport: TransportSettings::Tcp,
            tls: None,
            remark: Some("fixture-node".into()),
        });
        save_manual_nodes(&paths, &[ManualNode::new(node)]).unwrap();

        if antidpi_journal {
            std::fs::write(paths.state_dir().join("antidpi.v1.json"), b"{}").unwrap();
        }

        let notify = UnixDatagram::bind(root.join("notify.sock")).unwrap();
        notify.set_nonblocking(true).unwrap();

        let stderr_log = std::fs::File::create(root.join("daemon.stderr")).unwrap();
        let mut command = Command::new(daemon_binary_source());
        command
            .arg("--profile")
            .arg("test")
            .arg("--config-dir")
            .arg(paths.config_dir())
            .arg("--data-dir")
            .arg(paths.data_dir())
            .arg("--cache-dir")
            .arg(paths.cache_dir())
            .arg("--runtime-dir")
            .arg(paths.runtime_dir())
            .arg("--state-dir")
            .arg(paths.state_dir())
            .arg("--socket")
            .arg(&socket)
            .arg("--pid-file")
            .arg(&pid_file)
            .arg("--log-level")
            .arg("info")
            .env("NOTIFY_SOCKET", root.join("notify.sock"))
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("xdg-config"))
            .env("XDG_DATA_HOME", root.join("xdg-data"))
            .env("XDG_CACHE_HOME", root.join("xdg-cache"))
            .env("XDG_STATE_HOME", root.join("xdg-state"))
            .env("XDG_RUNTIME_DIR", root.join("xdg-runtime"))
            .env("FAKE_BACKEND_PID_FILE", &backend_pid_file)
            .env_remove("V2RAY_RS_CONFIG_DIR")
            .env_remove("V2RAY_RS_DATA_DIR")
            .env_remove("V2RAY_RS_CACHE_DIR")
            .env_remove("V2RAY_RS_RUNTIME_DIR")
            .env_remove("V2RAY_RS_STATE_DIR")
            .env_remove("V2RAY_RS_SOCKET")
            .env_remove("V2RAY_RS_PROFILE")
            .env_remove("V2RAY_RS_PEER_GROUP")
            .env_remove("V2RAYRS_ANTIDPI_STATE")
            .env_remove("RUST_LOG")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(stderr_log))
            .process_group(0);
        let child = command.spawn().expect("spawn v2ray-rsd");
        let target = crate::platform::DaemonTarget::for_socket(socket.clone(), &paths);
        let mut fixture = Self {
            _tmp: tmp,
            root,
            paths,
            socket,
            target,
            child,
            notify,
            _listener: listener,
            backend_pid_file,
        };
        fixture.wait_ready();
        fixture
    }

    fn diagnostics(&self) -> String {
        let stderr = std::fs::read_to_string(self.root.join("daemon.stderr")).unwrap_or_default();
        let log = std::fs::read_to_string(self.paths.logs_dir().join("v2ray-rsd.log"))
            .unwrap_or_default();
        format!("stderr={stderr:?} log={log:?}")
    }

    fn wait_ready(&mut self) {
        let deadline = Instant::now() + STEP;
        let mut buf = [0u8; 64];
        loop {
            while let Ok(read) = self.notify.recv(&mut buf) {
                if buf[..read].starts_with(b"READY=1") {
                    return;
                }
            }
            if let Ok(Some(status)) = self.child.try_wait() {
                panic!(
                    "daemon exited before READY with {status}\n{}",
                    self.diagnostics()
                );
            }
            if Instant::now() >= deadline {
                panic!("daemon did not become ready\n{}", self.diagnostics());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let pid = self.child.id();
        let _ = nix::sys::signal::kill(
            nix::unistd::Pid::from_raw(-(pid as i32)),
            nix::sys::signal::Signal::SIGKILL,
        );
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = self.backend_pid_file;
    }
}

fn pump_until(timeout: Duration, predicate: impl Fn() -> bool) -> bool {
    let ctx = gtk::glib::MainContext::default();
    let start = Instant::now();
    loop {
        while ctx.pending() {
            ctx.iteration(false);
        }
        if predicate() {
            return true;
        }
        if start.elapsed() >= timeout {
            return false;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn pump_for(duration: Duration) {
    let ctx = gtk::glib::MainContext::default();
    let start = Instant::now();
    while start.elapsed() < duration {
        while ctx.pending() {
            ctx.iteration(false);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn find_button(widget: &gtk::Widget, label: &str) -> Option<gtk::Button> {
    if let Some(button) = widget.downcast_ref::<gtk::Button>()
        && button.label().as_deref() == Some(label)
    {
        return Some(button.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_button(&current, label) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn find_cleanup_banner(widget: &gtk::Widget) -> Option<adw::Banner> {
    if let Some(banner) = widget.downcast_ref::<adw::Banner>()
        && (banner.title().starts_with("Cleanup failed")
            || banner.title().starts_with("Manual recovery required"))
    {
        return Some(banner.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_cleanup_banner(&current) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn find_preferences_dialog(widget: &gtk::Widget) -> Option<adw::PreferencesDialog> {
    if let Some(dialog) = widget.downcast_ref::<adw::PreferencesDialog>() {
        return Some(dialog.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_preferences_dialog(&current) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn preferences_dialog(window: &gtk::Window) -> Option<adw::PreferencesDialog> {
    if let Some(found) = find_preferences_dialog(window.upcast_ref()) {
        return Some(found);
    }
    for toplevel in gtk::Window::list_toplevels() {
        if toplevel == *window {
            continue;
        }
        if let Some(found) = find_preferences_dialog(&toplevel) {
            return Some(found);
        }
    }
    None
}

fn find_preferences_row(widget: &gtk::Widget, title: &str) -> Option<adw::PreferencesRow> {
    if let Some(row) = widget.downcast_ref::<adw::PreferencesRow>()
        && row.title() == title
    {
        return Some(row.clone());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        if let Some(found) = find_preferences_row(&current, title) {
            return Some(found);
        }
        child = current.next_sibling();
    }
    None
}

fn toplevel_dump() -> String {
    fn walk(widget: &gtk::Widget, depth: usize, out: &mut String) {
        out.push_str(&format!(
            "{}{} visible={} mapped={}\n",
            "  ".repeat(depth),
            widget.type_().name(),
            widget.is_visible(),
            widget.is_mapped()
        ));
        if depth >= 2 {
            return;
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            walk(&current, depth + 1, out);
            child = current.next_sibling();
        }
    }
    let mut out = String::new();
    for toplevel in gtk::Window::list_toplevels() {
        walk(&toplevel, 0, &mut out);
    }
    out
}

fn action_button(window: &gtk::Window) -> gtk::Button {
    fn scan(widget: &gtk::Widget) -> Option<gtk::Button> {
        if let Some(button) = widget.downcast_ref::<gtk::Button>()
            && button
                .child()
                .is_some_and(|child| child.downcast::<adw::ButtonContent>().is_ok())
        {
            return Some(button.clone());
        }
        let mut child = widget.first_child();
        while let Some(current) = child {
            if let Some(found) = scan(&current) {
                return Some(found);
            }
            child = current.next_sibling();
        }
        None
    }
    scan(window.upcast_ref()).expect("main action button")
}

fn action_label(button: &gtk::Button) -> Option<String> {
    button
        .child()
        .and_then(|child| child.downcast::<adw::ButtonContent>().ok())
        .map(|content| content.label().to_string())
}

fn visible_alert_dialog(window: &gtk::Window) -> Option<adw::AlertDialog> {
    use adw::prelude::AdwApplicationWindowExt;

    window
        .downcast_ref::<adw::ApplicationWindow>()?
        .visible_dialog()?
        .downcast::<adw::AlertDialog>()
        .ok()
}

fn keepalive_row(dialog: &adw::PreferencesDialog) -> adw::SpinRow {
    let row = find_preferences_row(dialog.upcast_ref(), "TCP keepalive idle (seconds)")
        .expect("keepalive preference row")
        .downcast::<adw::SpinRow>()
        .expect("keepalive spin row");
    let page = row
        .ancestor(adw::PreferencesPage::static_type())
        .and_downcast::<adw::PreferencesPage>()
        .expect("Network preferences page");
    dialog.set_visible_page(&page);
    row
}

fn block_settings_writes(paths: &AppPaths) {
    let path = paths.settings_path();
    let _ = std::fs::remove_file(&path);
    std::fs::create_dir(&path).unwrap();
}

fn unblock_settings_writes(paths: &AppPaths) {
    let path = paths.settings_path();
    let _ = std::fs::remove_dir(&path);
}

fn collect_labels(widget: &gtk::Widget, out: &mut Vec<String>) {
    if let Some(label) = widget.downcast_ref::<gtk::Label>() {
        out.push(label.label().to_string());
    }
    let mut child = widget.first_child();
    while let Some(current) = child {
        collect_labels(&current, out);
        child = current.next_sibling();
    }
}

fn failure_toasts(window: &gtk::Window) -> Vec<String> {
    let mut texts = Vec::new();
    collect_labels(window.upcast_ref(), &mut texts);
    texts.retain(|text| text.contains("Failed to save settings"));
    texts
}

fn open_preferences(controller: &Connector<App>, window: &gtk::Window) -> adw::PreferencesDialog {
    controller.sender().emit(AppMsg::OpenPreferences(None));
    assert!(
        pump_until(STEP, || preferences_dialog(window).is_some()),
        "preferences dialog did not open:\n{}",
        toplevel_dump()
    );
    preferences_dialog(window).expect("preferences dialog")
}

fn quit_app(window: &gtk::Window) {
    window.close();
    assert!(
        pump_until(STEP, || !window.is_visible()),
        "window did not close on quit:\n{}",
        toplevel_dump()
    );
}

async fn daemon_save_settings(
    fixture: &Fixture,
    mutate: impl FnOnce(&mut AppSettings),
) -> AppSettings {
    let current = load_settings(&fixture.paths).unwrap();
    let mut next = current.clone();
    mutate(&mut next);
    let mut client = DaemonClient::connect(
        &fixture.socket,
        &ExpectedIdentity::from_paths(&fixture.paths),
    )
    .await
    .expect("connect daemon client");
    let result: SettingsUpdateResult = client
        .call_with_timeout(
            Method::SettingsUpdate {
                expected: current,
                next,
            },
            Duration::from_secs(10),
        )
        .await
        .expect("update daemon settings");
    result.settings
}

fn with_app(
    fixture: Fixture,
    body: impl FnOnce(Fixture, &Connector<App>, &gtk::Window, &tokio::runtime::Handle) + Send + 'static,
) {
    crate::gtk_test::run(move || {
        let paths = fixture.paths.clone();
        drive_app(
            &paths,
            fixture.target.clone(),
            |controller, window, handle| {
                body(fixture, controller, window, handle);
            },
        );
    });
}

fn drive_app(
    paths: &AppPaths,
    target: crate::platform::DaemonTarget,
    body: impl FnOnce(&Connector<App>, &gtk::Window, &tokio::runtime::Handle),
) {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    let _guard = rt.enter();
    let (snapshot_tx, _snapshot_rx) = tokio::sync::watch::channel(TraySnapshot::initial());
    *TRAY_SNAPSHOT_TX.lock().unwrap() = Some(snapshot_tx);

    let controller = App::builder().launch(AppInit {
        paths: paths.clone(),
        target,
        runner: ServiceRunner::default(),
    });
    let window = controller.widget().clone();
    window.present();
    body(&controller, window.upcast_ref(), rt.handle());
    drop(controller);
    pump_for(Duration::from_millis(50));
    *TRAY_SNAPSHOT_TX.lock().unwrap() = None;
}

#[test]
fn pending_daemon_recovery_blocks_connect_and_operator_recovery_clears_it() {
    let fixture = Fixture::start(true);
    with_app(fixture, |fixture, controller, window, _handle| {
        assert!(
            pump_until(STEP, || {
                find_cleanup_banner(window.upcast_ref()).is_some_and(|banner| banner.is_revealed())
            }),
            "daemon recovery banner did not appear:\n{}",
            toplevel_dump()
        );
        let button = action_button(window);
        assert_eq!(action_label(&button).as_deref(), Some("Connect"));
        assert!(!button.is_sensitive(), "pending recovery must gate connect");
        assert_eq!(
            find_cleanup_banner(window.upcast_ref())
                .expect("cleanup banner")
                .button_label()
                .as_deref(),
            Some("Operator recovery")
        );

        std::fs::remove_file(fixture.paths.state_dir().join("antidpi.v1.json")).unwrap();
        find_button(window.upcast_ref(), "Operator recovery")
            .expect("Operator recovery button")
            .emit_clicked();
        assert!(
            pump_until(STEP, || visible_alert_dialog(window).is_some()),
            "operator recovery confirmation did not appear:\n{}",
            toplevel_dump()
        );
        let alert = visible_alert_dialog(window).expect("recovery alert");
        find_button(alert.upcast_ref(), "Recover")
            .expect("Recover button")
            .emit_clicked();

        assert!(
            pump_until(STEP, || {
                !find_cleanup_banner(window.upcast_ref()).is_some_and(|banner| banner.is_revealed())
                    && action_button(window).is_sensitive()
            }),
            "recovery did not clear the banner and unlock connect:\n{}",
            toplevel_dump()
        );
        assert_eq!(
            action_label(&action_button(window)).as_deref(),
            Some("Connect")
        );
        quit_app(window);
        let _ = controller;
    });
}

#[test]
fn failed_keepalive_save_retains_draft_until_reconciled() {
    let fixture = Fixture::start(false);
    with_app(fixture, |fixture, controller, window, _handle| {
        let committed = load_settings(&fixture.paths).unwrap().tcp_keepalive_secs;
        let target = committed.saturating_add(7);
        let dialog = open_preferences(controller, window);
        let row = keepalive_row(&dialog);
        assert_eq!(row.value(), f64::from(committed));

        block_settings_writes(&fixture.paths);
        row.set_text(&target.to_string());
        row.update();
        assert_eq!(row.value(), f64::from(target));
        assert!(
            pump_until(STEP, || !failure_toasts(window).is_empty()),
            "the failed keepalive save was not reported"
        );
        assert_eq!(
            row.value(),
            f64::from(target),
            "a rejected draft stays visible until reconciliation"
        );

        unblock_settings_writes(&fixture.paths);
        dialog.close();
        assert!(pump_until(STEP, || preferences_dialog(window).is_none()));
        let dialog = open_preferences(controller, window);
        let row = keepalive_row(&dialog);
        assert_eq!(row.value(), f64::from(committed));
        row.set_text(&target.to_string());
        row.update();
        assert!(
            pump_until(STEP, || {
                load_settings(&fixture.paths)
                    .is_ok_and(|settings| settings.tcp_keepalive_secs == target)
            }),
            "retrying the keepalive value did not persist it"
        );
        dialog.close();
        assert!(pump_until(STEP, || preferences_dialog(window).is_none()));
        quit_app(window);
    });
}

#[test]
fn external_settings_change_makes_stale_dialog_edit_conflict_and_retry() {
    let fixture = Fixture::start(false);
    with_app(fixture, |fixture, controller, window, handle| {
        let initial = load_settings(&fixture.paths).unwrap().tcp_keepalive_secs;
        let external = initial.saturating_add(11);
        let target = initial.saturating_add(7);
        let dialog = open_preferences(controller, window);
        let row = keepalive_row(&dialog);
        assert_eq!(row.value(), f64::from(initial));

        let saved = handle.block_on(daemon_save_settings(&fixture, |settings| {
            settings.tcp_keepalive_secs = external;
        }));
        assert_eq!(saved.tcp_keepalive_secs, external);
        assert!(
            pump_until(STEP, || {
                controller
                    .model()
                    .bridge
                    .settings_snapshot()
                    .is_ok_and(|settings| settings.tcp_keepalive_secs == external)
                    && controller.model().desktop.settings.tcp_keepalive_secs == external
            }),
            "the app did not adopt the external daemon settings"
        );

        row.set_text(&target.to_string());
        row.update();
        assert!(
            pump_until(STEP, || {
                failure_toasts(window)
                    .iter()
                    .any(|toast| toast.contains("Settings changed"))
            }),
            "stale dialog edit did not report a conflict: {:?}",
            failure_toasts(window)
        );
        assert_eq!(
            row.value(),
            f64::from(target),
            "a rejected dialog draft stays visible until reconciliation"
        );
        assert_eq!(
            load_settings(&fixture.paths).unwrap().tcp_keepalive_secs,
            external,
            "stale edit must not regress the committed external value"
        );

        dialog.close();
        assert!(pump_until(STEP, || preferences_dialog(window).is_none()));
        let dialog = open_preferences(controller, window);
        let row = keepalive_row(&dialog);
        assert_eq!(row.value(), f64::from(external));
        row.set_text(&target.to_string());
        row.update();
        assert!(
            pump_until(STEP, || {
                load_settings(&fixture.paths)
                    .is_ok_and(|settings| settings.tcp_keepalive_secs == target)
            }),
            "retry after conflict reconciliation did not persist"
        );
        dialog.close();
        assert!(pump_until(STEP, || preferences_dialog(window).is_none()));
        quit_app(window);
    });
}

#[test]
fn failed_settings_save_during_quit_reports_once_and_keeps_window() {
    let fixture = Fixture::start(false);
    with_app(fixture, |fixture, controller, window, _handle| {
        let committed = load_settings(&fixture.paths).unwrap();
        let mut next = committed.clone();
        let target = committed.tcp_keepalive_secs.saturating_add(5);
        next.tcp_keepalive_secs = target;
        let baseline = SettingsBaseline::new(&committed);
        block_settings_writes(&fixture.paths);

        controller.sender().emit(AppMsg::SettingsChanged(
            1,
            1,
            next.clone(),
            baseline.clone(),
        ));
        controller.sender().emit(AppMsg::CloseRequested);

        assert!(
            pump_until(STEP, || {
                let mut labels = Vec::new();
                collect_labels(window.upcast_ref(), &mut labels);
                labels
                    .iter()
                    .any(|label| label.contains("Your edits were not saved"))
            }),
            "failed save during quit was not reported:\n{}",
            toplevel_dump()
        );
        assert!(window.is_visible(), "failed edit must keep the window");
        let mut labels = Vec::new();
        collect_labels(window.upcast_ref(), &mut labels);
        assert_eq!(
            labels
                .iter()
                .filter(|label| label.contains("Your edits were not saved"))
                .count(),
            1,
            "unsaved edits must be reported once"
        );

        unblock_settings_writes(&fixture.paths);
        controller.sender().emit(AppMsg::CloseRequested);
        pump_for(Duration::from_millis(300));
        assert!(
            window.is_visible(),
            "a retried quit before reconciliation must keep the window"
        );
        assert!(
            controller.model().desktop.settings_save_error.is_some(),
            "a retried quit must not clear the rejected edit marker"
        );

        controller
            .sender()
            .emit(AppMsg::SettingsChanged(1, 2, next, baseline));
        assert!(
            pump_until(STEP, || {
                controller.model().desktop.settings_save_error.is_none()
                    && load_settings(&fixture.paths)
                        .is_ok_and(|settings| settings.tcp_keepalive_secs == target)
            }),
            "explicitly saving the rejected edit did not reconcile it:\n{}",
            toplevel_dump()
        );
        quit_app(window);
    });
}
