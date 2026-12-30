#[cfg(feature = "gtk-ui")]
use crate::workspace::SettingsBaseline;
use std::collections::BTreeSet;
use v2ray_rs_core::models::{
    AppSettings, ConnectionMetadata, ConnectionNodeRef, HostOverride, LastSuccessMetadata,
};
#[cfg(feature = "gtk-ui")]
use v2ray_rs_core::models::{ManualNode, Subscription};
pub(crate) use v2ray_rs_protocol::{
    DaemonStatus, Event, GeodataStatus, LaunchedSession, ProcessState, RecoveryKind, RecoveryState,
    SessionStatus, ShutdownReason,
};

pub(crate) mod bridge;
mod import_link;
mod intents;
mod persistence;
#[cfg(any(feature = "gpui-ui", feature = "gtk-ui"))]
pub(crate) mod privileges;
mod probes;
mod projection;
mod recovery;
pub(crate) mod runner;
mod session;
#[cfg(any(test, feature = "gpui-ui"))]
pub(crate) mod tun_recovery;

pub(crate) use bridge::{BridgeEvent, BridgePhase};
pub(crate) use import_link::decode_import_link;
pub(crate) use intents::*;
pub(crate) use persistence::{FlushDecision, RoutingDraft, RoutingEdit};
pub(crate) use probes::*;
pub(crate) use projection::*;
pub(crate) use recovery::*;
pub(crate) use session::*;

#[cfg(feature = "gtk-ui")]
pub(crate) const SETTINGS_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);

pub(crate) struct Desktop {
    pub(crate) settings: AppSettings,
    pub(crate) attachment: u64,
    pub(crate) connection_generation: u64,
    pub(crate) grant_generation: Option<u64>,
    pub(crate) last_good_pins: Vec<HostOverride>,
    pub(crate) process_state: ProcessState,
    pub(crate) health: Option<Health>,
    pub(crate) dns_failing: bool,
    pub(crate) connected: bool,
    pub(crate) button_sensitive: bool,
    pub(crate) has_active_nodes: bool,
    pub(crate) connection_status: Option<ConnectionMetadata>,
    pub(crate) launched: Option<LaunchedSession>,
    pub(crate) restart_required: bool,
    pub(crate) pending_exit: bool,
    pub(crate) pending_direct_target: Option<ConnectionNodeRef>,
    #[cfg(any(test, feature = "gtk-ui"))]
    pub(crate) pending_settings: Option<PendingSettings>,
    pub(crate) settings_seq: u64,
    pub(crate) settings_applied_seq: u64,
    pub(crate) settings_save_error: Option<(u64, String)>,
    pub(crate) settings_writes_in_flight: BTreeSet<u64>,
    pub(crate) settings_flush_wait: Option<SettingsFlushWait>,
    #[cfg(any(test, feature = "gtk-ui"))]
    pub(crate) preferences_dialog_id: u64,
    pub(crate) persistence_flush: Option<PersistenceKind>,
    pub(crate) quit_flush_abandoned: bool,
    pub(crate) routing_writes_in_flight: BTreeSet<u64>,
    pub(crate) pending_routing: Option<RoutingDraft>,
    pub(crate) status_prev: ProcessState,
    pub(crate) cleanup_pending: bool,
    pub(crate) cleanup_recovery: bool,
    pub(crate) cleanup_error: Option<String>,
    pub(crate) degraded_generation: Option<u64>,
    pub(crate) settings_saved_seq: u64,
    pub(crate) routing_receipt_seq: u64,
    pub(crate) routing_save_error: Option<String>,
    pub(crate) exit_issued: bool,
    pub(crate) cleanup_retry_in_flight: bool,
    pub(crate) recovery_in_flight: bool,
    pub(crate) recovery: RecoveryState,
    pub(crate) phase: BridgePhase,
    pub(crate) bridge_error: Option<String>,
    pub(crate) daemon_ready: bool,
    pub(crate) snapshot_revision: u64,
    pub(crate) geodata: Option<GeodataStatus>,
}

/// UI work implied by one bridge event. Both frontends consume the same
/// projection so phase, recovery, generation and quit behavior cannot drift.
#[derive(Debug, Default)]
pub(crate) struct BridgeEffects {
    pub(crate) paint_logs: bool,
    pub(crate) refresh_snapshot: bool,
    pub(crate) refresh_status: bool,
    pub(crate) transition: Option<Transition>,
    pub(crate) state_change: Option<StateChange>,
    pub(crate) session_event: Option<SessionEvent>,
    pub(crate) health_announce: Option<String>,
    pub(crate) degraded_notice: Option<String>,
    pub(crate) recovery_changed: bool,
    pub(crate) geodata_changed: bool,
    pub(crate) shutdown: Option<ShutdownReason>,
}

impl Desktop {
    #[cfg(test)]
    pub(crate) fn adopt_history(&mut self, seq: u64, committed: &AppSettings) -> bool {
        if seq <= self.settings_applied_seq {
            return false;
        }
        self.settings
            .last_success
            .clone_from(&committed.last_success);
        let changed = self.settings != *committed;
        self.adopt_committed_settings(seq, committed);
        changed
    }

    pub(crate) fn new(settings: AppSettings) -> Self {
        Self {
            settings,
            attachment: 0,
            connection_generation: 0,
            grant_generation: None,
            last_good_pins: Vec::new(),
            process_state: ProcessState::Stopped,
            health: None,
            dns_failing: false,
            connected: false,
            button_sensitive: false,
            has_active_nodes: false,
            connection_status: None,
            launched: None,
            restart_required: false,
            pending_exit: false,
            pending_direct_target: None,
            #[cfg(any(test, feature = "gtk-ui"))]
            pending_settings: None,
            settings_seq: 0,
            settings_applied_seq: 0,
            settings_save_error: None,
            settings_writes_in_flight: BTreeSet::new(),
            settings_flush_wait: None,
            #[cfg(any(test, feature = "gtk-ui"))]
            preferences_dialog_id: 0,
            persistence_flush: None,
            quit_flush_abandoned: false,
            routing_writes_in_flight: BTreeSet::new(),
            pending_routing: None,
            status_prev: ProcessState::Stopped,
            cleanup_pending: false,
            cleanup_recovery: false,
            cleanup_error: None,
            degraded_generation: None,
            settings_saved_seq: 0,
            routing_receipt_seq: 0,
            routing_save_error: None,
            exit_issued: false,
            cleanup_retry_in_flight: false,
            recovery_in_flight: false,
            recovery: RecoveryState::Clean,
            phase: BridgePhase::Connecting,
            bridge_error: None,
            daemon_ready: false,
            snapshot_revision: 0,
            geodata: None,
        }
    }

    /// Whether connection mutations may be issued now.
    pub(crate) fn can_mutate(&self) -> bool {
        self.daemon_ready
            && matches!(self.phase, BridgePhase::Ready)
            && !self.pending_exit
            && !self.exit_issued
    }

    pub(crate) fn refresh_controls(&mut self) {
        let (_, sensitive) = connect_toggle(&self.process_state);
        self.button_sensitive = sensitive && self.can_mutate();
    }

    #[cfg(test)]
    pub(crate) fn bridge_error_message(&self) -> Option<&str> {
        self.bridge_error.as_deref()
    }

    #[cfg(any(test, feature = "gpui-ui"))]
    pub(crate) fn recovery_message(&self) -> Option<String> {
        tun_recovery::format_recovery_state(&self.recovery)
    }

    /// Applies a fresh snapshot's committed settings unless local edits or
    /// writes are still unresolved. Returns whether local state changed.
    pub(crate) fn apply_snapshot_settings(&mut self, committed: &AppSettings) -> bool {
        if self.settings_flush_wait.is_some() || self.has_dirty_drafts() {
            return false;
        }
        let seq = self
            .settings_seq
            .max(self.settings_applied_seq)
            .saturating_add(1);
        self.settings_seq = seq;
        self.adopt_committed_settings(seq, committed)
    }

    pub(crate) fn apply_bridge_event(&mut self, event: BridgeEvent) -> BridgeEffects {
        let mut effects = BridgeEffects::default();
        match event {
            BridgeEvent::Phase(phase) => {
                self.phase = phase;
                self.daemon_ready = matches!(phase, BridgePhase::Ready);
                match phase {
                    BridgePhase::Ready => {
                        self.bridge_error = None;
                        self.attachment = self.attachment.wrapping_add(1);
                        self.reset_session_for_attachment();
                        effects.refresh_status = true;
                    }
                    BridgePhase::Connecting => self.bridge_error = None,
                    BridgePhase::Failed { .. } if self.bridge_error.is_none() => {
                        self.bridge_error = Some("v2ray-rsd is unavailable".into());
                    }
                    _ => {}
                }
                self.refresh_controls();
            }
            BridgeEvent::Snapshot { revision } => {
                self.snapshot_revision = revision;
                effects.refresh_snapshot = true;
                effects.refresh_status = true;
            }
            BridgeEvent::Daemon(event) => self.apply_daemon_event(event, &mut effects),
            BridgeEvent::Logs => effects.paint_logs = true,
            BridgeEvent::Error(message) => {
                self.bridge_error = Some(message);
                self.daemon_ready = false;
                self.refresh_controls();
            }
        }
        effects
    }

    fn apply_daemon_event(&mut self, event: Event, effects: &mut BridgeEffects) {
        match map_daemon_event(event) {
            DaemonEvent::Snapshot => {
                effects.refresh_snapshot = true;
                effects.refresh_status = true;
            }
            DaemonEvent::Recovery(state) => {
                self.apply_recovery(state);
                effects.recovery_changed = true;
            }
            DaemonEvent::Geodata(status) => {
                self.geodata = Some(status);
                effects.geodata_changed = true;
            }
            DaemonEvent::Shutdown(reason) => effects.shutdown = Some(reason),
            DaemonEvent::Ignored => {}
            DaemonEvent::Session(session_event) => {
                effects.session_event = Some(session_event.clone());
                match session_event {
                    SessionEvent::State(generation, state, metadata) => {
                        let state_for_project = state.clone();
                        if let Some(change) = self.session_state(generation, state, metadata) {
                            effects.transition = Some(self.project(&state_for_project));
                            effects.state_change = Some(change);
                        } else {
                            effects.session_event = None;
                        }
                    }
                    SessionEvent::Health(generation, health) => {
                        if let Some(announce) = self.observe_health(generation, health) {
                            effects.health_announce = Some(announce);
                        } else if !self.accepts_generation(generation) {
                            effects.session_event = None;
                        }
                    }
                    SessionEvent::DnsHealth(generation, failing) => {
                        if !self.observe_dns(generation, failing) {
                            effects.session_event = None;
                        }
                    }
                    SessionEvent::TunGrantRequired(generation) => {
                        if !self.arm_tun_grant(generation) {
                            effects.session_event = None;
                        }
                    }
                    SessionEvent::CleanupPending(generation, detail) => {
                        if !self.accept_cleanup_failure(generation, &detail, false) {
                            effects.session_event = None;
                        }
                    }
                    SessionEvent::CleanupRecoveryRequired(generation, detail) => {
                        if !self.accept_cleanup_failure(generation, &detail, true) {
                            effects.session_event = None;
                        }
                    }
                    SessionEvent::EngineDegraded { generation, detail } => {
                        if self.record_engine_degraded(generation) {
                            effects.degraded_notice = Some(detail);
                        } else {
                            effects.session_event = None;
                        }
                    }
                    SessionEvent::NodePins(generation, pins) => {
                        if !self.accept_node_pins(generation, pins) {
                            effects.session_event = None;
                        }
                    }
                    SessionEvent::Toast(_) | SessionEvent::OfferSubscriptionRefresh { .. } => {}
                }
            }
        }
    }

    /// Applies a full daemon status response. Used after every snapshot and
    /// when reattaching after a daemon restart.
    pub(crate) fn apply_daemon_status(&mut self, status: &DaemonStatus) -> Option<Transition> {
        self.apply_recovery(status.recovery.clone());
        self.geodata = Some(status.geodata.clone());
        let transition = self.apply_session_status(&status.session);
        self.refresh_controls();
        transition
    }
}

/// One accepted preferences edit waiting for the debounce or a flush.
#[cfg(any(test, feature = "gtk-ui"))]
#[derive(Debug, Clone)]
pub(crate) struct PendingSettings {
    pub(crate) dialog_id: u64,
    pub(crate) revision: u64,
    #[cfg(feature = "gtk-ui")]
    pub(crate) settings: AppSettings,
    #[cfg(feature = "gtk-ui")]
    pub(crate) baseline: SettingsBaseline,
}

/// A quit or restart whose barrier resolved while accepted settings edits were
/// still unresolved. The continuation resumes when the last covered receipt
/// lands, so a failed edit is never hidden behind the barrier's own success.
pub(crate) struct SettingsFlushWait {
    pub(crate) kind: PersistenceKind,
    /// Highest submission order the barrier covers.
    pub(crate) through: u64,
    pub(crate) error: Option<String>,
}

/// The action that resumes once the writer barrier resolves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PersistenceKind {
    Quit,
    Restart,
    /// Flushes accepted edits before planning a connection.
    Connect,
}

/// Whether an accepted transition deserves the desktop notification: a real
/// state change from the previously applied state, never a re-announce of
/// an unchanged state, and never the error that duplicates the
/// pending-cleanup recovery banner.
pub(crate) fn transition_notification_allowed(
    from: &ProcessState,
    to: &ProcessState,
    cleanup_pending: bool,
) -> bool {
    from != to && !(cleanup_pending && matches!(to, ProcessState::Error { .. }))
}
