use crate::workspace::SettingsBaseline;
use std::collections::BTreeSet;
use v2ray_rs_core::models::{
    AppSettings, AutoResolveStrategy, BackendType, ConnectionMetadata, ConnectionNodeRef,
    HostOverride, LastSuccessMetadata, ManualNode, Subscription, TunConfig,
};
use v2ray_rs_core::resolve::ConnectionCandidate;
use v2ray_rs_core::runtime_snapshot::RuntimeConfigSnapshot;
use v2ray_rs_process::{ProcessState, StopReason, session::Health};

mod import_link;
mod intents;
mod persistence;
mod preflight;
mod probes;
mod projection;
mod recovery;
pub(crate) mod runner;
mod session;
pub(crate) mod tun_recovery;

pub(crate) use import_link::decode_import_link;
pub(crate) use intents::*;
pub(crate) use persistence::{FlushDecision, RoutingDraft, RoutingEdit};
pub(crate) use preflight::*;
pub(crate) use probes::*;
pub(crate) use recovery::*;
pub(crate) use session::*;

pub(crate) const MAX_AUTO_RECONNECTS: u32 = 3;
pub(crate) const AUTO_RECONNECT_DELAY: std::time::Duration = std::time::Duration::from_secs(5);
pub(crate) const SETTINGS_DEBOUNCE: std::time::Duration = std::time::Duration::from_millis(300);

pub(crate) struct Desktop {
    pub(crate) settings: AppSettings,
    pub(crate) connection_generation: u64,
    pub(crate) grant_generation: Option<u64>,
    pub(crate) last_good_pins: Vec<HostOverride>,
    pub(crate) process_state: ProcessState,
    pub(crate) health: Option<Health>,
    pub(crate) dns_failing: bool,
    pub(crate) reconnect_pending: bool,
    pub(crate) connected: bool,
    pub(crate) button_sensitive: bool,
    pub(crate) has_active_nodes: bool,
    pub(crate) connection_status: Option<ConnectionMetadata>,
    pub(crate) runtime_snapshot: Option<RuntimeConfigSnapshot>,
    pub(crate) restart_required: bool,
    pub(crate) pending_exit: bool,
    pub(crate) pending_direct_target: Option<ConnectionNodeRef>,
    pub(crate) deferred_connect: Option<DeferredConnect>,
    pub(crate) session_target: Option<SessionTarget>,
    pub(crate) pending_settings: Option<PendingSettings>,
    pub(crate) settings_seq: u64,
    pub(crate) settings_applied_seq: u64,
    pub(crate) settings_save_error: Option<(u64, String)>,
    pub(crate) settings_writes_in_flight: BTreeSet<u64>,
    pub(crate) settings_flush_wait: Option<SettingsFlushWait>,
    pub(crate) preferences_dialog_id: u64,
    pub(crate) persistence_flush: Option<PersistenceKind>,
    pub(crate) quit_flush_abandoned: bool,
    pub(crate) routing_writes_in_flight: BTreeSet<u64>,
    pub(crate) pending_routing: Option<RoutingDraft>,
    pub(crate) auto_reconnect_attempts: u32,
    pub(crate) status_prev: ProcessState,
    pub(crate) connection_origin: ConnectOrigin,
    pub(crate) health_failover: HealthFailover,
    pub(crate) reconnect_generation: u32,
    pub(crate) tun_release_in_flight: bool,
    pub(crate) tun_operator_in_flight: bool,
    pub(crate) cleanup_pending: bool,
    pub(crate) cleanup_recovery: bool,
    pub(crate) cleanup_journal_only: bool,
    pub(crate) cleanup_error: Option<String>,
    pub(crate) degraded_generation: Option<u64>,
    pub(crate) settings_saved_seq: u64,
    pub(crate) routing_receipt_seq: u64,
    pub(crate) routing_save_error: Option<String>,
    pub(crate) exit_issued: bool,
    pub(crate) quit_stop_in_flight: bool,
    pub(crate) cleanup_retry_in_flight: bool,
    pub(crate) startup_recovery_pending: bool,
    pub(crate) foreign_tun_owner: Option<u32>,
}

impl Desktop {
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
            cleanup_pending: false,
            cleanup_recovery: false,
            cleanup_journal_only: false,
            cleanup_error: None,
            degraded_generation: None,
            connection_generation: 0,
            grant_generation: None,
            last_good_pins: Vec::new(),
            process_state: ProcessState::Stopped,
            health: None,
            dns_failing: false,
            health_failover: HealthFailover::default(),
            reconnect_pending: false,
            connected: false,
            button_sensitive: true,
            has_active_nodes: false,
            connection_status: None,
            runtime_snapshot: None,
            restart_required: false,
            pending_exit: false,
            pending_direct_target: None,
            deferred_connect: None,
            session_target: None,
            pending_settings: None,
            settings_seq: 0,
            settings_applied_seq: 0,
            settings_save_error: None,
            settings_writes_in_flight: BTreeSet::new(),
            settings_flush_wait: None,
            preferences_dialog_id: 0,
            persistence_flush: None,
            quit_flush_abandoned: false,
            routing_writes_in_flight: BTreeSet::new(),
            pending_routing: None,
            auto_reconnect_attempts: 0,
            status_prev: ProcessState::Stopped,
            connection_origin: ConnectOrigin::User,
            reconnect_generation: 0,
            tun_release_in_flight: false,
            tun_operator_in_flight: false,
            settings_saved_seq: 0,
            routing_receipt_seq: 0,
            routing_save_error: None,
            exit_issued: false,
            quit_stop_in_flight: false,
            cleanup_retry_in_flight: false,
            startup_recovery_pending: false,
            foreign_tun_owner: None,
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectOrigin {
    /// Started by the user: cancels a pending auto-reconnect.
    User,
    /// Fired by the reconnect timer: keeps the attempt budget intact.
    AutoReconnect,
    /// Applies-and-restarts the anchored session: keeps the chosen node and
    /// falls back to the configured strategy when it no longer resolves.
    Restart,
}

/// A connect request received while the previous session is still tearing
/// down. Replaying it on `Stopped` keeps a stop and a start from overlapping.
#[derive(Debug, Clone)]
pub(crate) enum DeferredConnect {
    Plan(ConnectOrigin),
    Node(ConnectionNodeRef, ConnectOrigin),
}

/// One accepted preferences edit waiting for the debounce or a flush.
#[derive(Debug, Clone)]
pub(crate) struct PendingSettings {
    pub(crate) dialog_id: u64,
    pub(crate) revision: u64,
    pub(crate) settings: AppSettings,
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
    from != to && !(cleanup_pending && matches!(to, ProcessState::Error(_)))
}

/// The node the current session attempt is anchored to, and whether it ever
/// reached `Running`. An established target survives backend errors and is
/// retried within the auto-reconnect budget; an unestablished one surfaces
/// the failure immediately. A session the user ended drops it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct SessionTarget {
    pub(crate) node: ConnectionNodeRef,
    pub(crate) established: bool,
}

/// Health failover progress for the strategy-picked session. `candidates` is
/// the size of the last plan, before the failed node was excluded.
#[derive(Debug, Default)]
pub(crate) struct HealthFailover {
    pub(crate) count: u32,
    pub(crate) excluded: Option<ConnectionNodeRef>,
    pub(crate) reconnect_pending: bool,
    pub(crate) candidates: usize,
}

impl HealthFailover {
    pub(crate) fn begin(&mut self, node: Option<ConnectionNodeRef>) {
        self.excluded = node;
        self.count += 1;
        self.reconnect_pending = true;
    }

    pub(crate) fn cancel(&mut self) {
        self.count = 0;
        self.excluded = None;
        self.reconnect_pending = false;
    }

    pub(crate) fn note_health(&mut self, health: &Health) {
        if matches!(health, Health::Healthy) {
            self.cancel();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failover_budget_survives_readiness_and_resets_on_health() {
        let mut failover = HealthFailover::default();
        failover.begin(None);
        failover.begin(None);
        assert_eq!(failover.count, 2);
        failover.note_health(&Health::Unhealthy("x".into()));
        assert_eq!(failover.count, 2);
        failover.note_health(&Health::Healthy);
        assert_eq!(failover.count, 0);
    }
}
