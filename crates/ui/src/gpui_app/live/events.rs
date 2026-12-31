use super::*;

use std::sync::Arc;
use uuid::Uuid;
use v2ray_rs_core::models::{
    BackendType, DnsConfig, DnsRuleMatch, ProxyNode, RoutingRule, RuleMatch,
};
use v2ray_rs_protocol::{PrivilegesReport, RuntimeMode};

use crate::desktop::privileges::Privileges;

fn with_main_shell(
    live: &Arc<LiveRuntime>,
    cx: &mut gpui_kit::App,
    handler: impl FnOnce(&mut ShellState, &mut gpui_kit::Context<ShellView>),
) {
    let main = live.main_window.lock().unwrap().clone();
    let Some(main) = main else {
        return;
    };
    main.view.update(cx, |view, cx| {
        handler(&mut view.state, cx);
        cx.notify();
    });
}

/// Two nodes point at the same server when everything but the display remark
/// matches. The GUI no longer links the subscription crate, so the comparison
/// lives here.
fn same_connection(left: &ProxyNode, right: &ProxyNode) -> bool {
    fn without_remark(node: &ProxyNode) -> ProxyNode {
        let mut node = node.clone();
        match &mut node {
            ProxyNode::Vless(config) => config.remark = None,
            ProxyNode::Vmess(config) => config.remark = None,
            ProxyNode::Shadowsocks(config) => config.remark = None,
            ProxyNode::Trojan(config) => config.remark = None,
        }
        node
    }
    without_remark(left) == without_remark(right)
}

fn spawn_session_receipt<T: Send + 'static>(
    live: &Arc<LiveRuntime>,
    attachment: u64,
    receipt: crate::desktop::bridge::Receipt<Result<T, crate::desktop::bridge::BridgeError>>,
    label: String,
) {
    let live_bg = Arc::clone(live);
    live.rt.spawn(async move {
        match receipt.await {
            Ok(Ok(_)) => live_bg.request_daemon_status(attachment),
            Ok(Err(error)) => {
                let _ = live_bg
                    .ui_tx
                    .send(UiEvent::Notice(format!("{label}: {error}")));
            }
            Err(_) => {
                let _ = live_bg
                    .ui_tx
                    .send(UiEvent::Notice(format!("{label}: request cancelled")));
            }
        }
    });
}

fn has_unflushed_edits(shell: &ShellState) -> bool {
    let desktop = &shell.desktop;
    !desktop.settings_writes_in_flight.is_empty()
        || !desktop.routing_writes_in_flight.is_empty()
        || desktop.pending_routing.is_some()
        || desktop.settings_flush_wait.is_some()
}

fn request_plan_connect(live: &Arc<LiveRuntime>, shell: &mut ShellState) {
    if !matches!(shell.desktop.toggle_effect(), Some(ToggleEffect::Connect)) {
        return;
    }
    if !shell.desktop.can_mutate()
        || shell.desktop.cleanup_pending
        || live.runner.cleanup_blocks_connect()
    {
        return;
    }
    if shell.connect_after_flush {
        return;
    }
    if shell.collections_pending() {
        shell.connect_after_flush = true;
        shell.desktop.pending_direct_target = None;
        shell.barrier_after_collections = true;
        super::callbacks::start_collection_saves(live, shell);
        return;
    }
    if has_unflushed_edits(shell) {
        shell.connect_after_flush = true;
        shell.desktop.pending_direct_target = None;
        live.flush_workspace(shell, PersistenceKind::Connect);
        return;
    }
    spawn_session_receipt(
        live,
        shell.desktop.attachment,
        live.runner.connect(None),
        tr("Connect failed"),
    );
}

fn request_tray_disconnect(live: &Arc<LiveRuntime>, shell: &mut ShellState) {
    if !shell.desktop.can_mutate() || shell.desktop.pending_exit {
        return;
    }
    if !shell.desktop.may_stop_from_tray() || !live.runner.may_stop() {
        return;
    }
    spawn_session_receipt(
        live,
        shell.desktop.attachment,
        live.runner.disconnect(),
        tr("Disconnect failed"),
    );
}

fn rule_needs_geodata(rule: &RoutingRule) -> bool {
    rule.enabled
        && matches!(
            rule.match_condition,
            RuleMatch::GeoIp { .. } | RuleMatch::GeoSite { .. }
        )
}

fn dns_needs_geodata(dns: &DnsConfig) -> bool {
    dns.enabled
        && dns.use_custom_rules
        && dns
            .rules
            .iter()
            .any(|rule| matches!(rule.match_condition, DnsRuleMatch::GeoSite { .. }))
}

fn geodata_required(shell: &ShellState) -> bool {
    if shell.desktop.settings.backend.backend_type == BackendType::SingBox {
        return false;
    }
    shell.routing_rules.enabled_rules().any(rule_needs_geodata)
        || dns_needs_geodata(&shell.desktop.settings.dns)
        || shell.subscriptions.iter().any(|sub| {
            sub.enabled
                && sub.use_imported_profile
                && sub.imported_profile.as_ref().is_some_and(|profile| {
                    profile.rules.iter().any(rule_needs_geodata)
                        || profile.dns.as_ref().is_some_and(dns_needs_geodata)
                })
        })
}

fn apply_geodata_status(shell: &mut ShellState, status: &GeodataStatus) {
    shell.downloading_geodata = status.updating;
    shell.missing_geodata_notice =
        (!status.geoip_present || !status.geosite_present) && geodata_required(shell);
}

pub(super) fn sync_geodata_notice(shell: &mut ShellState) {
    if let Some(status) = shell.desktop.geodata.clone() {
        apply_geodata_status(shell, &status);
    } else {
        shell.missing_geodata_notice = false;
    }
}

pub(super) fn apply_recovery_continuation(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    continuation: RecoveryContinuation,
) -> bool {
    match continuation {
        RecoveryContinuation::Await => false,
        RecoveryContinuation::PresentRecovery => {
            present_recovery_window(live, shell, cx);
            false
        }
        RecoveryContinuation::FinishQuit => finish_quit(live, shell, cx),
    }
}

fn present_recovery(shell: &mut ShellState) {
    shell.desktop.pending_exit = true;
}

/// Brings the retained view back to the user when a hidden quit meets an
/// unresolved write or a cleanup failure. The state lives in the retained
/// view entity, so reopening the window keeps every draft the user typed.
fn present_recovery_window(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
) {
    let mut decision = shell.lifecycle.present_for_recovery();
    let Some(main) = live.main_window.lock().unwrap().clone() else {
        log::warn!("recovery presentation requested before any main window opened");
        return;
    };
    if main
        .handle
        .update(cx, |_, window, _| window.activate_window())
        .is_ok()
    {
        shell.lifecycle.on_window_activated();
        return;
    }
    shell.lifecycle.on_window_lost();
    if matches!(decision, OpenDecision::FocusExisting(_)) {
        decision = shell.lifecycle.present_for_recovery();
    }
    match decision {
        OpenDecision::SpawnOpenWindow(_) => spawn_reopen_main_window(live, main.view, cx),
        OpenDecision::CoalesceInFlight => log::debug!("main window reopen already in flight"),
        OpenDecision::FocusExisting(_) | OpenDecision::IgnoreQuitting => {}
    }
}

/// Records a failed save so a later close request keeps the window and the
/// drafts alive instead of exiting over an unresolved write.
fn report_unsaved(
    shell: &mut ShellState,
    workspace: Option<String>,
    settings: Option<String>,
    routing: Option<String>,
) {
    let mut messages = Vec::new();
    if let Some(error) = workspace {
        messages.push(format!("{}: {error}", tr("Failed to save workspace")));
    }
    if let Some(error) = settings {
        messages.push(format!("{}: {error}", tr("Failed to save settings")));
    }
    if let Some(error) = routing {
        messages.push(format!("{}: {error}", tr("Failed to save routing rules")));
    }
    let message = messages.join("; ");
    log::error!("unsaved edits block the pending action: {message}");
    shell.status_notice = Some(message.clone());
    shell.preferences_error = Some(message.clone());
    shell.preferences_feedback = None;
    shell.lifecycle.drafts.failed_save_error = Some(message);
}

fn defer_finish_quit_for_pending_work(live: &Arc<LiveRuntime>, shell: &mut ShellState) -> bool {
    if shell.discard_in_flight {
        return true;
    }
    if shell.collections_pending() {
        shell.connect_after_flush = false;
        shell.barrier_after_collections = true;
        super::callbacks::start_collection_saves(live, shell);
        return true;
    }
    false
}

pub(super) fn finish_quit(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
) -> bool {
    if defer_finish_quit_for_pending_work(live, shell) {
        live.publish_tray(shell);
        return false;
    }
    let effect = shell.lifecycle.evaluate_finish_quit(&mut shell.desktop);
    let exit = match effect {
        QuitEffect::PresentRecovery => {
            present_recovery(shell);
            present_recovery_window(live, shell, cx);
            false
        }
        QuitEffect::ReportUnsavedSettings(message) => {
            log::warn!("settings flush failed before quit: {message}");
            report_unsaved(shell, None, Some(message), None);
            present_recovery_window(live, shell, cx);
            false
        }
        QuitEffect::ReportUnsavedRouting(message) => {
            log::warn!("routing flush failed before quit: {message}");
            report_unsaved(shell, None, None, Some(message));
            present_recovery_window(live, shell, cx);
            false
        }
        QuitEffect::Proceed(QuitPlan::Wait) => false,
        QuitEffect::Proceed(QuitPlan::Exit) => {
            log::info!("quitting GUI; the daemon and any active tunnel stay running");
            true
        }
    };
    live.publish_tray(shell);
    exit
}

pub(super) fn request_quit(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    _cx: &mut gpui_kit::App,
) -> bool {
    match shell.desktop.request_quit(false) {
        QuitRequest::Await => false,
        QuitRequest::Force => {
            log::warn!("second quit request; leaving GUI while daemon keeps its session");
            live.publish_tray(shell);
            true
        }
        QuitRequest::Flush => {
            shell.lifecycle.phase = crate::gpui_app::lifecycle::WindowPhase::Quitting;
            live.publish_tray(shell);
            if shell.discard_in_flight {
                false
            } else if shell.collections_pending() {
                shell.connect_after_flush = false;
                shell.barrier_after_collections = true;
                super::callbacks::start_collection_saves(live, shell);
                false
            } else {
                live.flush_workspace(shell, PersistenceKind::Quit);
                false
            }
        }
    }
}

pub(super) fn on_workspace_flushed(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    kind: PersistenceKind,
    awaiting: Option<u64>,
    error: Option<String>,
) -> bool {
    // A connect barrier that the user did not ask for must not start a session.
    if kind == PersistenceKind::Connect && error.is_none() && !shell.connect_after_flush {
        return false;
    }
    let decision = shell
        .desktop
        .workspace_barrier_resolved(kind, awaiting, error);
    apply_flush_decision(live, shell, cx, decision)
}

pub(super) fn apply_flush_decision(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    decision: FlushDecision,
) -> bool {
    match decision {
        FlushDecision::Wait => false,
        FlushDecision::Unsaved {
            workspace,
            settings,
            routing,
        } => {
            shell.connect_after_flush = false;
            shell.desktop.pending_direct_target = None;
            report_unsaved(shell, workspace, settings, routing);
            present_recovery_window(live, shell, cx);
            false
        }
        // The controller only asks for another barrier while a quit is
        // pending, so the next barrier is the quit barrier.
        FlushDecision::FlushAgain => {
            live.flush_workspace(shell, PersistenceKind::Quit);
            false
        }
        FlushDecision::Connect => {
            shell.connect_after_flush = false;
            let target = shell.desktop.pending_direct_target.take();
            spawn_session_receipt(
                live,
                shell.desktop.attachment,
                live.runner.connect(target),
                tr("Connect failed"),
            );
            false
        }
        FlushDecision::Restart => {
            spawn_session_receipt(
                live,
                shell.desktop.attachment,
                live.runner.apply_and_restart(None, None),
                tr("Apply & restart failed"),
            );
            false
        }
        FlushDecision::Quit => finish_quit(live, shell, cx),
    }
}

pub(super) fn resume_collection_barrier(live: &Arc<LiveRuntime>, shell: &mut ShellState) {
    if !shell.barrier_after_collections || shell.collections_pending() {
        return;
    }
    shell.barrier_after_collections = false;
    let kind = if shell.desktop.pending_exit
        || shell.lifecycle.phase == crate::gpui_app::lifecycle::WindowPhase::Quitting
    {
        PersistenceKind::Quit
    } else if shell.connect_after_flush {
        PersistenceKind::Connect
    } else {
        PersistenceKind::Restart
    };
    live.flush_workspace(shell, kind);
}

pub(super) fn apply_routing_saved(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    cx: &mut gpui_kit::App,
    seq: Option<u64>,
    revision: u64,
    result: Result<(), String>,
) -> bool {
    let Some(seq) = seq else {
        let completion = crate::gpui_app::preferences::complete_routing_save(cx, revision, result);
        finish_routing_completion(shell, completion);
        return false;
    };
    if !shell.desktop.routing_writes_in_flight.contains(&seq) {
        return false;
    }
    live.routing_completions
        .lock()
        .unwrap()
        .insert(seq, (revision, result));
    let mut progressed = false;
    while let Some(first) = shell.desktop.routing_writes_in_flight.first().copied() {
        let Some((revision, result)) = live.routing_completions.lock().unwrap().remove(&first)
        else {
            break;
        };
        progressed = true;
        let error = result.as_ref().err().cloned();
        let authoritative = shell.desktop.finish_routing_write(first, error.as_deref());
        let completion = crate::gpui_app::preferences::complete_routing_save(cx, revision, result);
        if authoritative {
            finish_routing_completion(shell, completion);
        }
        if let Some(next) = shell.desktop.take_ready_routing() {
            super::start_routing_write(live, &mut shell.desktop, next);
        }
    }
    if !progressed {
        return false;
    }
    if shell.desktop.settings_save_error.is_none() && shell.desktop.routing_save_error.is_none() {
        shell.lifecycle.drafts.failed_save_error = None;
    }
    let decision = shell.desktop.resume_deferred_flush();
    let quit = apply_flush_decision(live, shell, cx, decision);
    sync_geodata_notice(shell);
    live.publish_tray(shell);
    quit
}

fn finish_routing_completion(
    shell: &mut ShellState,
    completion: crate::gpui_app::preferences::RoutingSaveCompletion,
) {
    if let Some(error) = completion.error {
        shell.preferences_error = Some(error.clone());
        shell.preferences_feedback = None;
        shell.status_notice = Some(error);
    } else if let Some(cleared) = completion.cleared_error {
        if shell
            .preferences_error
            .as_deref()
            .is_some_and(|error| error.contains(cleared.as_str()))
        {
            shell.preferences_error = None;
        }
        if shell
            .status_notice
            .as_deref()
            .is_some_and(|notice| notice.contains(cleared.as_str()))
        {
            shell.status_notice = None;
        }
    }
}

fn apply_privileges_report(
    live: &Arc<LiveRuntime>,
    shell: &mut ShellState,
    report: &PrivilegesReport,
) {
    let runtime_mode = live
        .bridge
        .hello()
        .map(|hello| hello.runtime_mode)
        .unwrap_or(RuntimeMode::User);
    let privileges = Privileges::from_report(report, runtime_mode);
    shell.apply_bypass_probe(privileges.bypass());
    let helper_needed =
        shell.desktop.settings.backend.backend_type == v2ray_rs_core::models::BackendType::Xray;
    let backend = shell
        .desktop
        .settings
        .backend
        .binary_path
        .as_ref()
        .map(std::path::PathBuf::from);
    let status = privileges.status(helper_needed, backend.as_deref());
    shell.tun_capability_message = Some(status.message);
    shell.tun_grant_visible = status.grant_visible && privileges.grant_available();
    shell.tun_net_admin_ready = status.tun_ready;
    shell.antidpi_caps_ready = status.antidpi_ready;
}

fn apply_appearance_to_window(
    live: &LiveRuntime,
    appearance: &AppearanceSettings,
    cx: &mut gpui_kit::App,
) {
    let main = live.main_window.lock().unwrap().clone();
    if let Some(main) = main {
        let _ = main.handle.update(cx, |_, window, cx| {
            theme::apply_theme_preference(appearance, Some(window), cx);
        });
    } else {
        theme::apply_theme_preference(appearance, None, cx);
    }
}

pub(super) fn handle_ui_event(event: UiEvent, live: &Arc<LiveRuntime>, cx: &mut gpui_kit::App) {
    match event {
        UiEvent::Bridge(event) => {
            let became_ready = matches!(
                event,
                BridgeEvent::Phase(crate::desktop::BridgePhase::Ready)
            );
            let error_message = match &event {
                BridgeEvent::Error(message) => Some(message.clone()),
                _ => None,
            };
            let mut updated_appearance = None;
            with_main_shell(live, cx, |shell, cx| {
                let prev_state = shell.desktop.process_state.clone();
                let effects = shell.desktop.apply_bridge_event(event);
                if let Some(message) = error_message {
                    log::warn!("daemon bridge error: {message}");
                }
                if effects.paint_logs {
                    let update = live.runner.logs().take_update();
                    if update.replace {
                        shell.clear_logs();
                    }
                    shell.logs.dropped_total =
                        shell.logs.dropped_total.saturating_add(update.dropped);
                    shell.append_log_batch(update.lines);
                }
                if effects.refresh_snapshot {
                    updated_appearance = live.refresh_snapshot(shell);
                    live.maybe_start_qual_workload(&shell.subscriptions);
                }
                if effects.refresh_status {
                    live.request_daemon_status(shell.desktop.attachment);
                }
                if let Some(transition) = effects.transition {
                    if transition.notify {
                        live.notify_tray_transition(&prev_state, &shell.desktop.process_state);
                    }
                    if let Some(error) = transition.error {
                        shell.status_notice = Some(error);
                    }
                }
                if let Some(change) = effects.state_change {
                    if change.stopped {
                        shell.active_node = None;
                        shell.logs.set_running(false);
                    }
                    if change.stopped && shell.desktop.pending_exit {
                        let continuation = shell.desktop.after_session_terminal();
                        if apply_recovery_continuation(live, shell, cx, continuation) {
                            cx.quit();
                            return;
                        }
                    }
                }
                match &shell.desktop.process_state {
                    ProcessState::Running => {
                        shell.logs.set_running(true);
                        if let Some(metadata) = &shell.desktop.connection_status {
                            shell.active_node = Some(metadata.node_ref);
                        }
                    }
                    ProcessState::Stopped | ProcessState::Error { .. } => {
                        shell.logs.set_running(false);
                        shell.active_node = None;
                    }
                    _ => {}
                }
                if let Some(reason) = effects.health_announce {
                    shell.status_notice = Some(format!("{}: {reason}", tr("Proxy not responding")));
                    if shell.desktop.settings.notifications_enabled
                        && let Some(handle) = live.tray_handle.lock().unwrap().as_ref()
                    {
                        handle.notify(&tr("Proxy not responding"), &reason);
                    }
                }
                if let Some(detail) = effects.degraded_notice {
                    shell.status_notice = Some(detail);
                }
                if let Some(reason) = effects.shutdown {
                    log::warn!("daemon reported shutdown: {reason:?}");
                    shell.status_notice = Some(tr("v2ray-rsd is shutting down"));
                }
                if effects.recovery_changed
                    && shell.desktop.pending_exit
                    && shell.desktop.cleanup_pending
                {
                    present_recovery(shell);
                    present_recovery_window(live, shell, cx);
                }
                if effects.geodata_changed
                    && let Some(status) = &shell.desktop.geodata
                {
                    let status = status.clone();
                    apply_geodata_status(shell, &status);
                }
                if let Some(session_event) = effects.session_event {
                    match session_event {
                        SessionEvent::Toast(message) => {
                            shell.status_notice = Some(message);
                        }
                        SessionEvent::Health(_, Health::Unhealthy(detail)) => {
                            log::warn!("proxy unhealthy: {detail}");
                        }
                        SessionEvent::Health(_, Health::Healthy) => {}
                        SessionEvent::DnsHealth(_, bad) => {
                            if bad {
                                shell.status_notice = Some(tr("DNS health check failed"));
                            }
                        }
                        SessionEvent::TunGrantRequired(_) => {
                            shell.status_notice = Some(tr("TUN privileges are required"));
                            shell.preferences_error = Some(tr("TUN privileges are required"));
                        }
                        SessionEvent::CleanupPending(_, detail)
                        | SessionEvent::CleanupRecoveryRequired(_, detail) => {
                            shell.status_notice = Some(detail);
                            if shell.desktop.pending_exit && shell.desktop.cleanup_pending {
                                present_recovery(shell);
                                present_recovery_window(live, shell, cx);
                            }
                        }
                        SessionEvent::EngineDegraded { detail, .. } => {
                            shell.status_notice = Some(detail);
                        }
                        SessionEvent::NodePins(_, _) => {}
                        SessionEvent::OfferSubscriptionRefresh { message, .. } => {
                            shell.status_notice = Some(message);
                        }
                        SessionEvent::State(_, _, _) => {}
                    }
                }
                live.publish_tray(shell);
                cx.notify();
            });
            if let Some(appearance) = updated_appearance {
                apply_appearance_to_window(live, &appearance, cx);
            }
            if became_ready {
                live.spawn_privileges_probe();
            }
        }
        UiEvent::TrayWake => {
            while let Some(input) = live.runner.take_tray_input() {
                match input {
                    TrayInput::Connect => {
                        with_main_shell(live, cx, |shell, _| {
                            request_plan_connect(live, shell);
                        });
                    }
                    TrayInput::Disconnect(generation) => {
                        with_main_shell(live, cx, |shell, _| {
                            let accepted = generation.map_or_else(
                                || live.runner.may_stop(),
                                |id| {
                                    shell.desktop.accepts_generation(id)
                                        && shell.desktop.may_stop_from_tray()
                                },
                            );
                            if accepted {
                                request_tray_disconnect(live, shell);
                            }
                        });
                    }
                    TrayInput::ShowWindow => {
                        present_main_window(live, None, cx);
                    }
                    TrayInput::HostLost => {
                        let mut decision = None;
                        with_main_shell(live, cx, |shell, _| {
                            decision = Some(shell.lifecycle.on_tray_host_lost());
                        });
                        if matches!(decision, Some(OpenDecision::SpawnOpenWindow(_))) {
                            let main = live.main_window.lock().unwrap().clone();
                            if let Some(main) = main {
                                spawn_reopen_main_window(live, main.view.clone(), cx);
                            }
                        }
                    }
                    TrayInput::HostRestored => {
                        let mut decision = None;
                        with_main_shell(live, cx, |shell, _| {
                            decision = shell.lifecycle.on_tray_host_restored();
                        });
                        if matches!(decision, Some(OpenDecision::SpawnOpenWindow(_))) {
                            let main = live.main_window.lock().unwrap().clone();
                            if let Some(main) = main {
                                spawn_reopen_main_window(live, main.view.clone(), cx);
                            }
                        }
                    }
                    TrayInput::Quit => {
                        let mut quit = false;
                        with_main_shell(live, cx, |shell, cx| {
                            quit = request_quit(live, shell, cx);
                        });
                        if quit {
                            cx.quit();
                            return;
                        }
                    }
                    TrayInput::Saturated => {}
                }
            }
        }
        UiEvent::ActivateWindow => {
            live.activation_pending.store(false, Ordering::Release);
            let token = live.activation_token.lock().unwrap().take();
            present_main_window(live, token, cx);
        }
        UiEvent::QuitSignal => {
            with_main_shell(live, cx, |shell, cx| {
                let outcome = shell.lifecycle.on_quit_signal(&mut shell.desktop, true);
                match outcome {
                    SignalOutcome::ForceExit => {
                        log::warn!("quit signal received again while exit is pending, exiting");
                        live.publish_tray(shell);
                        cx.quit();
                    }
                    SignalOutcome::StartQuitFlush => {
                        if shell.discard_in_flight {
                            live.publish_tray(shell);
                        } else if shell.collections_pending() {
                            shell.connect_after_flush = false;
                            shell.barrier_after_collections = true;
                            super::callbacks::start_collection_saves(live, shell);
                        } else {
                            live.flush_workspace(shell, PersistenceKind::Quit);
                        }
                    }
                    SignalOutcome::AwaitShutdown => {
                        live.publish_tray(shell);
                    }
                }
            });
        }
        UiEvent::WorkspaceFlushed {
            kind,
            awaiting,
            error,
        } => {
            let mut quit = false;
            with_main_shell(live, cx, |shell, cx| {
                quit = on_workspace_flushed(live, shell, cx, kind, awaiting, error);
            });
            if quit {
                cx.quit();
            }
        }
        UiEvent::DaemonStatusFetched { attachment, result } => {
            with_main_shell(live, cx, |shell, cx| {
                if attachment != shell.desktop.attachment
                    || !matches!(shell.desktop.phase, crate::desktop::BridgePhase::Ready)
                {
                    return;
                }
                match result {
                    Ok(status) => {
                        let prev = shell.desktop.process_state.clone();
                        if let Some(transition) = shell.desktop.apply_daemon_status(&status) {
                            if transition.notify {
                                live.notify_tray_transition(&prev, &shell.desktop.process_state);
                            }
                            if let Some(error) = transition.error {
                                shell.status_notice = Some(error);
                            }
                        }
                        if let Some(geodata) = &shell.desktop.geodata {
                            let geodata = geodata.clone();
                            apply_geodata_status(shell, &geodata);
                        }
                        match &shell.desktop.process_state {
                            ProcessState::Running => {
                                shell.logs.set_running(true);
                                if let Some(metadata) = &shell.desktop.connection_status {
                                    shell.active_node = Some(metadata.node_ref);
                                }
                            }
                            ProcessState::Stopped | ProcessState::Error { .. } => {
                                shell.logs.set_running(false);
                                shell.active_node = None;
                            }
                            _ => {}
                        }
                        if shell.desktop.pending_exit && shell.desktop.cleanup_pending {
                            present_recovery(shell);
                            present_recovery_window(live, shell, cx);
                        }
                        shell.tun_marker_present = false;
                        live.publish_tray(shell);
                    }
                    Err(error) => {
                        log::warn!("daemon status fetch failed: {error}");
                    }
                }
            });
        }
        UiEvent::ConfigPreviewFetched(result) => {
            with_main_shell(live, cx, |shell, _| match result {
                Ok(preview) => {
                    shell.config_preview_redacted = preview.config.clone();
                    shell.config_preview_json = preview.config;
                }
                Err(error) => {
                    let message = format!("{}: {error}", tr("Failed to generate preview"));
                    shell.config_preview_redacted = message.clone();
                    shell.config_preview_json = message;
                }
            });
        }
        UiEvent::OperatorRecoveryFinished(result) => {
            with_main_shell(live, cx, |shell, cx| match result {
                Ok(state) => {
                    let recovered = matches!(state, RecoveryState::Clean);
                    shell.desktop.apply_recovery(state);
                    let continuation = shell.desktop.recovery_finished(recovered);
                    shell.status_notice = Some(if recovered {
                        tr("TUN operator recovery completed cleanly")
                    } else {
                        shell
                            .desktop
                            .recovery_message()
                            .unwrap_or_else(|| tr("Cleanup recovery is still required"))
                    });
                    live.publish_tray(shell);
                    if apply_recovery_continuation(live, shell, cx, continuation) {
                        cx.quit();
                    }
                }
                Err(error) => {
                    shell.desktop.recovery_retry_failed();
                    log::error!("operator recovery failed: {error}");
                    shell.status_notice =
                        Some(format!("{}: {error}", tr("Operator recovery failed")));
                    live.publish_tray(shell);
                    if shell.desktop.pending_exit && shell.desktop.cleanup_pending {
                        present_recovery(shell);
                        present_recovery_window(live, shell, cx);
                    }
                }
            });
        }
        UiEvent::DiscardFinished { result } => {
            let mut quit = false;
            let mut updated_appearance = None;
            with_main_shell(live, cx, |shell, cx| {
                let cutoff = if shell.discard_in_flight {
                    shell.discard_sequence
                } else {
                    shell.desktop.settings_seq
                };
                match *result {
                    Ok(_) => {
                        shell.complete_discard(Ok(()));
                        let cutoff = shell.invalidate_pending_receipts_through(cutoff);
                        live.routing_completions
                            .lock()
                            .unwrap()
                            .retain(|seq, _| *seq > cutoff);
                        updated_appearance = live.refresh_snapshot(shell);
                        live.request_daemon_status(shell.desktop.attachment);
                        crate::gpui_app::preferences::invalidate_routing_saves(
                            cx,
                            &shell.routing_rules,
                        );
                        shell.status_notice = Some(tr("Runtime changes discarded").to_string());
                        if shell.desktop.pending_exit {
                            quit = request_quit(live, shell, cx);
                        }
                    }
                    Err(error) => {
                        let message =
                            format!("{}: {error}", tr("Failed to discard runtime changes"));
                        shell.complete_discard(Err(message.clone()));
                        shell.status_notice = Some(message);
                        if shell.desktop.pending_exit {
                            shell.desktop.pending_exit = false;
                            shell.desktop.quit_flush_abandoned = false;
                            shell.barrier_after_collections = false;
                            present_recovery_window(live, shell, cx);
                        }
                        live.publish_tray(shell);
                    }
                }
            });
            if let Some(appearance) = updated_appearance {
                apply_appearance_to_window(live, &appearance, cx);
            }
            if quit {
                cx.quit();
            }
        }
        UiEvent::GeodataFinished(result) => {
            with_main_shell(live, cx, |shell, _| {
                shell.downloading_geodata = false;
                match result {
                    Ok(status) => {
                        shell.desktop.geodata = Some(status.clone());
                        apply_geodata_status(shell, &status);
                        shell.preferences_error = None;
                        shell.preferences_feedback = Some(tr("Geodata updated").to_string());
                        shell.status_notice = Some(tr("Geodata downloaded successfully"));
                        live.publish_tray(shell);
                    }
                    Err(error) => {
                        shell.preferences_feedback = None;
                        shell.preferences_error = Some(error.clone());
                        shell.status_notice =
                            Some(format!("{}: {error}", tr("Geodata download failed")));
                    }
                }
            });
        }
        UiEvent::BackendsDetected(backends) => {
            with_main_shell(live, cx, |shell, _| {
                shell.detected_backends = backends;
            });
        }
        UiEvent::LinuxDarkFallbackDetected(fallback_dark) => {
            let main = live.main_window.lock().unwrap().clone();
            if let Some(main) = main {
                let _ = main.handle.update(cx, |_, window, cx| {
                    theme::set_linux_dark_fallback(fallback_dark, Some(window), cx);
                });
            } else {
                theme::set_linux_dark_fallback(fallback_dark, None, cx);
            }
        }
        UiEvent::TrayHostRegistered(registered) => {
            with_main_shell(live, cx, |shell, _| {
                shell.lifecycle.tray_host_registered = registered;
            });
        }
        UiEvent::SettingsResetFinished(result) => {
            let mut updated_appearance = None;
            with_main_shell(live, cx, |shell, _| match result {
                Ok(settings) => {
                    let prev_appearance = shell.desktop.settings.appearance.clone();
                    shell.confirm_settings_repair();
                    shell.desktop.settings = (*settings).clone();
                    shell.committed_settings = (*settings).clone();
                    shell.settings_baseline = SettingsBaseline::new(&shell.committed_settings);
                    shell.lifecycle.minimize_to_tray = shell.desktop.settings.minimize_to_tray;
                    shell.inputs_stale = true;
                    if shell.desktop.settings.appearance != prev_appearance {
                        updated_appearance = Some(shell.desktop.settings.appearance.clone());
                    }
                    live.set_tray_notifications_enabled(
                        shell.desktop.settings.notifications_enabled,
                    );
                    live.spawn_privileges_probe();
                    live.refresh_config_preview(shell);
                    live.update_restart_banner(shell);
                    sync_geodata_notice(shell);
                    live.publish_tray(shell);
                }
                Err(error) => {
                    shell.status_notice =
                        Some(format!("{}: {error}", tr("Failed to reset settings")));
                }
            });
            if let Some(appearance) = updated_appearance {
                apply_appearance_to_window(live, &appearance, cx);
            }
        }
        UiEvent::RoutingRulesResetFinished(result) => {
            with_main_shell(live, cx, |shell, cx| match result {
                Ok(rules) => {
                    shell.confirm_routing_repair();
                    shell.routing_rules = (*rules).clone();
                    crate::gpui_app::preferences::invalidate_routing_saves(
                        cx,
                        &shell.routing_rules,
                    );
                    live.refresh_routing_dependents(shell);
                    live.refresh_config_preview(shell);
                    live.update_restart_banner(shell);
                    sync_geodata_notice(shell);
                    live.publish_tray(shell);
                }
                Err(error) => {
                    shell.status_notice =
                        Some(format!("{}: {error}", tr("Failed to reset routing rules")));
                }
            });
        }
        UiEvent::SubscriptionsResetFinished(result) => {
            with_main_shell(live, cx, |shell, _| match result {
                Ok(subscriptions) => {
                    shell.confirm_subscriptions_repair();
                    shell.subscriptions = (*subscriptions).clone();
                    shell.sync_save_baselines();
                    shell.recompute_active_nodes();
                    shell.bump_collection_revision();
                    live.refresh_config_preview(shell);
                    live.update_restart_banner(shell);
                    sync_geodata_notice(shell);
                    live.publish_tray(shell);
                }
                Err(error) => {
                    shell.status_notice =
                        Some(format!("{}: {error}", tr("Failed to reset subscriptions")));
                }
            });
        }
        UiEvent::ManualNodesResetFinished(result) => {
            with_main_shell(live, cx, |shell, _| match result {
                Ok(nodes) => {
                    shell.confirm_manual_nodes_repair();
                    shell.manual_nodes = (*nodes).clone();
                    shell.sync_save_baselines();
                    shell.recompute_active_nodes();
                    shell.bump_collection_revision();
                    live.refresh_config_preview(shell);
                    live.update_restart_banner(shell);
                    live.publish_tray(shell);
                }
                Err(error) => {
                    shell.status_notice =
                        Some(format!("{}: {error}", tr("Failed to reset manual nodes")));
                }
            });
        }
        UiEvent::SubscriptionRefreshed { sub_id, result } => {
            with_main_shell(live, cx, |shell, _| {
                shell.refreshing_subs.remove(&sub_id);
                match result {
                    Ok(report) => match live.bridge.subscriptions_snapshot() {
                        Ok(committed) => {
                            let Some(updated) = committed.iter().find(|s| s.id == sub_id) else {
                                return;
                            };
                            let name = updated.name.clone();
                            let invalidated: Vec<Uuid> = shell
                                .subscriptions
                                .iter()
                                .find(|s| s.id == sub_id)
                                .map(|slot| {
                                    slot.nodes
                                        .iter()
                                        .filter(|old| {
                                            !updated.nodes.iter().any(|node| {
                                                node.id == old.id
                                                    && same_connection(&old.node, &node.node)
                                            })
                                        })
                                        .map(|old| old.id)
                                        .collect()
                                })
                                .unwrap_or_default();
                            if shell.merge_refreshed_subscription(sub_id, &committed) {
                                for node_id in invalidated {
                                    let key = ConnectionNodeRef::Subscription {
                                        subscription_id: sub_id,
                                        node_id,
                                    };
                                    shell.node_real_delay.remove(&key);
                                    shell.node_tcp_latency.remove(&key);
                                }
                                live.update_restart_banner(shell);
                                live.refresh_config_preview(shell);
                                sync_geodata_notice(shell);
                                live.publish_tray(shell);
                                shell.status_notice = Some(format!(
                                    "{name}: {} {}",
                                    report.node_count,
                                    tr("nodes updated")
                                ));
                            }
                        }
                        Err(error) => {
                            shell.status_notice =
                                Some(format!("{}: {error}", tr("Subscription refresh failed")));
                        }
                    },
                    Err(error) => {
                        shell.status_notice =
                            Some(format!("{}: {error}", tr("Subscription refresh failed")));
                    }
                }
            });
        }
        UiEvent::SettingsSaved { seq, result } => {
            let mut updated_appearance = None;
            with_main_shell(live, cx, |shell, cx| {
                let prev_appearance = shell.desktop.settings.appearance.clone();
                let prev_backend = (
                    shell.committed_settings.backend.backend_type,
                    shell.committed_settings.backend.binary_path.clone(),
                );
                if shell.on_settings_saved(seq, result) {
                    let next_backend = (
                        shell.desktop.settings.backend.backend_type,
                        shell.desktop.settings.backend.binary_path.clone(),
                    );
                    if next_backend != prev_backend {
                        live.probe_results.lock().unwrap().invalidate_backend_jobs();
                    }
                    live.set_tray_notifications_enabled(
                        shell.desktop.settings.notifications_enabled,
                    );
                    live.spawn_privileges_probe();
                    live.refresh_config_preview(shell);
                    live.update_restart_banner(shell);
                    sync_geodata_notice(shell);
                } else {
                    live.set_tray_notifications_enabled(
                        shell.desktop.settings.notifications_enabled,
                    );
                }
                if shell.desktop.settings.appearance != prev_appearance {
                    updated_appearance = Some(shell.desktop.settings.appearance.clone());
                }
                let decision = shell.desktop.resume_deferred_flush();
                if apply_flush_decision(live, shell, cx, decision) {
                    cx.quit();
                }
                live.publish_tray(shell);
            });
            if let Some(appearance) = updated_appearance {
                apply_appearance_to_window(live, &appearance, cx);
            }
        }
        UiEvent::SubscriptionsSaved { revision, result } => {
            with_main_shell(live, cx, |shell, _| {
                let error = result.as_ref().err().cloned();
                let rolled_back = shell.on_subscriptions_saved(revision, result);
                if rolled_back {
                    if let Some(err) = error {
                        shell.status_notice = Some(err);
                    }
                    live.refresh_config_preview(shell);
                    live.update_restart_banner(shell);
                    sync_geodata_notice(shell);
                }
                resume_collection_barrier(live, shell);
            });
        }
        UiEvent::ManualNodesSaved { revision, result } => {
            with_main_shell(live, cx, |shell, _| {
                let error = result.as_ref().err().cloned();
                let rolled_back = shell.on_manual_nodes_saved(revision, result);
                if rolled_back {
                    if let Some(err) = error {
                        shell.status_notice = Some(err);
                    }
                    live.refresh_config_preview(shell);
                    live.update_restart_banner(shell);
                }
                resume_collection_barrier(live, shell);
            });
        }
        UiEvent::RoutingRulesSaved {
            seq,
            revision,
            result,
        } => {
            let mut quit = false;
            with_main_shell(live, cx, |shell, cx| {
                if apply_routing_saved(live, shell, cx, seq, revision, result) {
                    quit = true;
                }
            });
            if quit {
                cx.quit();
            }
        }
        UiEvent::SubscriptionPinged {
            job,
            sub_id,
            targets,
            revision,
            latencies,
        } => {
            with_main_shell(live, cx, |shell, _| {
                let job_accepted = {
                    let mut probes = live.probe_results.lock().unwrap();
                    let ok = probes.accepts(job);
                    probes.abandon(job);
                    ok
                };
                shell.pinging_subs.remove(&sub_id);
                if !job_accepted {
                    return;
                }
                let Some(sub_name) = shell
                    .subscriptions
                    .iter()
                    .find(|s| s.id == sub_id)
                    .map(|s| s.name.clone())
                else {
                    return;
                };
                let total = targets.len();
                let accepted = shell.apply_probe_results(
                    sub_id,
                    ProbeInputs {
                        targets: &targets,
                        kind: ProbeKind::Latency,
                        delays: &latencies,
                        egress: &[],
                        verdicts: &[],
                        revision,
                    },
                    &live.latency_writes,
                );
                if accepted.is_empty() {
                    return;
                }
                let reachable = accepted
                    .iter()
                    .filter(|(_, sample)| matches!(sample, ProbeSample::Tcp(Some(_))))
                    .count();
                shell.status_notice = Some(format!(
                    "{sub_name}: {reachable}/{total} {}",
                    tr("nodes reachable")
                ));
            });
        }
        UiEvent::SubscriptionProbeFinished {
            job,
            sub_id,
            is_availability,
            targets,
            revision,
            delays,
            egress,
            verdicts,
            diagnostic,
        } => {
            with_main_shell(live, cx, |shell, _| {
                let job_accepted = {
                    let mut probes = live.probe_results.lock().unwrap();
                    let ok = probes.accepts(job);
                    probes.abandon(job);
                    ok
                };
                if is_availability {
                    shell.availability_subs.remove(&sub_id);
                } else {
                    shell.real_delay_subs.remove(&sub_id);
                }
                if !job_accepted {
                    return;
                }
                let Some(sub_name) = shell
                    .subscriptions
                    .iter()
                    .find(|s| s.id == sub_id)
                    .map(|s| s.name.clone())
                else {
                    return;
                };
                let kind = if is_availability {
                    ProbeKind::Availability
                } else {
                    ProbeKind::RealDelay
                };
                let total = targets.len();
                let accepted = shell.apply_probe_results(
                    sub_id,
                    ProbeInputs {
                        targets: &targets,
                        kind,
                        delays: &delays,
                        egress: &egress,
                        verdicts: &verdicts,
                        revision,
                    },
                    &live.latency_writes,
                );
                if accepted.is_empty() {
                    return;
                }
                let measured = accepted
                    .iter()
                    .filter(|(_, sample)| {
                        matches!(
                            sample,
                            ProbeSample::RealDelay {
                                delay_ms: Some(_),
                                ..
                            }
                        )
                    })
                    .count();
                shell.status_notice = if let Some(diag) = diagnostic {
                    Some(format!("{sub_name}: {diag}"))
                } else if is_availability {
                    Some(format!(
                        "{sub_name}: {measured}/{total} {}",
                        tr("nodes checked")
                    ))
                } else {
                    Some(format!(
                        "{sub_name}: {measured}/{total} {}",
                        tr("real delays measured")
                    ))
                };
            });
        }
        UiEvent::ManualNodePinged {
            job,
            target,
            revision,
            latency_ms,
        } => {
            with_main_shell(live, cx, |shell, _| {
                let job_accepted = {
                    let mut probes = live.probe_results.lock().unwrap();
                    let ok = probes.accepts(job);
                    probes.abandon(job);
                    ok
                };
                if !job_accepted {
                    return;
                }
                let Some(name) = shell
                    .manual_nodes
                    .iter()
                    .find(|n| n.id == target.node_id)
                    .map(|manual| manual.node.remark().unwrap_or("Node").to_string())
                else {
                    return;
                };
                let Some(_sample) = shell.apply_manual_probe_result(
                    &target,
                    latency_ms,
                    revision,
                    &live.latency_writes,
                ) else {
                    return;
                };
                shell.status_notice = Some(match latency_ms {
                    Some(ms) => format!("{name}: {ms}ms"),
                    None => format!("{name}: {}", tr("unreachable")),
                });
            });
        }
        UiEvent::PrivilegesProbed(result) => {
            with_main_shell(live, cx, |shell, _| match result {
                Ok(report) => apply_privileges_report(live, shell, &report),
                Err(error) => log::warn!("privilege probe failed: {error}"),
            });
        }
        UiEvent::PrivilegesGranted(result) => {
            with_main_shell(live, cx, |shell, _| match result {
                Ok(report) => {
                    apply_privileges_report(live, shell, &report);
                    shell.preferences_error = None;
                    shell.preferences_feedback =
                        Some(tr("Privileges granted successfully").to_string());
                }
                Err(error) => {
                    shell.preferences_feedback = None;
                    shell.preferences_error = Some(error.clone());
                    shell.status_notice =
                        Some(format!("{}: {error}", tr("Privilege grant failed")));
                }
            });
        }
        UiEvent::QualWorkloadTick(tick, stats) => {
            let mut applied = false;
            with_main_shell(live, cx, |shell, _| {
                shell.append_workload_log_batch(tick.lines);
                let known = shell.subscriptions.iter().any(|sub| {
                    sub.id == tick.sub_id && sub.nodes.iter().any(|n| n.id == tick.node_id)
                });
                if known {
                    shell.apply_tcp_probe(
                        ConnectionNodeRef::Subscription {
                            subscription_id: tick.sub_id,
                            node_id: tick.node_id,
                        },
                        Some(tick.latency_ms),
                    );
                }
                applied = known;
            });
            stats.record_logs(2);
            if applied {
                stats.record_probes(1);
            }
            stats.release_slot();
        }
        UiEvent::Notice(message) => {
            with_main_shell(live, cx, |shell, _| {
                shell.status_notice = Some(message);
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::desktop::bridge::{BridgeEvent, BridgePhase};
    use crate::gpui_app::lifecycle::{SignalOutcome, WindowPhase};
    use crate::gpui_app::live::tests::{open_main_window_for_test, test_live, test_runtime};
    use tempfile::TempDir;
    use v2ray_rs_core::profile::AppProfile;
    use v2ray_rs_protocol::MutationResult;

    fn pending_exit_state() -> ShellState {
        let mut state = ShellState::new(AppSettings::default());
        assert_eq!(
            state.lifecycle.on_quit_signal(&mut state.desktop, false),
            SignalOutcome::StartQuitFlush
        );
        assert!(state.desktop.pending_exit);
        state
    }

    #[gpui_kit::test]
    fn finish_quit_waits_for_discard_and_exits_once_cleared(cx: &mut gpui_kit::TestAppContext) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());
        let mut shell = pending_exit_state();
        shell.discard_in_flight = true;

        let exited = cx.update(|cx| finish_quit(&live, &mut shell, cx));
        assert!(!exited);
        assert!(shell.desktop.pending_exit);
        assert!(!shell.desktop.exit_issued);

        shell.discard_in_flight = false;
        let exited = cx.update(|cx| finish_quit(&live, &mut shell, cx));
        assert!(exited);
        assert!(shell.desktop.exit_issued);
    }

    #[gpui_kit::test]
    fn finish_quit_waits_for_collection_saves_and_resumes_quit_barrier(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());
        let mut shell = pending_exit_state();
        let (revision, _) = shell.begin_subscriptions_save();
        assert!(shell.collections_pending());

        let exited = cx.update(|cx| finish_quit(&live, &mut shell, cx));
        assert!(!exited);
        assert!(!shell.desktop.exit_issued);
        assert!(shell.barrier_after_collections);
        assert!(!shell.connect_after_flush);
        assert!(shell.desktop.persistence_flush.is_none());

        let _ = shell.on_subscriptions_saved(revision, Ok(Arc::new(Vec::new())));
        assert!(!shell.collections_pending());
        resume_collection_barrier(&live, &mut shell);
        assert!(!shell.barrier_after_collections);
        assert_eq!(shell.desktop.persistence_flush, Some(PersistenceKind::Quit));
    }

    #[gpui_kit::test]
    fn discard_finished_success_resumes_pending_quit_flush(cx: &mut gpui_kit::TestAppContext) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());
        let mut state = pending_exit_state();
        state
            .desktop
            .apply_bridge_event(BridgeEvent::Phase(BridgePhase::Ready));
        state.discard_in_flight = true;
        state.discard_sequence = state.desktop.settings_seq;
        let view = open_main_window_for_test(cx, &live, state);

        cx.update(|cx| {
            handle_ui_event(
                UiEvent::DiscardFinished {
                    result: Box::new(Ok(MutationResult { revision: 1 })),
                },
                &live,
                cx,
            );
        });

        let (pending_exit, discard_in_flight, persistence_flush) = cx.update(|cx| {
            view.update(cx, |view, _| {
                (
                    view.state.desktop.pending_exit,
                    view.state.discard_in_flight,
                    view.state.desktop.persistence_flush,
                )
            })
        });
        assert!(pending_exit);
        assert!(!discard_in_flight);
        assert_eq!(persistence_flush, Some(PersistenceKind::Quit));
    }

    #[gpui_kit::test]
    fn discard_finished_failure_cancels_quit_and_restores_window(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());
        let mut state = pending_exit_state();
        state.discard_in_flight = true;
        state.discard_sequence = state.desktop.settings_seq;
        let view = open_main_window_for_test(cx, &live, state);

        cx.update(|cx| {
            handle_ui_event(
                UiEvent::DiscardFinished {
                    result: Box::new(Err("boom".into())),
                },
                &live,
                cx,
            );
        });

        let (pending_exit, exit_issued, discard_in_flight, persistence_flush, phase, error) = cx
            .update(|cx| {
                view.update(cx, |view, _| {
                    (
                        view.state.desktop.pending_exit,
                        view.state.desktop.exit_issued,
                        view.state.discard_in_flight,
                        view.state.desktop.persistence_flush,
                        view.state.lifecycle.phase,
                        view.state.preferences_error.clone(),
                    )
                })
            });
        assert!(!pending_exit);
        assert!(!exit_issued);
        assert!(!discard_in_flight);
        assert!(persistence_flush.is_none());
        assert_eq!(phase, WindowPhase::Visible);
        assert!(
            error
                .as_deref()
                .is_some_and(|message| message.contains("boom")),
            "discard failure must surface the error: {error:?}"
        );
    }

    fn sample_privileges_report() -> PrivilegesReport {
        PrivilegesReport {
            helper: v2ray_rs_protocol::HelperAccess::Ready,
            helper_path: "/usr/local/lib/v2ray-rs/v2ray-rs-netctl".into(),
            antidpi_path: "/usr/local/lib/v2ray-rs/v2ray-rs-antidpi".into(),
            antidpi_access: v2ray_rs_protocol::HelperAccess::Ready,
            antidpi_caps: true,
            antidpi_caps_error: None,
            net_admin: true,
            net_admin_error: None,
            backend_net_admin: true,
            backend_net_admin_error: None,
            grant_eligible: false,
            host_ipv6: false,
            helper_stale: false,
            antidpi_stale: false,
            relocation_required: false,
            bypass_wrapper_on_disk: true,
            bypass_user_exists: true,
        }
    }

    #[gpui_kit::test]
    fn passive_privilege_probe_does_not_overwrite_grant_feedback_or_notice(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());
        let view = open_main_window_for_test(cx, &live, ShellState::new(AppSettings::default()));

        cx.update(|cx| {
            handle_ui_event(
                UiEvent::PrivilegesProbed(Ok(sample_privileges_report())),
                &live,
                cx,
            );
        });
        let (notice, err, feedback, tun_msg) = cx.update(|cx| {
            view.update(cx, |view, _| {
                (
                    view.state.status_notice.clone(),
                    view.state.preferences_error.clone(),
                    view.state.preferences_feedback.clone(),
                    view.state.tun_capability_message.clone(),
                )
            })
        });
        assert!(tun_msg.is_some());
        assert_eq!(notice, None);
        assert_eq!(err, None);
        assert_eq!(feedback, None);

        cx.update(|cx| {
            handle_ui_event(UiEvent::PrivilegesProbed(Err("enoent".into())), &live, cx);
        });
        let (notice, err, feedback) = cx.update(|cx| {
            view.update(cx, |view, _| {
                (
                    view.state.status_notice.clone(),
                    view.state.preferences_error.clone(),
                    view.state.preferences_feedback.clone(),
                )
            })
        });
        assert_eq!(notice, None);
        assert_eq!(err, None);
        assert_eq!(feedback, None);

        cx.update(|cx| {
            handle_ui_event(
                UiEvent::PrivilegesGranted(Ok(sample_privileges_report())),
                &live,
                cx,
            );
        });
        let (notice, err, feedback) = cx.update(|cx| {
            view.update(cx, |view, _| {
                (
                    view.state.status_notice.clone(),
                    view.state.preferences_error.clone(),
                    view.state.preferences_feedback.clone(),
                )
            })
        });
        assert_eq!(notice, None);
        assert_eq!(err, None);
        assert!(feedback.is_some());

        cx.update(|cx| {
            handle_ui_event(UiEvent::PrivilegesGranted(Err("denied".into())), &live, cx);
        });
        let (notice, err, feedback) = cx.update(|cx| {
            view.update(cx, |view, _| {
                (
                    view.state.status_notice.clone(),
                    view.state.preferences_error.clone(),
                    view.state.preferences_feedback.clone(),
                )
            })
        });
        assert!(notice.as_deref().is_some_and(|s| s.contains("denied")));
        assert_eq!(err.as_deref(), Some("denied"));
        assert_eq!(feedback, None);
    }

    #[gpui_kit::test]
    fn geodata_notice_tracks_missing_files_only_when_rules_require_geodata(
        cx: &mut gpui_kit::TestAppContext,
    ) {
        use v2ray_rs_core::models::{DnsRule, ImportedProfile, RuleAction, SubscriptionSource};

        let missing = GeodataStatus {
            geoip_present: false,
            geosite_present: false,
            metadata: None,
            updating: false,
        };
        let present = GeodataStatus {
            geoip_present: true,
            geosite_present: true,
            metadata: None,
            updating: false,
        };

        let mut shell = ShellState::new(AppSettings::default());
        shell.desktop.settings.backend.backend_type = BackendType::Xray;
        shell.desktop.geodata = Some(missing.clone());

        sync_geodata_notice(&mut shell);
        assert!(!shell.missing_geodata_notice);

        let geoip_rule = RoutingRule {
            id: Uuid::new_v4(),
            enabled: true,
            match_condition: RuleMatch::GeoIp {
                country_code: "RU".to_string(),
            },
            action: RuleAction::Direct,
            group: None,
            via_node: None,
        };
        shell
            .routing_rules
            .add_validated(geoip_rule)
            .expect("valid geoip rule");
        sync_geodata_notice(&mut shell);
        assert!(shell.missing_geodata_notice);

        shell.routing_rules.rules_mut()[0].enabled = false;
        sync_geodata_notice(&mut shell);
        assert!(!shell.missing_geodata_notice);

        shell.routing_rules.rules_mut()[0].enabled = true;
        shell.desktop.settings.backend.backend_type = BackendType::SingBox;
        sync_geodata_notice(&mut shell);
        assert!(!shell.missing_geodata_notice);

        shell.routing_rules = RoutingRuleSet::new();
        shell.desktop.settings.backend.backend_type = BackendType::Xray;
        shell.desktop.settings.dns.enabled = true;
        shell.desktop.settings.dns.use_custom_rules = true;
        shell.desktop.settings.dns.rules.push(DnsRule {
            match_condition: DnsRuleMatch::GeoSite {
                category: "cn".to_string(),
            },
            server_tag: "direct".to_string(),
        });
        sync_geodata_notice(&mut shell);
        assert!(shell.missing_geodata_notice);

        shell.desktop.settings.dns.rules.clear();
        shell.desktop.settings.dns.enabled = false;
        shell.subscriptions.push(Subscription {
            id: Uuid::new_v4(),
            name: "geo-sub".to_string(),
            source: SubscriptionSource::File {
                path: "geo.txt".to_string(),
            },
            nodes: Vec::new(),
            last_updated: None,
            auto_update_interval_secs: None,
            enabled: true,
            use_imported_profile: true,
            imported_profile: Some(ImportedProfile {
                rules: vec![RoutingRule {
                    id: Uuid::new_v4(),
                    enabled: true,
                    match_condition: RuleMatch::GeoSite {
                        category: "cn".to_string(),
                    },
                    action: RuleAction::Direct,
                    group: None,
                    via_node: None,
                }],
                dns: None,
                skipped: Vec::new(),
                imported_at: chrono::Utc::now(),
            }),
        });
        sync_geodata_notice(&mut shell);
        assert!(shell.missing_geodata_notice);

        let tmp = TempDir::new().expect("temporary profile directory");
        let paths = AppPaths::for_profile_in(AppProfile::Test, tmp.path());
        let rt = test_runtime();
        let _guard = rt.enter();
        let live = test_live(paths, rt.handle().clone());
        let view = open_main_window_for_test(cx, &live, shell);

        cx.update(|cx| {
            handle_ui_event(UiEvent::GeodataFinished(Ok(present.clone())), &live, cx);
        });
        let (notice_after, stored_geodata) = cx.update(|cx| {
            view.update(cx, |view, _| {
                let after_finish = view.state.missing_geodata_notice;
                sync_geodata_notice(&mut view.state);
                assert!(!view.state.missing_geodata_notice);
                (after_finish, view.state.desktop.geodata.clone())
            })
        });
        assert!(!notice_after);
        assert!(
            stored_geodata
                .as_ref()
                .is_some_and(|status| status.geoip_present && status.geosite_present)
        );
    }
}
