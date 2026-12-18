//! Dev-profile-only deterministic workload feeder for Linux renderer qualification.
//!
//! Active only when `profile == AppProfile::Development` and
//! `V2RAY_RS_QUAL_WORKLOAD=1`. Emits 2 log lines and 1 keyed node probe update
//! every 9.8 ms (~204 log lines/s and ~102 keyed probe updates/s), matching the
//! qualification design workload without touching production profiles.

#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use tokio::time::MissedTickBehavior;
use uuid::Uuid;
use v2ray_rs_core::models::Subscription;
use v2ray_rs_core::profile::AppProfile;

pub(crate) const WORKLOAD_ENV: &str = "V2RAY_RS_QUAL_WORKLOAD";
pub(crate) const STATS_ENV: &str = "V2RAY_RS_QUAL_STATS";
const TICK_INTERVAL: Duration = Duration::from_micros(9_600);
const SEED: usize = 42;
const STRIDE: usize = 137;
const MAX_IN_FLIGHT: usize = 64;
const FLUSH_EVERY_PROBES: u64 = 10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorkloadTick {
    pub(crate) sub_id: Uuid,
    pub(crate) node_id: Uuid,
    pub(crate) latency_ms: u64,
    pub(crate) lines: [String; 2],
}

#[derive(Debug)]
pub(crate) struct WorkloadStats {
    started: Instant,
    log_lines: AtomicU64,
    probe_updates: AtomicU64,
    in_flight: AtomicUsize,
    stats_path: Option<PathBuf>,
}

impl WorkloadStats {
    pub(crate) fn from_env() -> Arc<Self> {
        let stats_path = std::env::var_os(STATS_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let stats = Arc::new(Self {
            started: Instant::now(),
            log_lines: AtomicU64::new(0),
            probe_updates: AtomicU64::new(0),
            in_flight: AtomicUsize::new(0),
            stats_path,
        });
        stats.flush_snapshot();
        stats
    }

    pub(crate) fn try_reserve_slot(&self) -> bool {
        let prev = self.in_flight.fetch_add(1, Ordering::AcqRel);
        if prev < MAX_IN_FLIGHT {
            true
        } else {
            self.in_flight.fetch_sub(1, Ordering::AcqRel);
            false
        }
    }

    pub(crate) fn release_slot(&self) {
        let mut current = self.in_flight.load(Ordering::Acquire);
        while current > 0 {
            match self.in_flight.compare_exchange_weak(
                current,
                current - 1,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => break,
                Err(next) => current = next,
            }
        }
    }

    pub(crate) fn record_logs(&self, count: u64) {
        self.log_lines.fetch_add(count, Ordering::Relaxed);
    }

    pub(crate) fn record_probes(&self, count: u64) {
        let total = self.probe_updates.fetch_add(count, Ordering::Relaxed) + count;
        if total.is_multiple_of(FLUSH_EVERY_PROBES) {
            self.flush_snapshot();
        }
    }

    pub(crate) fn flush_snapshot(&self) {
        let Some(path) = &self.stats_path else {
            return;
        };
        let logs = self.log_lines.load(Ordering::Relaxed);
        let probes = self.probe_updates.load(Ordering::Relaxed);
        let elapsed = self.started.elapsed().as_secs_f64();
        let logs_rate = if elapsed > 0.0 {
            logs as f64 / elapsed
        } else {
            0.0
        };
        let probes_rate = if elapsed > 0.0 {
            probes as f64 / elapsed
        } else {
            0.0
        };
        let body = format!(
            "{{\n  \"log_lines\": {logs},\n  \"probe_updates\": {probes},\n  \"elapsed_s\": {elapsed:.6},\n  \"log_lines_per_s\": {logs_rate:.3},\n  \"probe_updates_per_s\": {probes_rate:.3}\n}}\n"
        );
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, body).is_ok() {
            let _ = std::fs::rename(&tmp, path);
        }
    }
}

pub(crate) fn is_enabled(profile: &AppProfile) -> bool {
    is_enabled_with(profile, std::env::var(WORKLOAD_ENV).ok().as_deref())
}

fn is_enabled_with(profile: &AppProfile, flag: Option<&str>) -> bool {
    matches!(profile, AppProfile::Development) && flag == Some("1")
}

pub(crate) fn collect_keys(subscriptions: &[Subscription]) -> Vec<(Uuid, Uuid)> {
    subscriptions
        .iter()
        .flat_map(|sub| sub.nodes.iter().map(move |node| (sub.id, node.id)))
        .collect()
}

pub(crate) fn tick_for(step: usize, keys: &[(Uuid, Uuid)]) -> WorkloadTick {
    let (sub_id, node_id) = keys[(step * STRIDE + SEED) % keys.len()];
    let latency_ms = ((SEED + step * 31) % 500 + 1) as u64;
    let lines = [
        format!("qual-line-{}", step * 2),
        format!("qual-line-{}", step * 2 + 1),
    ];
    WorkloadTick {
        sub_id,
        node_id,
        latency_ms,
        lines,
    }
}

pub(crate) fn spawn(
    rt: &tokio::runtime::Handle,
    keys: Vec<(Uuid, Uuid)>,
    stats: Arc<WorkloadStats>,
    mut emit: impl FnMut(WorkloadTick, Arc<WorkloadStats>) -> bool + Send + 'static,
) {
    if keys.is_empty() {
        log::warn!("qualification workload skipped: subscription fixture has no nodes");
        return;
    }
    log::info!(
        "qualification workload enabled: {} keyed nodes, 2 log lines + 1 probe every {}us",
        keys.len(),
        TICK_INTERVAL.as_micros()
    );
    rt.spawn(async move {
        let mut interval = tokio::time::interval(TICK_INTERVAL);
        interval.set_missed_tick_behavior(MissedTickBehavior::Burst);
        let mut step: usize = 0;
        loop {
            interval.tick().await;
            if !stats.try_reserve_slot() {
                continue;
            }
            let tick = tick_for(step, &keys);
            step = step.wrapping_add(1);
            if !emit(tick, Arc::clone(&stats)) {
                stats.release_slot();
                stats.flush_snapshot();
                break;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workload_only_enables_for_development_profile_with_flag() {
        assert!(is_enabled_with(&AppProfile::Development, Some("1")));
        assert!(!is_enabled_with(&AppProfile::Development, Some("0")));
        assert!(!is_enabled_with(&AppProfile::Development, None));
        assert!(!is_enabled_with(&AppProfile::Production, Some("1")));
        assert!(!is_enabled_with(&AppProfile::Test, Some("1")));
        assert!(!is_enabled_with(
            &AppProfile::Custom("staging".into()),
            Some("1")
        ));
    }

    #[test]
    fn tick_sequence_is_deterministic_and_bounded() {
        let keys: Vec<(Uuid, Uuid)> = (0..10_000)
            .map(|i| {
                (
                    Uuid::from_u128((i / 100 + 1) as u128),
                    Uuid::from_u128((i + 1) as u128),
                )
            })
            .collect();
        let t0 = tick_for(0, &keys);
        assert_eq!(t0, tick_for(0, &keys));
        assert_eq!(t0.lines, ["qual-line-0", "qual-line-1"]);
        assert_eq!(t0.latency_ms, 43);
        let t5999 = tick_for(5999, &keys);
        assert_eq!(t5999.lines, ["qual-line-11998", "qual-line-11999"]);
        assert!((1..=500).contains(&t5999.latency_ms));
    }
}
