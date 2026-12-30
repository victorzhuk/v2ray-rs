use super::*;
use uuid::Uuid;
use v2ray_rs_protocol::{Event, GeodataStatus, HealthView, RecoveryState, ShutdownReason};

/// UI-local health view. Protocol health events carry `healthy` + `detail`;
/// this keeps the variant shape the frontends render.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Health {
    Healthy,
    Unhealthy(String),
}

impl From<HealthView> for Health {
    fn from(view: HealthView) -> Self {
        if view.healthy {
            Self::Healthy
        } else {
            Self::Unhealthy(view.detail.unwrap_or_default())
        }
    }
}

/// Everything the UI needs to hear from the daemon session / workspace stream.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum SessionEvent {
    State(u64, ProcessState, Option<ConnectionMetadata>),
    Toast(String),
    Health(u64, Health),
    DnsHealth(u64, bool),
    TunGrantRequired(u64),
    CleanupPending(u64, String),
    CleanupRecoveryRequired(u64, String),
    EngineDegraded {
        generation: u64,
        detail: String,
    },
    NodePins(u64, Vec<HostOverride>),
    OfferSubscriptionRefresh {
        subscription_id: Uuid,
        message: String,
    },
}

/// Protocol events either map into a session event or are handled by the
/// desktop bridge projection directly.
#[derive(Debug, Clone)]
pub(crate) enum DaemonEvent {
    Session(SessionEvent),
    Recovery(RecoveryState),
    Geodata(GeodataStatus),
    Shutdown(ShutdownReason),
    Snapshot,
    Ignored,
}

pub(crate) fn map_daemon_event(event: Event) -> DaemonEvent {
    match event {
        Event::SessionState {
            generation,
            state,
            metadata,
        } => DaemonEvent::Session(SessionEvent::State(generation, state, metadata)),
        Event::Health {
            generation,
            healthy,
            detail,
        } => {
            let health = if healthy {
                Health::Healthy
            } else {
                Health::Unhealthy(detail.unwrap_or_default())
            };
            DaemonEvent::Session(SessionEvent::Health(generation, health))
        }
        Event::DnsHealth { generation, ok } => {
            DaemonEvent::Session(SessionEvent::DnsHealth(generation, !ok))
        }
        Event::TunGrantRequired { generation } => {
            DaemonEvent::Session(SessionEvent::TunGrantRequired(generation))
        }
        Event::CleanupPending { generation, detail } => {
            DaemonEvent::Session(SessionEvent::CleanupPending(generation, detail))
        }
        Event::CleanupRecoveryRequired { generation, detail } => {
            DaemonEvent::Session(SessionEvent::CleanupRecoveryRequired(generation, detail))
        }
        Event::EngineDegraded { generation, detail } => {
            DaemonEvent::Session(SessionEvent::EngineDegraded { generation, detail })
        }
        Event::NodePins { generation, pins } => {
            DaemonEvent::Session(SessionEvent::NodePins(generation, pins))
        }
        Event::Advisory {
            message,
            subscription_id: None,
        } => DaemonEvent::Session(SessionEvent::Toast(message)),
        Event::Advisory {
            message,
            subscription_id: Some(id),
        } => match Uuid::parse_str(&id) {
            Ok(subscription_id) => DaemonEvent::Session(SessionEvent::OfferSubscriptionRefresh {
                subscription_id,
                message,
            }),
            Err(error) => {
                log::warn!("ignoring subscription advisory with invalid id {id:?}: {error}");
                DaemonEvent::Ignored
            }
        },
        Event::SnapshotPart { .. } | Event::SnapshotCommit { .. } => DaemonEvent::Snapshot,
        Event::Recovery { state } => DaemonEvent::Recovery(state),
        Event::Geodata { status } => DaemonEvent::Geodata(status),
        Event::Shutdown { reason } => DaemonEvent::Shutdown(reason),
    }
}

#[cfg(test)]
pub(crate) fn map_session_event(event: Event) -> Option<SessionEvent> {
    match map_daemon_event(event) {
        DaemonEvent::Session(event) => Some(event),
        _ => None,
    }
}

/// Returns `(shows_disconnect, sensitive)`. `Starting` offers Disconnect so a
/// slow connect can be cancelled; `Stopping` has nothing left to cancel.
pub(crate) fn connect_toggle(state: &ProcessState) -> (bool, bool) {
    match state {
        ProcessState::Stopped | ProcessState::Error { .. } => (false, true),
        ProcessState::Starting | ProcessState::Running => (true, true),
        ProcessState::Stopping => (true, false),
    }
}

/// While a failed cleanup holds the daemon session, neither manual connects
/// nor automatic retries may start: the recovery action owns it.
pub(crate) fn cleanup_blocks_new_session(cleanup_pending: bool) -> bool {
    cleanup_pending
}

/// While a failed cleanup owns the UI, its error text is the banner's
/// message: a matching `apply_state` toast would repeat it. Any other error
/// still toasts.
pub(crate) fn cleanup_error_toast_suppressed(
    cleanup_pending: bool,
    cleanup_message: Option<&str>,
    error: &str,
) -> bool {
    cleanup_pending && cleanup_message == Some(error)
}

/// Log and state messages carry the generation of the connection that
/// produced them; only the app's current one is live.
pub(crate) fn is_current_generation(message: u64, current: u64) -> bool {
    message == current
}

/// One degraded-DPI notice per generation, only while that generation is the
/// live connection and its session is actually `Running`: a superseded
/// session's report, a repeated report, and a queued notice arriving during
/// teardown or after Disconnect all stay silent.
pub(crate) fn engine_degraded_notice_fires(
    seen: Option<u64>,
    message: u64,
    current: u64,
    state: &ProcessState,
) -> bool {
    is_current_generation(message, current)
        && seen != Some(message)
        && matches!(state, ProcessState::Running)
}

/// Keeps the addresses the current connection pinned, replacing whatever an
/// earlier session pinned for the same hostnames.
pub(crate) fn apply_node_pins(
    store: &mut Vec<HostOverride>,
    message_generation: u64,
    current_generation: u64,
    pins: Vec<HostOverride>,
) {
    if !is_current_generation(message_generation, current_generation) {
        return;
    }
    store.retain(|kept| !pins.iter().any(|pin| pin.domain == kept.domain));
    store.extend(pins);
}

/// Only a backend that became ready counts as a success; `Starting` and
/// `Stopping` relays carry metadata for display alone.
pub(crate) fn records_last_success(
    state: &ProcessState,
    connection: Option<&ConnectionMetadata>,
) -> bool {
    matches!(state, ProcessState::Running) && connection.is_some()
}

/// A session that reached `Running` records which node last served traffic,
/// seeding the `LastSuccessful` auto-resolve strategy.
pub(crate) fn last_success_settings(
    current: &AppSettings,
    meta: &ConnectionMetadata,
) -> AppSettings {
    let mut settings = current.clone();
    settings.last_success = Some(LastSuccessMetadata {
        node_ref: meta.node_ref,
        connected_at: meta.connected_since,
    });
    settings
}

pub(crate) fn should_announce(prev: Option<&Health>, next: &Health) -> bool {
    matches!(next, Health::Unhealthy(_)) && !matches!(prev, Some(Health::Unhealthy(_)))
}

#[cfg(feature = "gtk-ui")]
pub(crate) fn active_nodes_available(
    subscriptions: &[Subscription],
    manual_nodes: &[ManualNode],
) -> bool {
    subscriptions
        .iter()
        .any(|subscription| subscription.has_enabled_nodes())
        || manual_nodes.iter().any(|node| node.enabled)
}

/// A quit signal arriving while a flush is still pending exits at once, so a
/// wedged daemon cannot make the GUI unkillable. UI quits keep waiting.
pub(crate) fn force_exit(pending_exit: bool, signal: bool) -> bool {
    pending_exit && signal
}

/// The extra affordance an Error toast can carry.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ToastAction {
    GrantTun,
}

/// The Error toast grows a "Grant TUN privileges" button only when the
/// failed connection is the one whose TUN capability grant was armed.
pub(crate) fn error_toast_action(
    generation: u64,
    grant_generation: Option<u64>,
) -> Option<ToastAction> {
    (grant_generation == Some(generation)).then_some(ToastAction::GrantTun)
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_protocol::RecoveryKind;

    #[test]
    fn daemon_events_map_to_session_events() {
        let generation = 7;
        let metadata = ConnectionMetadata {
            node_ref: ConnectionNodeRef::Manual {
                node_id: Uuid::nil(),
            },
            source: "manual".into(),
            source_id: Uuid::nil().to_string(),
            node_name: "Test".into(),
            node_address: "127.0.0.1".into(),
            node_port: 443,
            backend: v2ray_rs_core::models::BackendType::Xray,
            strategy: v2ray_rs_core::models::AutoResolveStrategy::ListOrder,
            latency_ms: None,
            connected_since: chrono::DateTime::UNIX_EPOCH,
        };
        let mapped = map_session_event(Event::SessionState {
            generation,
            state: ProcessState::Running,
            metadata: Some(metadata.clone()),
        });
        assert!(matches!(
            mapped,
            Some(SessionEvent::State(7, ProcessState::Running, Some(meta))) if meta == metadata
        ));

        assert_eq!(
            map_session_event(Event::Health {
                generation,
                healthy: false,
                detail: Some("timeout".into()),
            }),
            Some(SessionEvent::Health(
                generation,
                Health::Unhealthy("timeout".into())
            ))
        );
        assert_eq!(
            map_session_event(Event::DnsHealth {
                generation,
                ok: false,
            }),
            Some(SessionEvent::DnsHealth(generation, true))
        );
        assert_eq!(
            map_session_event(Event::Advisory {
                message: "updated".into(),
                subscription_id: None,
            }),
            Some(SessionEvent::Toast("updated".into()))
        );
        let id = Uuid::from_u128(42);
        assert_eq!(
            map_session_event(Event::Advisory {
                message: "refresh".into(),
                subscription_id: Some(id.to_string()),
            }),
            Some(SessionEvent::OfferSubscriptionRefresh {
                subscription_id: id,
                message: "refresh".into(),
            })
        );
        assert!(
            map_session_event(Event::Advisory {
                message: "bad".into(),
                subscription_id: Some("not-a-uuid".into()),
            })
            .is_none()
        );
    }

    #[test]
    fn snapshot_recovery_and_geodata_stay_out_of_session_events() {
        assert!(matches!(
            map_daemon_event(Event::Recovery {
                state: RecoveryState::Pending {
                    kind: RecoveryKind::Tun,
                    detail: "helper failed".into(),
                    operator_action: "retry".into(),
                },
            }),
            DaemonEvent::Recovery(RecoveryState::Pending {
                kind: RecoveryKind::Tun,
                detail,
                ..
            }) if detail == "helper failed"
        ));
        assert!(map_session_event(Event::SnapshotCommit { revision: 4 }).is_none());
    }

    #[test]
    fn stale_generation_helpers_reject_superseded_events() {
        assert!(!is_current_generation(2, 3));
        assert!(is_current_generation(3, 3));
        assert!(!engine_degraded_notice_fires(
            None,
            2,
            3,
            &ProcessState::Running
        ));
        assert!(engine_degraded_notice_fires(
            None,
            3,
            3,
            &ProcessState::Running
        ));
    }
}
