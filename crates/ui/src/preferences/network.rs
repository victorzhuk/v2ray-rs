use adw::prelude::*;
use relm4::adw;
use relm4::gtk;
use relm4::gtk::glib;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use v2ray_rs_core::backend::{DetectedBackend, detect_all, validate_custom_path};
use v2ray_rs_core::geodata_index::GeodataIndexManager;
use v2ray_rs_core::models::{
    AppSettings, AutoResolveStrategy, BackendConfig, BackendType, ValidationError,
};
use v2ray_rs_core::persistence::AppPaths;

use crate::desktop::bridge::DaemonBridge;
use crate::i18n::tr;

use super::{
    SettingsCallback, SettingsObservers, ToastCallback, clear_preferences_group,
    current_backend_status, emit, render_detected_backends, set_current_backend_status,
    subscribe_settings,
};

pub(super) fn build_network_page(
    state: &Rc<RefCell<AppSettings>>,
    cb: &SettingsCallback,
    settings_observers: &SettingsObservers,
    bridge: Arc<DaemonBridge>,
    paths: &AppPaths,
    toast_cb: &ToastCallback,
) -> adw::PreferencesPage {
    let page = adw::PreferencesPage::builder()
        .title(tr("Network"))
        .icon_name("network-server-symbolic")
        .build();

    let s = state.borrow();
    let backend_type = s.backend.backend_type;

    let backend_group = adw::PreferencesGroup::builder()
        .title(tr("Backend"))
        .description(tr("Select proxy backend"))
        .build();
    let detected_state = Rc::new(RefCell::new(Vec::<DetectedBackend>::new()));
    let backend_loading_row = adw::ActionRow::builder()
        .title("Scanning installed backends")
        .subtitle("Checking common paths and backend version output")
        .activatable(false)
        .build();
    let backend_loading_spinner = gtk::Spinner::builder()
        .spinning(true)
        .valign(gtk::Align::Center)
        .build();
    backend_loading_row.add_suffix(&backend_loading_spinner);
    backend_group.add(&backend_loading_row);
    page.add(&backend_group);

    let custom_group = adw::PreferencesGroup::builder()
        .title("Custom Backend Path")
        .description("Validate and use a manually provided backend binary")
        .build();

    let custom_type_row = adw::ComboRow::builder()
        .title("Backend type")
        .model(&gtk::StringList::new(&["v2ray", "xray", "sing-box"]))
        .selected(s.backend.backend_type.to_index())
        .build();
    custom_group.add(&custom_type_row);

    let custom_path_row = adw::EntryRow::builder()
        .title("Binary path")
        .text(
            s.backend
                .binary_path
                .as_ref()
                .map(|path| path.display().to_string())
                .unwrap_or_default(),
        )
        .build();
    custom_group.add(&custom_path_row);

    let custom_status_row = adw::ActionRow::builder()
        .title("Custom path status")
        .subtitle(current_backend_status(&s, &[]))
        .build();
    custom_group.add(&custom_status_row);

    let validate_custom_row = adw::ActionRow::builder().title("Custom path").build();
    let validate_custom_spinner = gtk::Spinner::builder()
        .visible(false)
        .valign(gtk::Align::Center)
        .build();
    let validate_custom_btn = gtk::Button::builder()
        .label("Validate & Use")
        .css_classes(["suggested-action"])
        .build();
    validate_custom_row.add_suffix(&validate_custom_spinner);
    validate_custom_row.add_suffix(&validate_custom_btn);
    custom_group.add(&validate_custom_row);
    page.add(&custom_group);

    let ports_group = adw::PreferencesGroup::builder()
        .title(tr("Proxy Ports"))
        .build();

    let socks_row = adw::SpinRow::builder()
        .title(tr("SOCKS5 Port"))
        .adjustment(&gtk::Adjustment::new(
            s.socks_port as f64,
            1024.0,
            65535.0,
            1.0,
            0.0,
            0.0,
        ))
        .build();
    ports_group.add(&socks_row);

    let http_row = adw::SpinRow::builder()
        .title(tr("HTTP Port"))
        .adjustment(&gtk::Adjustment::new(
            s.http_port as f64,
            1024.0,
            65535.0,
            1.0,
            0.0,
            0.0,
        ))
        .build();
    ports_group.add(&http_row);

    let ports_error = gtk::Label::builder()
        .css_classes(["error"])
        .halign(gtk::Align::Start)
        .wrap(true)
        .visible(false)
        .build();
    ports_group.add(&ports_error);

    let idle_timeout_row = adw::SpinRow::builder()
        .title("Idle connection timeout (seconds)")
        .subtitle(
            "v2ray and xray only. sing-box ignores it. Streams idle longer than this are closed",
        )
        .adjustment(&gtk::Adjustment::new(
            s.idle_timeout_secs as f64,
            60.0,
            86400.0,
            30.0,
            0.0,
            0.0,
        ))
        .build();
    ports_group.add(&idle_timeout_row);

    // Only the xray generator emits `wsSettings.heartbeatPeriod`; leaving the
    // control live on the other backends would offer a setting that does nothing.
    let ws_heartbeat_row = adw::SpinRow::builder()
        .title("WebSocket ping interval (seconds)")
        .subtitle("xray only. 0 disables. Keeps NATs and middleboxes from dropping idle ws tunnels")
        .sensitive(backend_type == BackendType::Xray)
        .adjustment(&gtk::Adjustment::new(
            s.ws_heartbeat_secs as f64,
            0.0,
            600.0,
            5.0,
            0.0,
            0.0,
        ))
        .build();
    ports_group.add(&ws_heartbeat_row);

    ports_group.add(&build_tcp_keepalive_row(state, cb, settings_observers));

    let listen_address_row = adw::EntryRow::builder()
        .title("Listen address")
        .text(s.listen_address.as_str())
        .show_apply_button(true)
        .build();
    let listen_address_status = adw::ActionRow::builder()
        .title("Listen address status")
        .subtitle(listen_address_status_text(&s.listen_address))
        .build();
    ports_group.add(&listen_address_row);
    ports_group.add(&listen_address_status);
    page.add(&ports_group);

    let sub_group = adw::PreferencesGroup::builder()
        .title(tr("Subscriptions"))
        .build();

    let auto_update_row = adw::SwitchRow::builder()
        .title(tr("Auto-update subscriptions"))
        .active(s.auto_update_subscriptions)
        .build();
    sub_group.add(&auto_update_row);

    let interval_row = adw::SpinRow::builder()
        .title(tr("Update interval (hours)"))
        .sensitive(s.auto_update_subscriptions)
        .adjustment(&gtk::Adjustment::new(
            (s.subscription_update_interval_secs / 3600) as f64,
            1.0,
            168.0,
            1.0,
            0.0,
            0.0,
        ))
        .build();
    sub_group.add(&interval_row);
    page.add(&sub_group);

    let geodata_group = adw::PreferencesGroup::builder().title("GeoData").build();

    let index_manager = GeodataIndexManager::new(paths);

    let geodata_status = geodata_status_text(&index_manager, backend_type);

    let geodata_row = adw::ActionRow::builder()
        .title("GeoData Status")
        .subtitle(geodata_status)
        .build();
    geodata_group.add(&geodata_row);

    let geodata_btn_box = gtk::Box::builder()
        .orientation(gtk::Orientation::Horizontal)
        .spacing(6)
        .halign(gtk::Align::End)
        .build();

    let geodata_update_btn = gtk::Button::builder()
        .label("Update Now")
        .css_classes(["suggested-action"])
        .build();
    geodata_btn_box.append(&geodata_update_btn);

    let geodata_spinner = gtk::Spinner::builder()
        .visible(false)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::Center)
        .build();
    geodata_btn_box.append(&geodata_spinner);

    let geodata_toolbar_row = adw::ActionRow::builder().activatable(false).build();
    geodata_toolbar_row.add_suffix(&geodata_btn_box);
    geodata_group.add(&geodata_toolbar_row);
    page.add(&geodata_group);

    {
        let btn = geodata_update_btn.clone();
        let spinner = geodata_spinner.clone();
        let status_row = geodata_row.clone();
        let paths = paths.clone();
        let st = state.clone();
        let bridge = bridge.clone();

        geodata_update_btn.connect_clicked(move |_| {
            btn.set_sensitive(false);
            spinner.set_visible(true);
            spinner.start();

            let backend_type = st.borrow().backend.backend_type;
            let paths_for_status = paths.clone();
            let receipt = bridge.geodata_refresh();

            let btn_clone = btn.clone();
            let spinner_clone = spinner.clone();
            let status_row_clone = status_row.clone();

            glib::MainContext::default().spawn_local(async move {
                let result = receipt.await;

                spinner_clone.stop();
                spinner_clone.set_visible(false);
                btn_clone.set_sensitive(true);

                match result {
                    Ok(Ok(_)) => {
                        if let Ok(Some(index)) =
                            GeodataIndexManager::new(&paths_for_status).load_index(backend_type)
                        {
                            let last_refresh = index
                                .last_refresh
                                .map(|dt| {
                                    let local: chrono::DateTime<chrono::Local> = dt.into();
                                    local.format("%Y-%m-%d %H:%M").to_string()
                                })
                                .unwrap_or_else(|| "Never".to_string());
                            status_row_clone.set_subtitle(&format!(
                                "Last refresh: {} | GeoIP: {} entries | GeoSite: {} entries",
                                last_refresh, index.tag_counts.0, index.tag_counts.1
                            ));
                        }
                    }
                    Ok(Err(err)) => {
                        status_row_clone.set_subtitle(&format!("Error: {}", err));
                    }
                    Err(_) => {
                        status_row_clone
                            .set_subtitle("Error: geodata refresh request was cancelled");
                    }
                }
            });
        });
    }

    let resolve_group = adw::PreferencesGroup::builder().title("Connection").build();

    let resolve_row = adw::ComboRow::builder()
        .title("Auto-resolve strategy")
        .model(&gtk::StringList::new(&[
            "List order",
            "Lowest latency",
            "Random",
            "Last successful",
        ]))
        .selected(match s.auto_resolve_strategy {
            AutoResolveStrategy::ListOrder => 0,
            AutoResolveStrategy::LowestLatency => 1,
            AutoResolveStrategy::Random => 2,
            AutoResolveStrategy::LastSuccessful => 3,
        })
        .build();
    resolve_group.add(&resolve_row);
    page.add(&resolve_group);

    let real_delay_group = adw::PreferencesGroup::builder()
        .title("Real Delay")
        .description("End-to-end latency probe through an ephemeral backend instance")
        .build();

    let real_delay_enabled_row = adw::SwitchRow::builder()
        .title("Enabled")
        .active(s.real_delay.enabled)
        .build();
    real_delay_group.add(&real_delay_enabled_row);

    let real_delay_url_row = adw::EntryRow::builder()
        .title("Test URL")
        .text(&s.real_delay.test_url)
        .show_apply_button(true)
        .build();
    real_delay_group.add(&real_delay_url_row);

    let real_delay_timeout_row = adw::SpinRow::builder()
        .title("Timeout (ms)")
        .adjustment(&gtk::Adjustment::new(
            s.real_delay.timeout_ms as f64,
            500.0,
            60000.0,
            500.0,
            0.0,
            0.0,
        ))
        .build();
    real_delay_group.add(&real_delay_timeout_row);

    let real_delay_use_for_lowest_row = adw::SwitchRow::builder()
        .title("Use for Lowest Latency strategy")
        .subtitle("Prefer real delay over TCP ping when sorting by latency")
        .active(s.real_delay.use_for_lowest_latency)
        .build();
    real_delay_group.add(&real_delay_use_for_lowest_row);

    let real_delay_preset_row = adw::ComboRow::builder()
        .title("Test URL Preset")
        .model(&gtk::StringList::new(&[
            "Google (gstatic.com)",
            "Cloudflare",
            "Apple",
        ]))
        .build();
    real_delay_group.add(&real_delay_preset_row);

    page.add(&real_delay_group);

    let health_check_group = adw::PreferencesGroup::builder()
        .title("Connection health")
        .build();

    let health_check_enabled_row = adw::SwitchRow::builder()
        .title("Check connection health")
        .active(s.health_check.enabled)
        .build();
    health_check_group.add(&health_check_enabled_row);

    let health_check_failover_row = adw::SwitchRow::builder()
        .title("Reconnect when the proxy stops responding")
        .active(s.health_check.failover)
        .build();
    health_check_group.add(&health_check_failover_row);

    page.add(&health_check_group);

    drop(s);

    // One token guards custom-path validation results: any change to the
    // validated inputs (custom path, backend type, backend selection)
    // invalidates an in-flight result so it can no longer overwrite
    // `settings.backend`.
    let validation_generation = Rc::new(Cell::new(0_u64));
    let suppress = Rc::new(Cell::new(false));
    let tracked_backend = Rc::new(RefCell::new(backend_selection(&state.borrow())));
    let invalidate_validation = {
        let validation_generation = validation_generation.clone();
        let validate_custom_spinner = validate_custom_spinner.clone();
        let validate_custom_btn = validate_custom_btn.clone();
        Rc::new(move || {
            invalidate_validation(&validation_generation);
            // A discarded result would otherwise leave the spinner running
            // and the button disabled forever.
            validate_custom_spinner.stop();
            validate_custom_spinner.set_visible(false);
            validate_custom_btn.set_sensitive(true);
        })
    };
    {
        let invalidate = invalidate_validation.clone();
        let suppress = suppress.clone();
        custom_path_row.connect_changed(move |_| {
            if suppress.get() {
                return;
            }
            invalidate();
        });
    }
    {
        let invalidate = invalidate_validation.clone();
        let suppress = suppress.clone();
        custom_type_row.connect_selected_notify(move |_| {
            if suppress.get() {
                return;
            }
            invalidate();
        });
    }

    {
        let backend_group = backend_group.clone();
        let st = state.clone();
        let cb = cb.clone();
        let detected_state = detected_state.clone();
        let custom_status_row = custom_status_row.clone();
        glib::MainContext::default().spawn_local(async move {
            match tokio::task::spawn_blocking(detect_all).await {
                Ok(detected) => {
                    *detected_state.borrow_mut() = detected.clone();
                    render_detected_backends(
                        &backend_group,
                        &detected,
                        &st,
                        &cb,
                        &detected_state,
                        &custom_status_row,
                    );
                    let settings = st.borrow();
                    set_current_backend_status(&custom_status_row, &settings, &detected);
                }
                Err(err) => {
                    clear_preferences_group(&backend_group);
                    let row = adw::ActionRow::builder()
                        .title("Backend scan failed")
                        .subtitle(err.to_string())
                        .sensitive(false)
                        .build();
                    backend_group.add(&row);
                    custom_status_row
                        .set_subtitle("Backend scan failed. You can still validate a custom path.");
                }
            }
        });
    }

    {
        let st = state.clone();
        let cb = cb.clone();
        let custom_type_row = custom_type_row.clone();
        let custom_path_row = custom_path_row.clone();
        let custom_status_row = custom_status_row.clone();
        let validate_custom_btn = validate_custom_btn.clone();
        let validate_custom_spinner = validate_custom_spinner.clone();
        let detected_state = detected_state.clone();
        validate_custom_btn.clone().connect_clicked(move |_| {
            let path_text = custom_path_row.text().trim().to_string();
            if path_text.is_empty() {
                custom_status_row.set_subtitle("Enter a path to validate");
                return;
            }

            let backend_type =
                BackendType::from_index(custom_type_row.selected()).unwrap_or(BackendType::Xray);
            let request_id = validation_generation.get().wrapping_add(1);
            validation_generation.set(request_id);
            validate_custom_btn.set_sensitive(false);
            validate_custom_spinner.set_visible(true);
            validate_custom_spinner.start();
            custom_status_row.set_subtitle("Validating custom backend path...");

            let st = st.clone();
            let cb = cb.clone();
            let custom_status_row = custom_status_row.clone();
            let validate_custom_btn = validate_custom_btn.clone();
            let validate_custom_spinner = validate_custom_spinner.clone();
            let detected_state = detected_state.clone();
            let validation_generation = validation_generation.clone();
            glib::MainContext::default().spawn_local(async move {
                let path = std::path::PathBuf::from(path_text);
                let result = tokio::task::spawn_blocking(move || {
                    validate_custom_path(&path, backend_type).map_err(|err| err.to_string())
                })
                .await;

                if validation_generation.get() != request_id {
                    return;
                }

                validate_custom_spinner.stop();
                validate_custom_spinner.set_visible(false);
                validate_custom_btn.set_sensitive(true);

                match result {
                    Ok(Ok(detected_backend)) => {
                        let mut settings = st.borrow_mut();
                        settings.backend = BackendConfig {
                            backend_type: detected_backend.backend_type,
                            binary_path: Some(detected_backend.binary_path),
                            config_output_dir: settings.backend.config_output_dir.clone(),
                        };
                        let detected = detected_state.borrow();
                        set_current_backend_status(&custom_status_row, &settings, &detected);
                        drop(detected);
                        drop(settings);
                        emit(&st, &cb);
                    }
                    Ok(Err(err)) => {
                        custom_status_row.set_subtitle(&err);
                    }
                    Err(err) => {
                        custom_status_row.set_subtitle(&format!("Validation task failed: {err}"));
                    }
                }
            });
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let http_row = http_row.clone();
        let ports_error = ports_error.clone();
        let suppress = suppress.clone();
        socks_row.connect_changed(move |row| {
            if suppress.get() {
                return;
            }
            let socks = row.value() as u16;
            let http = http_row.value() as u16;
            if let Some(message) = proxy_ports_error(socks, http) {
                ports_error.set_text(&message);
                ports_error.set_visible(true);
                return;
            }
            ports_error.set_visible(false);
            st.borrow_mut().socks_port = socks;
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let socks_row = socks_row.clone();
        let ports_error = ports_error.clone();
        let suppress = suppress.clone();
        http_row.connect_changed(move |row| {
            if suppress.get() {
                return;
            }
            let socks = socks_row.value() as u16;
            let http = row.value() as u16;
            if let Some(message) = proxy_ports_error(socks, http) {
                ports_error.set_text(&message);
                ports_error.set_visible(true);
                return;
            }
            ports_error.set_visible(false);
            st.borrow_mut().http_port = http;
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        idle_timeout_row.connect_changed(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().idle_timeout_secs = row.value() as u32;
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        ws_heartbeat_row.connect_changed(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().ws_heartbeat_secs = row.value() as u32;
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let status_row = listen_address_status.clone();
        let toast_cb = toast_cb.clone();
        let suppress = suppress.clone();
        listen_address_row.connect_apply(move |row| {
            if suppress.get() {
                return;
            }
            let value = row.text().trim().to_string();
            match AppSettings::validate_listen_address(&value) {
                Ok(()) => {
                    row.remove_css_class("error");
                    let previous = st.borrow().listen_address.clone();
                    st.borrow_mut().listen_address = value.clone();
                    status_row.set_subtitle(&listen_address_status_text(&value));
                    emit(&st, &cb);
                    if previous != value && !is_loopback_listen_address(&value) {
                        toast_cb("Proxy now reachable from other hosts on this network.");
                    }
                }
                Err(err) => {
                    row.add_css_class("error");
                    status_row.set_subtitle(&format!("Invalid: {err}"));
                    // Reset entry to the last known good value.
                    let current = st.borrow().listen_address.clone();
                    row.set_text(&current);
                }
            }
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let interval = interval_row.clone();
        let suppress = suppress.clone();
        auto_update_row.connect_active_notify(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().auto_update_subscriptions = row.is_active();
            interval.set_sensitive(row.is_active());
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        interval_row.connect_changed(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().subscription_update_interval_secs = row.value() as u64 * 3600;
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        resolve_row.connect_selected_notify(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().auto_resolve_strategy = match row.selected() {
                1 => AutoResolveStrategy::LowestLatency,
                2 => AutoResolveStrategy::Random,
                3 => AutoResolveStrategy::LastSuccessful,
                _ => AutoResolveStrategy::ListOrder,
            };
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        real_delay_enabled_row.connect_active_notify(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().real_delay.enabled = row.is_active();
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let toast_cb = toast_cb.clone();
        let suppress = suppress.clone();
        real_delay_url_row.connect_apply(move |row| {
            if suppress.get() {
                return;
            }
            let value = row.text().trim().to_string();
            match AppSettings::validate_real_delay_url(&value) {
                Ok(()) => {
                    row.remove_css_class("error");
                    st.borrow_mut().real_delay.test_url = value;
                    emit(&st, &cb);
                }
                Err(err) => {
                    row.add_css_class("error");
                    toast_cb(&format!("Invalid Real Delay test URL: {err}"));
                    let current = st.borrow().real_delay.test_url.clone();
                    row.set_text(&current);
                }
            }
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        real_delay_timeout_row.connect_changed(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().real_delay.timeout_ms = row.value() as u32;
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        real_delay_use_for_lowest_row.connect_active_notify(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().real_delay.use_for_lowest_latency = row.is_active();
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        health_check_enabled_row.connect_active_notify(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().health_check.enabled = row.is_active();
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let suppress = suppress.clone();
        health_check_failover_row.connect_active_notify(move |row| {
            if suppress.get() {
                return;
            }
            st.borrow_mut().health_check.failover = row.is_active();
            emit(&st, &cb);
        });
    }
    {
        let st = state.clone();
        let cb = cb.clone();
        let real_delay_url_row = real_delay_url_row.clone();
        let suppress = suppress.clone();
        real_delay_preset_row.connect_selected_notify(move |row| {
            if suppress.get() {
                return;
            }
            let Some(url) = real_delay_preset_url(row.selected()) else {
                return;
            };
            real_delay_url_row.set_text(url);
            real_delay_url_row.remove_css_class("error");
            st.borrow_mut().real_delay.test_url = url.to_string();
            emit(&st, &cb);
        });
    }
    {
        let custom_type_row = custom_type_row.clone();
        let custom_path_row = custom_path_row.clone();
        let custom_status_row = custom_status_row.clone();
        let geodata_row = geodata_row.clone();
        let detected_state = detected_state.clone();
        let paths = paths.clone();
        let socks_row = socks_row.clone();
        let http_row = http_row.clone();
        let ports_error = ports_error.clone();
        let idle_timeout_row = idle_timeout_row.clone();
        let ws_heartbeat_row = ws_heartbeat_row.clone();
        let listen_address_row = listen_address_row.clone();
        let listen_address_status = listen_address_status.clone();
        let auto_update_row = auto_update_row.clone();
        let interval_row = interval_row.clone();
        let resolve_row = resolve_row.clone();
        let real_delay_enabled_row = real_delay_enabled_row.clone();
        let real_delay_url_row = real_delay_url_row.clone();
        let real_delay_timeout_row = real_delay_timeout_row.clone();
        let real_delay_use_for_lowest_row = real_delay_use_for_lowest_row.clone();
        let real_delay_preset_row = real_delay_preset_row.clone();
        let health_check_enabled_row = health_check_enabled_row.clone();
        let health_check_failover_row = health_check_failover_row.clone();
        let invalidate = invalidate_validation.clone();
        let tracked_backend = tracked_backend.clone();
        let suppress = suppress.clone();
        subscribe_settings(settings_observers, move |settings| {
            let selection = backend_selection(settings);
            if *tracked_backend.borrow() != selection {
                *tracked_backend.borrow_mut() = selection;
                invalidate();
            }
            suppress.set(true);
            custom_type_row.set_selected(settings.backend.backend_type.to_index());
            custom_path_row.set_text(
                &settings
                    .backend
                    .binary_path
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
            );
            socks_row.set_value(f64::from(settings.socks_port));
            http_row.set_value(f64::from(settings.http_port));
            ports_error.set_visible(false);
            idle_timeout_row.set_value(f64::from(settings.idle_timeout_secs));
            ws_heartbeat_row.set_sensitive(settings.backend.backend_type == BackendType::Xray);
            ws_heartbeat_row.set_value(f64::from(settings.ws_heartbeat_secs));
            listen_address_row.remove_css_class("error");
            listen_address_row.set_text(&settings.listen_address);
            listen_address_status
                .set_subtitle(&listen_address_status_text(&settings.listen_address));
            auto_update_row.set_active(settings.auto_update_subscriptions);
            interval_row.set_sensitive(settings.auto_update_subscriptions);
            interval_row.set_value((settings.subscription_update_interval_secs / 3600) as f64);
            resolve_row.set_selected(match settings.auto_resolve_strategy {
                AutoResolveStrategy::ListOrder => 0,
                AutoResolveStrategy::LowestLatency => 1,
                AutoResolveStrategy::Random => 2,
                AutoResolveStrategy::LastSuccessful => 3,
            });
            real_delay_enabled_row.set_active(settings.real_delay.enabled);
            real_delay_url_row.remove_css_class("error");
            real_delay_url_row.set_text(&settings.real_delay.test_url);
            real_delay_timeout_row.set_value(f64::from(settings.real_delay.timeout_ms));
            real_delay_use_for_lowest_row.set_active(settings.real_delay.use_for_lowest_latency);
            if let Some(index) = (0..3).find(|index| {
                real_delay_preset_url(*index) == Some(settings.real_delay.test_url.as_str())
            }) && real_delay_preset_row.selected() != index
            {
                real_delay_preset_row.set_selected(index);
            }
            health_check_enabled_row.set_active(settings.health_check.enabled);
            health_check_failover_row.set_active(settings.health_check.failover);
            suppress.set(false);

            let detected = detected_state.borrow();
            set_current_backend_status(&custom_status_row, settings, &detected);
            drop(detected);

            let index_manager = GeodataIndexManager::new(&paths);
            geodata_row.set_subtitle(&geodata_status_text(
                &index_manager,
                settings.backend.backend_type,
            ));
        });
    }

    page
}

fn build_tcp_keepalive_row(
    state: &Rc<RefCell<AppSettings>>,
    cb: &SettingsCallback,
    observers: &SettingsObservers,
) -> adw::SpinRow {
    const DEFAULT_UPPER: u32 = 600;
    const SUBTITLE: &str = "Helps keep idle TCP connections open across NATs and firewalls. At 0, Xray and v2ray use their defaults and sing-box disables keepalive.";
    let initial = state.borrow().tcp_keepalive_secs;
    let upper = initial.clamp(DEFAULT_UPPER, AppSettings::MAX_TCP_KEEPALIVE_SECS);
    let render = move |row: &adw::SpinRow, seconds: u32| {
        row.adjustment().set_upper(f64::from(seconds.max(upper)));
        row.set_value(f64::from(seconds));
        if seconds > AppSettings::MAX_TCP_KEEPALIVE_SECS {
            row.add_css_class("error");
            row.set_subtitle(&format!(
                "Enter 0 to {} seconds before saving or connecting.",
                AppSettings::MAX_TCP_KEEPALIVE_SECS
            ));
        } else {
            row.remove_css_class("error");
            row.set_subtitle(SUBTITLE);
        }
    };

    let row = adw::SpinRow::builder()
        .title("TCP keepalive idle (seconds)")
        .update_policy(gtk::SpinButtonUpdatePolicy::IfValid)
        .adjustment(&gtk::Adjustment::new(
            f64::from(initial),
            0.0,
            f64::from(initial.max(DEFAULT_UPPER)),
            5.0,
            0.0,
            0.0,
        ))
        .build();
    render(&row, initial);
    row.connect_input(|row| {
        Some(
            row.text()
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|value| *value <= AppSettings::MAX_TCP_KEEPALIVE_SECS)
                .map(f64::from)
                .ok_or(()),
        )
    });
    let state = state.clone();
    let cb = cb.clone();
    let value_changed = row.connect_value_notify(move |row| {
        let value = row.value() as u32;
        if value == state.borrow().tcp_keepalive_secs {
            return;
        }
        if value > AppSettings::MAX_TCP_KEEPALIVE_SECS {
            row.set_value(f64::from(AppSettings::MAX_TCP_KEEPALIVE_SECS));
            return;
        }
        state.borrow_mut().tcp_keepalive_secs = value;
        emit(&state, &cb);
    });
    let weak_row = row.downgrade();
    subscribe_settings(observers, move |settings| {
        let Some(row) = weak_row.upgrade() else {
            return;
        };
        row.block_signal(&value_changed);
        render(&row, settings.tcp_keepalive_secs);
        row.unblock_signal(&value_changed);
    });
    row
}

fn is_loopback_listen_address(addr: &str) -> bool {
    matches!(addr, "127.0.0.1" | "::1")
}

/// The backend identity whose change invalidates an in-flight custom-path
/// validation, because the validation result would target a stale selection.
fn backend_selection(settings: &AppSettings) -> (BackendType, Option<PathBuf>) {
    (
        settings.backend.backend_type,
        settings.backend.binary_path.clone(),
    )
}

/// Invalidates all validation requests issued before this call.
fn invalidate_validation(generation: &Cell<u64>) {
    generation.set(generation.get().wrapping_add(1));
}

fn listen_address_status_text(addr: &str) -> String {
    if is_loopback_listen_address(addr) {
        "Loopback only (default). Proxy reachable from this machine only.".to_string()
    } else if AppSettings::validate_listen_address(addr).is_ok() {
        "Warning: non-loopback bind. The inbound proxy has no authentication and \
         will accept connections from any host on this network."
            .to_string()
    } else {
        format!("Invalid: {addr}")
    }
}

fn geodata_status_text(index_manager: &GeodataIndexManager, backend_type: BackendType) -> String {
    match index_manager.load_index(backend_type) {
        Ok(Some(index)) => {
            let last_refresh = index
                .last_refresh
                .map(|dt| {
                    let local: chrono::DateTime<chrono::Local> = dt.into();
                    local.format("%Y-%m-%d %H:%M").to_string()
                })
                .unwrap_or_else(|| "Never".to_string());
            format!(
                "Last refresh: {} | GeoIP: {} entries | GeoSite: {} entries",
                last_refresh, index.tag_counts.0, index.tag_counts.1
            )
        }
        Ok(None) => "Not indexed".to_string(),
        Err(_) => "Error loading index".to_string(),
    }
}

fn proxy_ports_error(socks: u16, http: u16) -> Option<String> {
    if socks == 0 {
        return Some(ValidationError::InvalidProxyPort(socks).to_string());
    }
    if http == 0 {
        return Some(ValidationError::InvalidProxyPort(http).to_string());
    }
    if socks == http {
        return Some(ValidationError::DuplicateProxyPort(socks).to_string());
    }
    None
}

fn real_delay_preset_url(index: u32) -> Option<&'static str> {
    match index {
        0 => Some("https://www.gstatic.com/generate_204"),
        1 => Some("https://cp.cloudflare.com/generate_204"),
        2 => Some("https://www.apple.com/library/test/success.html"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tcp_keepalive_displays_large_toml_values_and_allows_repair() {
        crate::gtk_test::run(|| {
            let state = Rc::new(RefCell::new(AppSettings {
                tcp_keepalive_secs: 900,
                ..AppSettings::default()
            }));
            let observers = SettingsObservers::default();
            let saved = Rc::new(RefCell::new(Vec::new()));
            let values = saved.clone();
            let cb: SettingsCallback =
                Rc::new(move |settings| values.borrow_mut().push(settings.tcp_keepalive_secs));
            let row = build_tcp_keepalive_row(&state, &cb, &observers);
            assert_eq!(row.value(), 900.0);
            assert!(!row.has_css_class("error"));

            let invalid = AppSettings {
                tcp_keepalive_secs: u32::MAX,
                ..AppSettings::default()
            };
            crate::preferences::reconcile_settings(&state, &observers, &invalid);
            assert_eq!(row.value(), f64::from(u32::MAX));
            assert!(row.has_css_class("error"));
            row.set_text("32768");
            row.update();
            assert!(saved.borrow().is_empty());
            row.set_text("32767");
            row.update();
            assert_eq!(*saved.borrow(), vec![32_767]);
        });
    }

    #[test]
    fn tcp_keepalive_spin_row_saves_new_value_on_each_backend() {
        crate::gtk_test::run(|| {
            for backend_type in [BackendType::V2ray, BackendType::Xray, BackendType::SingBox] {
                let state = Rc::new(RefCell::new(AppSettings {
                    backend: BackendConfig {
                        backend_type,
                        ..BackendConfig::default()
                    },
                    tcp_keepalive_secs: 45,
                    ..AppSettings::default()
                }));
                let saved = Rc::new(RefCell::new(Vec::new()));
                let saved_values = saved.clone();
                let cb: SettingsCallback = Rc::new(move |settings| {
                    saved_values.borrow_mut().push(settings.tcp_keepalive_secs)
                });

                let observers = SettingsObservers::default();
                let committed = state.borrow().clone();
                let row = build_tcp_keepalive_row(&state, &cb, &observers);
                assert!(row.is_sensitive(), "{backend_type}");
                assert_eq!(row.title(), "TCP keepalive idle (seconds)");
                assert!(
                    row.subtitle()
                        .unwrap()
                        .contains("sing-box disables keepalive")
                );
                assert_eq!(row.value(), 45.0);
                assert_eq!(row.adjustment().lower(), 0.0);
                assert_eq!(row.adjustment().upper(), 600.0);
                assert_eq!(row.adjustment().step_increment(), 5.0);

                for input in ["", "abc", "1.8", "-1", "601"] {
                    row.set_text(input);
                    row.update();
                    assert_eq!(row.value(), 45.0, "{input:?}");
                    assert_eq!(state.borrow().tcp_keepalive_secs, 45, "{input:?}");
                    assert!(saved.borrow().is_empty(), "{input:?}");
                }

                row.set_text("0");
                row.update();
                row.set_text("60");
                row.update();
                assert_eq!(state.borrow().tcp_keepalive_secs, 60);
                assert_eq!(*saved.borrow(), vec![0, 60]);

                crate::preferences::reconcile_settings(&state, &observers, &committed);
                assert_eq!(row.value(), 45.0);
                assert_eq!(state.borrow().tcp_keepalive_secs, 45);
                assert_eq!(*saved.borrow(), vec![0, 60]);

                row.set_text("60");
                row.update();
                assert_eq!(state.borrow().tcp_keepalive_secs, 60);
                assert_eq!(*saved.borrow(), vec![0, 60, 60]);
            }
        });
    }

    #[test]
    fn proxy_ports_reject_zero_and_equal_ports() {
        assert!(proxy_ports_error(0, 8080).is_some());
        assert!(proxy_ports_error(1080, 0).is_some());
        assert_eq!(
            proxy_ports_error(1080, 1080),
            Some("socks_port and http_port must differ (both 1080)".to_string())
        );
        assert_eq!(proxy_ports_error(1080, 8080), None);
    }

    /// The guard at the validation completion site is a generation compare;
    /// once the path is edited mid-flight, the in-flight request id must no
    /// longer match, so its success branch (which overwrites
    /// `settings.backend`) can never run.
    #[test]
    fn stale_validation_result_is_discarded_after_path_edit() {
        let generation = Cell::new(0_u64);
        generation.set(generation.get() + 1);
        let request = generation.get();

        assert_eq!(generation.get(), request, "fresh request is current");
        invalidate_validation(&generation);
        assert_ne!(generation.get(), request, "path edit invalidates it");
    }

    #[test]
    fn backend_selection_change_invalidates_validation() {
        let generation = Cell::new(0_u64);
        generation.set(generation.get() + 1);
        let request = generation.get();

        let mut settings = AppSettings::default();
        let tracked = backend_selection(&settings);
        settings.backend.binary_path = Some(PathBuf::from("/usr/bin/xray"));

        // The subscriber invalidates when the tracked selection differs.
        if backend_selection(&settings) != tracked {
            invalidate_validation(&generation);
        }
        assert_ne!(generation.get(), request);
    }

    #[test]
    fn settings_observer_syncs_network_controls_without_emitting_callbacks() {
        crate::gtk_test::run(|| {
            let tmp = tempfile::TempDir::new().unwrap();
            let paths =
                AppPaths::for_profile_in(v2ray_rs_core::profile::AppProfile::Test, tmp.path());
            let state = Rc::new(RefCell::new(AppSettings::default()));
            let calls = Rc::new(Cell::new(0_usize));
            let calls_cb = calls.clone();
            let cb: SettingsCallback = Rc::new(move |_| calls_cb.set(calls_cb.get() + 1));
            let observers: SettingsObservers = Rc::new(RefCell::new(Vec::new()));
            let toast_cb: ToastCallback = Rc::new(|_| {});

            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            let mut cli_args = <crate::cli::CliArgs as clap::Parser>::parse_from(["v2ray-rs"]);
            cli_args.socket = Some(tmp.path().join("daemon.sock"));
            let profile = v2ray_rs_core::profile::AppProfile::Test;
            let ctx = crate::platform::EarlyContext {
                cli_args,
                profile: profile.clone(),
                overrides: Default::default(),
                paths: paths.clone(),
                app_id: profile.app_id(),
            };
            let target = crate::platform::DaemonTarget::resolve(&ctx).unwrap();
            let (bridge, _events) = crate::desktop::runner::ServiceRunner::default()
                .spawn_bridge(runtime.handle().clone(), target);
            let _page = build_network_page(&state, &cb, &observers, bridge, &paths, &toast_cb);
            let mut next = state.borrow().clone();
            next.socks_port = 1090;
            next.http_port = 1091;
            next.real_delay.test_url = real_delay_preset_url(1).unwrap().to_string();
            next.real_delay.timeout_ms = 9000;
            next.auto_resolve_strategy = AutoResolveStrategy::LowestLatency;
            next.health_check.enabled = !next.health_check.enabled;

            let list: Vec<_> = observers.borrow().iter().cloned().collect();
            for observer in list {
                observer(&next);
            }
            assert_eq!(calls.get(), 0);
        });
    }
}
