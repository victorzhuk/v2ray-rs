//! Deterministic fixture driver for the Stage 3 GPUI shell and integration
//! verification across lifecycle, D-Bus activation, tray recovery, and logs.

use uuid::Uuid;
use v2ray_rs_core::models::{
    AppSettings, AutoResolveStrategy, ConnectionMetadata, ConnectionNodeRef, ManualNode, ProxyNode,
    Subscription, SubscriptionNode, VlessConfig,
};
use v2ray_rs_process::ProcessState;

use crate::gpui_app::shell::{ShellCallbacks, ShellState};

pub fn build_fixture_state() -> ShellState {
    let mut state = ShellState::new(AppSettings::default());
    let sub_id = Uuid::from_u128(1);
    let node_id = Uuid::from_u128(2);
    let mut sub = Subscription::new_from_file("Fixture Source", "/fixture-only.txt");
    sub.id = sub_id;
    sub.nodes.push(SubscriptionNode {
        id: node_id,
        node: ProxyNode::Vless(VlessConfig {
            address: "192.0.2.1".to_string(),
            port: 443,
            uuid: node_id.to_string(),
            encryption: None,
            flow: None,
            transport: Default::default(),
            tls: None,
            remark: Some("Fixture Node 1".to_string()),
        }),
        enabled: true,
        last_latency_ms: Some(42),
        last_real_delay_ms: Some(85),
    });
    state.subscriptions.push(sub);
    state.expanded_subs.insert(sub_id);

    let manual_id = Uuid::from_u128(3);
    state.manual_nodes.push(ManualNode {
        id: manual_id,
        node: ProxyNode::Vless(VlessConfig {
            address: "192.0.2.2".to_string(),
            port: 443,
            uuid: manual_id.to_string(),
            encryption: None,
            flow: None,
            transport: Default::default(),
            tls: None,
            remark: Some("Fixture Manual".to_string()),
        }),
        enabled: true,
    });
    state.recompute_active_nodes();
    state.append_log_batch(vec![
        "fixture: GPUI shell initialized".to_string(),
        "fixture: no real profile or backend accessed".to_string(),
    ]);
    state
}

pub fn fixture_callbacks() -> ShellCallbacks {
    ShellCallbacks {
        on_toggle_connect: Box::new(|state| match state.desktop.process_state {
            ProcessState::Stopped | ProcessState::Error(_) => {
                let generation = state.desktop.begin_session();
                let _ = state
                    .desktop
                    .session_state(generation, &ProcessState::Starting, None);
                let _ = state.desktop.project(&ProcessState::Starting);
                let meta = ConnectionMetadata {
                    node_ref: ConnectionNodeRef::Subscription {
                        subscription_id: Uuid::from_u128(1),
                        node_id: Uuid::from_u128(2),
                    },
                    source: "Fixture Source".to_string(),
                    source_id: Uuid::from_u128(1).to_string(),
                    node_name: "Fixture Node 1".to_string(),
                    node_address: "192.0.2.1".to_string(),
                    node_port: 443,
                    backend: state.desktop.settings.backend.backend_type,
                    strategy: AutoResolveStrategy::ListOrder,
                    latency_ms: Some(42),
                    connected_since: chrono::Utc::now(),
                };
                let _ = state
                    .desktop
                    .session_state(generation, &ProcessState::Running, Some(meta));
                let _ = state.desktop.project(&ProcessState::Running);
                state.logs.set_running(true);
                state.append_log_batch(vec!["fixture: connected".to_string()]);
            }
            ProcessState::Starting | ProcessState::Running => {
                let generation = state.desktop.connection_generation;
                let _ = state
                    .desktop
                    .session_state(generation, &ProcessState::Stopping, None);
                let _ = state.desktop.project(&ProcessState::Stopping);
                let _ = state
                    .desktop
                    .session_state(generation, &ProcessState::Stopped, None);
                let _ = state.desktop.project(&ProcessState::Stopped);
                state.logs.set_running(false);
                state.append_log_batch(vec!["fixture: disconnected".to_string()]);
            }
            ProcessState::Stopping => {}
        }),
        on_connect_node: Box::new(|state, node_ref, _origin| {
            let generation = state.desktop.begin_session();
            let meta = ConnectionMetadata {
                node_ref,
                source: "Manual Nodes".to_string(),
                source_id: "manual".to_string(),
                node_name: "Direct Fixture Node".to_string(),
                node_address: "192.0.2.2".to_string(),
                node_port: 443,
                backend: state.desktop.settings.backend.backend_type,
                strategy: AutoResolveStrategy::ListOrder,
                latency_ms: Some(64),
                connected_since: chrono::Utc::now(),
            };
            let _ = state
                .desktop
                .session_state(generation, &ProcessState::Running, Some(meta));
            let _ = state.desktop.project(&ProcessState::Running);
            state.logs.set_running(true);
        }),
        on_apply_restart: Box::new(|state| {
            state.desktop.restart_required = false;
            state.append_log_batch(vec!["fixture: applied restart".to_string()]);
        }),
        on_discard_restart: Box::new(|state| {
            state.request_discard_restart();
            state.complete_discard(Ok(()));
        }),
        on_retry_cleanup: Box::new(|state| {
            let generation = state.desktop.connection_generation;
            let _ = state.desktop.request_cleanup_retry(true);
            let _ = state
                .desktop
                .session_state(generation, &ProcessState::Stopped, None);
            let _ = state.desktop.project(&ProcessState::Stopped);
            state.logs.set_running(false);
        }),
        on_reset_settings: Box::new(|state| {
            state.confirm_settings_repair();
        }),
        ..ShellCallbacks::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::runner::MAX_LOG_LINES;
    use crate::gpui_app::shell::{ModalView, PreferencesSection, PrimarySurface, SourceTab};
    use crate::platform::dbus_activation::{
        ActivationInbox, PrimaryActivationService, try_activate_running_instance_async,
    };

    #[test]
    fn compact_backend_version_extracts_leading_semver_token() {
        use crate::gpui_app::preferences::compact_backend_version;
        assert_eq!(
            compact_backend_version(
                "Xray 26.11.9 (Xray, Penetrates Everything.) cc94037-dirty (go1.27.5-X:nodwarf5 linux/amd64)"
            ),
            "26.11.9"
        );
        assert_eq!(compact_backend_version("sing-box 1.14.9"), "1.14.9");
        assert_eq!(compact_backend_version("V2Ray 5.53.0"), "5.53.0");
        assert_eq!(compact_backend_version("v1.2.3"), "1.2.3");
        assert_eq!(compact_backend_version("1.2"), "1.2");
        assert_eq!(compact_backend_version("no version here"), "");
    }

    #[test]
    fn connection_log_state_notes_singbox_info_debug_requirement() {
        use crate::gpui_app::preferences::connection_log_state;
        use v2ray_rs_core::models::BackendType;
        assert_eq!(
            connection_log_state(BackendType::SingBox, true),
            (
                true,
                "sing-box writes connection lines at the info and debug levels"
            )
        );
        assert!(!connection_log_state(BackendType::SingBox, false).0);
        assert!(connection_log_state(BackendType::Xray, true).0);
        assert!(connection_log_state(BackendType::V2ray, true).0);
    }

    #[test]
    fn format_dns_scopes_spaces_and_handles_empty_and_single() {
        use crate::gpui_app::preferences::format_dns_scopes;
        let many = (0..20)
            .map(|i| format!("geosite:example{i}.com"))
            .collect::<Vec<_>>()
            .join(",");
        let rendered = format_dns_scopes(&many);
        assert_eq!(rendered.matches(", ").count(), 19);
        assert!(!rendered.contains(",,"));
        assert_eq!(format_dns_scopes("geosite:cn"), "geosite:cn");
        assert_eq!(format_dns_scopes(""), "");
    }

    #[test]
    fn shell_navigates_sources_all_six_preferences_pages_wizard_and_repair() {
        let mut state = build_fixture_state();
        assert_eq!(state.active_tab, SourceTab::Subscriptions);
        state.toggle_source_tab(SourceTab::Nodes);
        assert_eq!(state.active_tab, SourceTab::Nodes);
        assert_eq!(state.logs.len(), 2);

        for section in PreferencesSection::ALL {
            state.open_preferences(section);
            assert_eq!(state.modal, ModalView::Preferences(section));
        }
        state.close_modal();
        assert_eq!(state.modal, ModalView::None);

        state.surface = PrimarySurface::Onboarding;
        state.complete_onboarding(v2ray_rs_core::models::BackendType::SingBox);
        assert_eq!(state.surface, PrimarySurface::Workspace);
        assert!(state.desktop.settings.onboarding_complete);

        state.surface = PrimarySurface::SettingsRepair;
        state.repair_error = Some("corrupt toml".into());
        state.confirm_settings_repair();
        assert_eq!(state.surface, PrimarySurface::Workspace);
        assert!(state.repair_error.is_none());
    }

    #[test]
    fn shell_binds_starting_cancel_stopping_cleanup_restart_and_discard_to_desktop() {
        let mut state = build_fixture_state();
        let generation = state.desktop.begin_session();

        // Starting keeps Disconnect actionable so user can cancel.
        let _ = state
            .desktop
            .session_state(generation, &ProcessState::Starting, None);
        let _ = state.desktop.project(&ProcessState::Starting);
        assert!(state.connect_button_enabled());
        assert!(state.connect_button_is_destructive());

        // Stopping disables connect/disconnect until next accepted state.
        let _ = state
            .desktop
            .session_state(generation, &ProcessState::Stopping, None);
        let _ = state.desktop.project(&ProcessState::Stopping);
        assert!(!state.connect_button_enabled());

        // Running + restart_required supports Discard.
        let _ = state
            .desktop
            .session_state(generation, &ProcessState::Running, None);
        let _ = state.desktop.project(&ProcessState::Running);
        state.desktop.restart_required = true;
        state.request_discard_restart();
        assert!(state.desktop.restart_required);
        assert!(state.discard_confirmed);
        assert!(state.discard_in_flight);
        state.complete_discard(Ok(()));
        assert!(!state.desktop.restart_required);
        assert!(!state.discard_in_flight);

        // CleanupPending disables Connect and surfaces retry.
        assert!(
            state
                .desktop
                .accept_cleanup_failure(generation, "nft failed", false)
        );
        assert!(!state.connect_button_enabled());

        // Retry cleanup succeeds and restores Connect.
        let cb = fixture_callbacks();
        (cb.on_retry_cleanup)(&mut state);
        assert!(!state.desktop.cleanup_pending);
        assert!(state.connect_button_enabled());
        assert_eq!(state.desktop.process_state, ProcessState::Stopped);
    }

    #[test]
    fn clear_logs_preserves_drop_accounting_and_handles_burst_with_control() {
        let mut state = build_fixture_state();
        state.logs.set_running(true);
        let initial_appended = state.logs.total_appended;
        let initial_dropped = state.logs.dropped_total;
        state.append_log_batch((0..10_001).map(|i| format!("burst-{i}")).collect());
        assert_eq!(state.logs.len(), MAX_LOG_LINES);
        assert_eq!(state.logs.total_appended, initial_appended + 10_001);
        assert_eq!(
            state.logs.dropped_total,
            initial_dropped + initial_appended + 10_001 - MAX_LOG_LINES
        );
        assert_eq!(state.logs.last(), Some("burst-10000"));

        // Simultaneous control action during burst works without losing state.
        state.toggle_source_tab(SourceTab::Nodes);
        assert_eq!(state.active_tab, SourceTab::Nodes);

        // Clear view -> drop accounting stays intact.
        let cb = fixture_callbacks();
        let appended_before = state.logs.total_appended;
        let dropped_before = state.logs.dropped_total;
        (cb.on_clear_logs)(&mut state);
        assert!(state.logs.is_empty());
        assert_eq!(state.logs.total_appended, appended_before);
        assert_eq!(state.logs.dropped_total, dropped_before);
    }

    #[tokio::test]
    async fn dbus_activation_service_hands_off_on_private_session_bus() {
        if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none() {
            return;
        }
        let app_id = format!("com.github.v2ray-rs.test-{}", std::process::id());
        let (wake_tx, mut wake_rx) = tokio::sync::mpsc::channel(1);
        let inbox = ActivationInbox::new(wake_tx);
        let primary = PrimaryActivationService::register(&app_id, inbox.clone())
            .await
            .expect("register primary activation service");

        let (second_wake_tx, _second_wake_rx) = tokio::sync::mpsc::channel(1);
        let second =
            PrimaryActivationService::register(&app_id, ActivationInbox::new(second_wake_tx)).await;
        assert!(
            second.is_err(),
            "a second primary must not queue on or replace the owned bus name"
        );

        let pid = std::process::id();
        let wrong_pid = pid.wrapping_add(1);
        assert!(
            !try_activate_running_instance_async(&app_id, Some(wrong_pid), Some("tok-wrong")).await,
            "a bus owner with a different pid must not receive activation"
        );
        assert!(
            inbox.take().is_none(),
            "a mismatched pid must not deliver the activation token"
        );
        assert!(
            !try_activate_running_instance_async(&app_id, None, Some("tok-unknown")).await,
            "activation must not hand off to an unknown lock holder pid"
        );
        assert!(
            inbox.take().is_none(),
            "an unknown lock holder pid must not deliver the activation token"
        );

        let handed_off =
            try_activate_running_instance_async(&app_id, Some(pid), Some("tok-abc")).await;
        assert!(
            handed_off,
            "secondary must hand off to the verified running primary"
        );

        let _ = tokio::time::timeout(std::time::Duration::from_secs(2), wake_rx.recv())
            .await
            .expect("activation wake arrives");
        assert_eq!(
            inbox.take(),
            Some(Some("tok-abc".to_string())),
            "the primary receives the latest bounded activation token"
        );

        primary.shutdown().await;
        let after_shutdown = try_activate_running_instance_async(&app_id, Some(pid), None).await;
        assert!(!after_shutdown, "released bus name must not report owned");
    }
}
