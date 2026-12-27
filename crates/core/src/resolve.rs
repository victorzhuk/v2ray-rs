use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use rand::seq::SliceRandom;
use serde::{Deserialize, Serialize};

use crate::models::{
    AutoResolveStrategy, ConnectionNodeRef, EgressSample, LastSuccessMetadata, LatencySample,
    ManualNode, ProxyNode, RoutingRule, RuleAction, Subscription, VerdictRecord,
};

/// Resolves the nodes named by rules' `via_node`, in first-appearance order
/// among enabled rules, and clears every reference that no longer resolves so
/// those rules fall back to the connected node.
///
/// The returned nodes go after the connected one in the slice handed to the
/// config generator; that is the ordering the generator reconstructs to map a
/// rule back to its outbound. Pruning here is what keeps the two sides agreeing
/// when a node has been deleted or disabled since the rule was written.
pub fn resolve_via_nodes(
    rules: &mut [RoutingRule],
    subscriptions: &[Subscription],
    manual_nodes: &[ManualNode],
) -> Vec<ProxyNode> {
    let mut resolved = HashSet::new();
    let mut nodes = Vec::new();

    if rules
        .iter()
        .any(|r| r.enabled && r.action == RuleAction::Proxy && r.via_node.is_some())
    {
        let mut nodes_by_ref: HashMap<ConnectionNodeRef, Option<&ProxyNode>> = HashMap::new();
        let mut seen_subscriptions = HashSet::new();
        for sub in subscriptions {
            if !seen_subscriptions.insert(sub.id) {
                continue;
            }
            for node in &sub.nodes {
                let candidate = (sub.enabled && node.enabled).then_some(&node.node);
                nodes_by_ref
                    .entry(ConnectionNodeRef::Subscription {
                        subscription_id: sub.id,
                        node_id: node.id,
                    })
                    .or_insert(candidate);
            }
        }
        for manual in manual_nodes {
            let candidate = manual.enabled.then_some(&manual.node);
            nodes_by_ref
                .entry(ConnectionNodeRef::Manual { node_id: manual.id })
                .or_insert(candidate);
        }

        for rule in rules
            .iter()
            .filter(|r| r.enabled && r.action == RuleAction::Proxy)
        {
            let Some(node_ref) = rule.via_node else {
                continue;
            };
            if resolved.contains(&node_ref) {
                continue;
            }
            if let Some(Some(node)) = nodes_by_ref.get(&node_ref) {
                resolved.insert(node_ref);
                nodes.push((*node).clone());
            }
        }
    }

    for rule in rules.iter_mut() {
        if let Some(node_ref) = rule.via_node
            && (!rule.enabled || rule.action != RuleAction::Proxy || !resolved.contains(&node_ref))
        {
            rule.via_node = None;
        }
    }

    nodes
}

#[derive(Debug, Clone)]
pub struct ConnectionCandidate {
    pub node_ref: ConnectionNodeRef,
    pub source_name: String,
    pub node: ProxyNode,
    pub latency_ms: Option<u64>,
    pub real_delay_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LatencyEntryWire {
    node_ref: ConnectionNodeRef,
    sample: LatencySample,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct LatencySnapshotWire {
    samples: Vec<LatencyEntryWire>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LatencySnapshot {
    samples: HashMap<ConnectionNodeRef, LatencySample>,
}

impl Serialize for LatencySnapshot {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let entries: Vec<LatencyEntryWire> = self
            .samples
            .iter()
            .map(|(node_ref, sample)| LatencyEntryWire {
                node_ref: *node_ref,
                sample: sample.clone(),
            })
            .collect();
        let wire = LatencySnapshotWire { samples: entries };
        wire.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for LatencySnapshot {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let wire = LatencySnapshotWire::deserialize(deserializer)?;
        let samples = wire
            .samples
            .into_iter()
            .map(|entry| (entry.node_ref, entry.sample))
            .collect();
        Ok(LatencySnapshot { samples })
    }
}

impl LatencySnapshot {
    pub fn new() -> Self {
        Self {
            samples: HashMap::new(),
        }
    }

    pub fn get(&self, node_ref: ConnectionNodeRef) -> Option<&LatencySample> {
        self.samples.get(&node_ref)
    }

    /// Every node reference with a recorded sample.
    pub fn keys(&self) -> impl Iterator<Item = ConnectionNodeRef> + '_ {
        self.samples.keys().copied()
    }

    pub fn upsert(
        &mut self,
        node_ref: ConnectionNodeRef,
        latency_ms: u64,
        measured_at: DateTime<Utc>,
    ) {
        let entry = self
            .samples
            .entry(node_ref)
            .or_insert_with(|| LatencySample {
                latency_ms: None,
                measured_at,
                real_delay_ms: None,
                egress: None,
                verdicts: HashMap::new(),
            });
        entry.latency_ms = Some(latency_ms);
        entry.measured_at = measured_at;
    }

    pub fn upsert_real_delay(
        &mut self,
        node_ref: ConnectionNodeRef,
        real_delay_ms: u64,
        measured_at: DateTime<Utc>,
    ) {
        let entry = self
            .samples
            .entry(node_ref)
            .or_insert_with(|| LatencySample {
                latency_ms: None,
                measured_at,
                real_delay_ms: None,
                egress: None,
                verdicts: HashMap::new(),
            });
        entry.real_delay_ms = Some(real_delay_ms);
        entry.measured_at = measured_at;
    }

    /// Records a successful egress detection for `node_ref`. A failed egress
    /// fetch is simply not recorded, so the previous sample survives.
    pub fn upsert_egress(
        &mut self,
        node_ref: ConnectionNodeRef,
        address: String,
        location: String,
        checked_at: DateTime<Utc>,
    ) {
        let entry = self
            .samples
            .entry(node_ref)
            .or_insert_with(|| LatencySample {
                latency_ms: None,
                measured_at: checked_at,
                real_delay_ms: None,
                egress: None,
                verdicts: HashMap::new(),
            });
        entry.egress = Some(EgressSample {
            address,
            location,
            checked_at,
        });
    }

    /// Replaces the availability verdicts recorded for `node_ref` with the
    /// results of the latest probe pass, keeping each verdict's checked-at
    /// time.
    pub fn upsert_verdicts(
        &mut self,
        node_ref: ConnectionNodeRef,
        verdicts: HashMap<String, VerdictRecord>,
        checked_at: DateTime<Utc>,
    ) {
        let entry = self
            .samples
            .entry(node_ref)
            .or_insert_with(|| LatencySample {
                latency_ms: None,
                measured_at: checked_at,
                real_delay_ms: None,
                egress: None,
                verdicts: HashMap::new(),
            });
        entry.verdicts = verdicts;
    }

    /// Drops samples whose node is no longer among `valid`, keeping the snapshot
    /// from growing without bound as subscriptions and manual nodes churn.
    pub fn retain_known(&mut self, valid: &std::collections::HashSet<ConnectionNodeRef>) {
        self.samples.retain(|node_ref, _| valid.contains(node_ref));
    }

    /// Drops the sample recorded for `node_ref`, if any.
    pub fn remove(&mut self, node_ref: ConnectionNodeRef) {
        self.samples.remove(&node_ref);
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    pub fn len(&self) -> usize {
        self.samples.len()
    }
}

impl Default for LatencySnapshot {
    fn default() -> Self {
        Self::new()
    }
}

/// Every node reference that currently exists, enabled or not — the set the
/// latency snapshot is pruned against so it can't grow without bound as
/// subscriptions and manual nodes are added and removed.
pub fn all_node_refs(
    subscriptions: &[Subscription],
    manual_nodes: &[ManualNode],
) -> std::collections::HashSet<ConnectionNodeRef> {
    let mut set = std::collections::HashSet::new();
    for sub in subscriptions {
        for node in &sub.nodes {
            set.insert(ConnectionNodeRef::Subscription {
                subscription_id: sub.id,
                node_id: node.id,
            });
        }
    }
    for manual in manual_nodes {
        set.insert(ConnectionNodeRef::Manual { node_id: manual.id });
    }
    set
}

/// Resolve one user-chosen node to a single candidate, or `None` if the node
/// is missing or disabled. Mirrors `ConnectionPlanner::plan` construction and
/// enabled filtering so direct connects behave like ordinary connects.
pub fn resolve_candidate(
    node_ref: ConnectionNodeRef,
    subscriptions: &[Subscription],
    manual_nodes: &[ManualNode],
    latency_snapshot: &LatencySnapshot,
) -> Option<ConnectionCandidate> {
    match node_ref {
        ConnectionNodeRef::Subscription {
            subscription_id,
            node_id,
        } => {
            let sub = subscriptions.iter().find(|s| s.id == subscription_id)?;
            if !sub.enabled {
                return None;
            }
            let node = sub.nodes.iter().find(|n| n.id == node_id)?;
            if !node.enabled {
                return None;
            }
            let sample = latency_snapshot.get(node_ref);
            let latency_ms = sample
                .and_then(|sample| sample.latency_ms)
                .or(node.last_latency_ms);
            let real_delay_ms = sample
                .and_then(|sample| sample.real_delay_ms)
                .or(node.last_real_delay_ms);
            Some(ConnectionCandidate {
                node_ref,
                source_name: sub.name.clone(),
                node: node.node.clone(),
                latency_ms,
                real_delay_ms,
            })
        }
        ConnectionNodeRef::Manual { node_id } => {
            let manual = manual_nodes.iter().find(|n| n.id == node_id)?;
            if !manual.enabled {
                return None;
            }
            let sample = latency_snapshot.get(node_ref);
            let latency_ms = sample.and_then(|sample| sample.latency_ms);
            let real_delay_ms = sample.and_then(|sample| sample.real_delay_ms);
            Some(ConnectionCandidate {
                node_ref,
                source_name: "Manual".to_string(),
                node: manual.node.clone(),
                latency_ms,
                real_delay_ms,
            })
        }
    }
}

struct CandidateRef<'a> {
    node_ref: ConnectionNodeRef,
    source_name: &'a str,
    node: &'a ProxyNode,
    latency_ms: Option<u64>,
    real_delay_ms: Option<u64>,
}

impl CandidateRef<'_> {
    fn into_candidate(self) -> ConnectionCandidate {
        ConnectionCandidate {
            node_ref: self.node_ref,
            source_name: self.source_name.to_string(),
            node: self.node.clone(),
            latency_ms: self.latency_ms,
            real_delay_ms: self.real_delay_ms,
        }
    }
}

pub struct ConnectionPlanner {
    strategy: AutoResolveStrategy,
    last_success: Option<LastSuccessMetadata>,
    latency_snapshot: LatencySnapshot,
    use_real_delay_for_lowest_latency: bool,
}

impl ConnectionPlanner {
    pub fn new(
        strategy: AutoResolveStrategy,
        last_success: Option<LastSuccessMetadata>,
        latency_snapshot: LatencySnapshot,
    ) -> Self {
        Self {
            strategy,
            last_success,
            latency_snapshot,
            use_real_delay_for_lowest_latency: false,
        }
    }

    /// Enables ranking the Lowest Latency strategy by Real Delay samples when
    /// available, falling back to TCP samples otherwise.
    #[must_use]
    pub fn with_real_delay_for_lowest_latency(mut self, enabled: bool) -> Self {
        self.use_real_delay_for_lowest_latency = enabled;
        self
    }

    pub fn plan(
        &self,
        subscriptions: &[Subscription],
        manual_nodes: &[ManualNode],
    ) -> Vec<ConnectionCandidate> {
        let mut candidates = Vec::new();

        for sub in subscriptions.iter().filter(|s| s.enabled) {
            for node in &sub.nodes {
                if !node.enabled {
                    continue;
                }
                let node_ref = ConnectionNodeRef::Subscription {
                    subscription_id: sub.id,
                    node_id: node.id,
                };
                let sample = self.latency_snapshot.get(node_ref);
                let latency_ms = sample
                    .and_then(|sample| sample.latency_ms)
                    .or(node.last_latency_ms);
                let real_delay_ms = sample
                    .and_then(|sample| sample.real_delay_ms)
                    .or(node.last_real_delay_ms);
                candidates.push(ConnectionCandidate {
                    node_ref,
                    source_name: sub.name.clone(),
                    node: node.node.clone(),
                    latency_ms,
                    real_delay_ms,
                });
            }
        }

        for manual in manual_nodes.iter().filter(|n| n.enabled) {
            let node_ref = ConnectionNodeRef::Manual { node_id: manual.id };
            let sample = self.latency_snapshot.get(node_ref);
            let latency_ms = sample.and_then(|sample| sample.latency_ms);
            let real_delay_ms = sample.and_then(|sample| sample.real_delay_ms);
            candidates.push(ConnectionCandidate {
                node_ref,
                source_name: "Manual".to_string(),
                node: manual.node.clone(),
                latency_ms,
                real_delay_ms,
            });
        }

        match self.strategy {
            AutoResolveStrategy::ListOrder => candidates,
            AutoResolveStrategy::LowestLatency => {
                if self.use_real_delay_for_lowest_latency {
                    // Nodes with a Real Delay sample first (ascending), then
                    // nodes with only a TCP sample (ascending), then unknown.
                    candidates.sort_by_key(|c| match (c.real_delay_ms, c.latency_ms) {
                        (Some(real), _) => (0u8, real),
                        (None, Some(tcp)) => (1u8, tcp),
                        (None, None) => (2u8, u64::MAX),
                    });
                } else {
                    candidates.sort_by_key(|c| c.latency_ms.unwrap_or(u64::MAX));
                }
                candidates
            }
            AutoResolveStrategy::Random => {
                candidates.shuffle(&mut rand::rng());
                candidates
            }
            AutoResolveStrategy::LastSuccessful => {
                if let Some(last) = &self.last_success {
                    let mut prioritized = Vec::new();
                    let mut rest = Vec::new();
                    for candidate in candidates {
                        if candidate.node_ref == last.node_ref {
                            prioritized.push(candidate);
                        } else {
                            rest.push(candidate);
                        }
                    }
                    prioritized.extend(rest);
                    prioritized
                } else {
                    candidates
                }
            }
        }
    }

    fn candidate_refs<'a>(
        &'a self,
        subscriptions: &'a [Subscription],
        manual_nodes: &'a [ManualNode],
    ) -> impl Iterator<Item = CandidateRef<'a>> + 'a {
        let subs = subscriptions
            .iter()
            .filter(|s| s.enabled)
            .flat_map(move |sub| {
                sub.nodes.iter().filter(|n| n.enabled).map(move |node| {
                    let node_ref = ConnectionNodeRef::Subscription {
                        subscription_id: sub.id,
                        node_id: node.id,
                    };
                    let sample = self.latency_snapshot.get(node_ref);
                    CandidateRef {
                        node_ref,
                        source_name: sub.name.as_str(),
                        node: &node.node,
                        latency_ms: sample
                            .and_then(|sample| sample.latency_ms)
                            .or(node.last_latency_ms),
                        real_delay_ms: sample
                            .and_then(|sample| sample.real_delay_ms)
                            .or(node.last_real_delay_ms),
                    }
                })
            });
        let manuals = manual_nodes
            .iter()
            .filter(|n| n.enabled)
            .map(move |manual| {
                let node_ref = ConnectionNodeRef::Manual { node_id: manual.id };
                let sample = self.latency_snapshot.get(node_ref);
                CandidateRef {
                    node_ref,
                    source_name: "Manual",
                    node: &manual.node,
                    latency_ms: sample.and_then(|sample| sample.latency_ms),
                    real_delay_ms: sample.and_then(|sample| sample.real_delay_ms),
                }
            });
        subs.chain(manuals)
    }

    pub fn preview_candidate(
        &self,
        subscriptions: &[Subscription],
        manual_nodes: &[ManualNode],
    ) -> Option<ConnectionCandidate> {
        match self.strategy {
            AutoResolveStrategy::ListOrder => self
                .candidate_refs(subscriptions, manual_nodes)
                .next()
                .map(CandidateRef::into_candidate),
            AutoResolveStrategy::LowestLatency => {
                let candidates = self.candidate_refs(subscriptions, manual_nodes);
                let best = if self.use_real_delay_for_lowest_latency {
                    candidates.min_by_key(|c| match (c.real_delay_ms, c.latency_ms) {
                        (Some(real), _) => (0u8, real),
                        (None, Some(tcp)) => (1u8, tcp),
                        (None, None) => (2u8, u64::MAX),
                    })
                } else {
                    candidates.min_by_key(|c| c.latency_ms.unwrap_or(u64::MAX))
                };
                best.map(CandidateRef::into_candidate)
            }
            AutoResolveStrategy::Random => {
                let candidates: Vec<_> = self.candidate_refs(subscriptions, manual_nodes).collect();
                if candidates.is_empty() {
                    return None;
                }
                let index = rand::Rng::random_range(&mut rand::rng(), 0..candidates.len());
                candidates
                    .into_iter()
                    .nth(index)
                    .map(CandidateRef::into_candidate)
            }
            AutoResolveStrategy::LastSuccessful => {
                let target = self.last_success.as_ref().map(|last| last.node_ref);
                let mut first = None;
                for candidate in self.candidate_refs(subscriptions, manual_nodes) {
                    if Some(candidate.node_ref) == target {
                        return Some(candidate.into_candidate());
                    }
                    if first.is_none() {
                        first = Some(candidate);
                    }
                }
                first.map(CandidateRef::into_candidate)
            }
        }
    }

    pub fn runtime_candidate(
        &self,
        subscriptions: &[Subscription],
        manual_nodes: &[ManualNode],
    ) -> Option<ConnectionCandidate> {
        match self.strategy {
            // Keep disconnected config regeneration deterministic.
            AutoResolveStrategy::Random => ConnectionPlanner::new(
                AutoResolveStrategy::ListOrder,
                self.last_success.clone(),
                self.latency_snapshot.clone(),
            )
            .plan(subscriptions, manual_nodes)
            .into_iter()
            .next(),
            _ => self.plan(subscriptions, manual_nodes).into_iter().next(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo_probe::AvailabilityVerdict;
    use crate::models::{ProxyNode, Subscription, SubscriptionNode, VlessConfig};
    use chrono::Utc;

    fn subscription_with_nodes(
        name: &str,
        nodes: Vec<(ProxyNode, bool, Option<u64>)>,
    ) -> Subscription {
        let mut sub = Subscription::new_from_url(name, "https://example.com");
        sub.nodes = nodes
            .into_iter()
            .map(|(node, enabled, latency)| {
                let mut subscription_node = SubscriptionNode::new(node);
                subscription_node.enabled = enabled;
                subscription_node.last_latency_ms = latency;
                subscription_node
            })
            .collect();
        sub
    }

    fn vless_node(addr: &str, remark: &str) -> ProxyNode {
        ProxyNode::Vless(VlessConfig {
            address: addr.into(),
            port: 443,
            uuid: "test-uuid".into(),
            encryption: None,
            flow: None,
            transport: crate::models::TransportSettings::Tcp,
            tls: None,
            remark: Some(remark.into()),
        })
    }

    #[test]
    fn plan_list_order_preserves_subscription_order() {
        let sub1 =
            subscription_with_nodes("Alpha", vec![(vless_node("a.com", "A"), true, Some(50))]);
        let sub2 =
            subscription_with_nodes("Beta", vec![(vless_node("b.com", "B"), true, Some(10))]);
        let planner = ConnectionPlanner::new(
            AutoResolveStrategy::ListOrder,
            None,
            LatencySnapshot::default(),
        );

        let planned = planner.plan(&[sub1.clone(), sub2.clone()], &[]);

        assert_eq!(planned.len(), 2);
        assert_eq!(planned[0].source_name, "Alpha");
        assert_eq!(planned[1].source_name, "Beta");
    }

    #[test]
    fn plan_lowest_latency_orders_known_first() {
        let sub = subscription_with_nodes(
            "Alpha",
            vec![
                (vless_node("a.com", "A"), true, Some(120)),
                (vless_node("b.com", "B"), true, None),
                (vless_node("c.com", "C"), true, Some(40)),
            ],
        );
        let planner = ConnectionPlanner::new(
            AutoResolveStrategy::LowestLatency,
            None,
            LatencySnapshot::default(),
        );

        let planned = planner.plan(std::slice::from_ref(&sub), &[]);

        assert_eq!(planned[0].node.address(), "c.com");
        assert_eq!(planned[1].node.address(), "a.com");
        assert_eq!(planned[2].node.address(), "b.com");
    }

    #[test]
    fn plan_last_successful_prioritizes_match() {
        let sub = subscription_with_nodes(
            "Alpha",
            vec![
                (vless_node("a.com", "A"), true, Some(10)),
                (vless_node("b.com", "B"), true, Some(20)),
            ],
        );
        let target_node_id = sub.nodes[1].id;
        let last = LastSuccessMetadata {
            node_ref: ConnectionNodeRef::Subscription {
                subscription_id: sub.id,
                node_id: target_node_id,
            },
            connected_at: Utc::now(),
        };
        let planner = ConnectionPlanner::new(
            AutoResolveStrategy::LastSuccessful,
            Some(last),
            LatencySnapshot::default(),
        );

        let planned = planner.plan(std::slice::from_ref(&sub), &[]);

        assert_eq!(planned[0].node.address(), "b.com");
    }

    #[test]
    fn runtime_candidate_uses_stable_order_for_random_strategy() {
        let sub1 =
            subscription_with_nodes("Alpha", vec![(vless_node("a.com", "A"), true, Some(50))]);
        let sub2 =
            subscription_with_nodes("Beta", vec![(vless_node("b.com", "B"), true, Some(10))]);
        let planner = ConnectionPlanner::new(
            AutoResolveStrategy::Random,
            None,
            LatencySnapshot::default(),
        );

        let candidate = planner.runtime_candidate(&[sub1, sub2], &[]).unwrap();

        assert_eq!(candidate.source_name, "Alpha");
        assert_eq!(candidate.node.address(), "a.com");
    }

    #[test]
    fn test_latency_stable_after_manual_node_insert() {
        let snapshot = LatencySnapshot::new();
        let node_id = uuid::Uuid::new_v4();

        let node_ref = ConnectionNodeRef::Manual { node_id };
        let now = Utc::now();

        let mut snapshot = snapshot;
        snapshot.upsert(node_ref, 100, now);

        snapshot.upsert(
            ConnectionNodeRef::Manual {
                node_id: uuid::Uuid::new_v4(),
            },
            200,
            now,
        );

        let latency = snapshot.get(node_ref);
        assert!(latency.is_some());
        assert_eq!(latency.unwrap().latency_ms, Some(100));
    }

    #[test]
    fn plan_lowest_latency_by_real_delay_ranks_real_then_tcp_then_unknown() {
        let mut sub = subscription_with_nodes(
            "Alpha",
            vec![
                (vless_node("a.com", "A"), true, Some(50)),
                (vless_node("b.com", "B"), true, Some(999)),
                (vless_node("c.com", "C"), true, Some(40)),
                (vless_node("d.com", "D"), true, None),
            ],
        );
        sub.nodes[0].last_real_delay_ms = Some(300);
        sub.nodes[1].last_real_delay_ms = Some(100);

        let planner = ConnectionPlanner::new(
            AutoResolveStrategy::LowestLatency,
            None,
            LatencySnapshot::default(),
        )
        .with_real_delay_for_lowest_latency(true);

        let planned = planner.plan(std::slice::from_ref(&sub), &[]);

        // Real-delay nodes first (ascending), then TCP-only, then unknown.
        assert_eq!(planned[0].node.address(), "b.com");
        assert_eq!(planned[1].node.address(), "a.com");
        assert_eq!(planned[2].node.address(), "c.com");
        assert_eq!(planned[3].node.address(), "d.com");
    }

    #[test]
    fn plan_lowest_latency_default_ignores_real_delay() {
        let mut sub = subscription_with_nodes(
            "Alpha",
            vec![
                (vless_node("a.com", "A"), true, Some(50)),
                (vless_node("b.com", "B"), true, Some(10)),
            ],
        );
        // A has the best real delay, but the default strategy must ignore it.
        sub.nodes[0].last_real_delay_ms = Some(1);

        let planner = ConnectionPlanner::new(
            AutoResolveStrategy::LowestLatency,
            None,
            LatencySnapshot::default(),
        );

        let planned = planner.plan(std::slice::from_ref(&sub), &[]);
        assert_eq!(planned[0].node.address(), "b.com");
    }

    #[test]
    fn snapshot_upsert_preserves_other_sample_field() {
        let mut snapshot = LatencySnapshot::new();
        let node_ref = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::new_v4(),
        };
        let now = Utc::now();

        snapshot.upsert(node_ref, 42, now);
        snapshot.upsert_real_delay(node_ref, 412, now);

        let sample = snapshot.get(node_ref).unwrap();
        assert_eq!(sample.latency_ms, Some(42));
        assert_eq!(sample.real_delay_ms, Some(412));
    }

    #[test]
    fn snapshot_remove_drops_the_recorded_sample() {
        let mut snapshot = LatencySnapshot::new();
        let node_ref = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::new_v4(),
        };
        snapshot.upsert(node_ref, 42, Utc::now());

        snapshot.remove(node_ref);

        assert!(snapshot.get(node_ref).is_none());
        assert!(snapshot.is_empty());
    }

    #[test]
    fn snapshot_round_trips_real_delay_and_legacy_loads() {
        let mut snapshot = LatencySnapshot::new();
        let node_ref = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::new_v4(),
        };
        snapshot.upsert(node_ref, 42, Utc::now());
        snapshot.upsert_real_delay(node_ref, 412, Utc::now());

        let json = serde_json::to_string(&snapshot).unwrap();
        let reloaded: LatencySnapshot = serde_json::from_str(&json).unwrap();
        let sample = reloaded.get(node_ref).unwrap();
        assert_eq!(sample.latency_ms, Some(42));
        assert_eq!(sample.real_delay_ms, Some(412));

        // Legacy snapshot without the real-delay field still loads.
        let legacy = serde_json::json!({
            "samples": [{
                "node_ref": { "type": "manual", "node_id": uuid::Uuid::new_v4() },
                "sample": { "latency_ms": 50, "measured_at": "2025-01-01T00:00:00Z" }
            }]
        });
        let legacy_snapshot: LatencySnapshot = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy_snapshot.len(), 1);
    }

    #[test]
    fn snapshot_round_trips_egress_and_verdicts() {
        let mut snapshot = LatencySnapshot::new();
        let node_ref = ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::new_v4(),
        };
        let checked_at = Utc::now();
        snapshot.upsert_egress(node_ref, "2001:db8::1".into(), "AT".into(), checked_at);
        snapshot.upsert_verdicts(
            node_ref,
            HashMap::from([
                (
                    "notebooklm".to_string(),
                    VerdictRecord {
                        result: AvailabilityVerdict::Blocked,
                        checked_at,
                    },
                ),
                (
                    "gemini".to_string(),
                    VerdictRecord {
                        result: AvailabilityVerdict::Available,
                        checked_at,
                    },
                ),
            ]),
            checked_at,
        );

        let json = serde_json::to_string(&snapshot).unwrap();
        let reloaded: LatencySnapshot = serde_json::from_str(&json).unwrap();
        let sample = reloaded.get(node_ref).unwrap();
        let egress = sample.egress.as_ref().expect("egress persisted");
        assert_eq!(egress.address, "2001:db8::1");
        assert_eq!(egress.location, "AT");
        assert_eq!(egress.checked_at, checked_at);
        assert_eq!(sample.verdicts.len(), 2);
        assert_eq!(
            sample.verdicts["notebooklm"].result,
            AvailabilityVerdict::Blocked
        );
        assert_eq!(sample.verdicts["gemini"].checked_at, checked_at);
    }

    #[test]
    fn snapshot_hydrates_egress_and_verdicts_from_fixture() {
        let fixture = serde_json::json!({
            "samples": [{
                "node_ref": { "type": "manual", "node_id": uuid::Uuid::new_v4() },
                "sample": {
                    "latency_ms": 80,
                    "measured_at": "2025-01-01T00:00:00Z",
                    "egress": {
                        "address": "203.0.113.7",
                        "location": "DE",
                        "checked_at": "2025-02-02T03:04:05Z"
                    },
                    "verdicts": {
                        "notebooklm": {
                            "result": "unknown",
                            "checked_at": "2025-02-02T03:04:05Z"
                        }
                    }
                }
            }]
        });
        let snapshot: LatencySnapshot = serde_json::from_value(fixture).unwrap();
        let node_ref = snapshot
            .keys()
            .next()
            .expect("fixture holds one entry")
            .to_owned();
        let sample = snapshot.get(node_ref).unwrap();
        assert_eq!(sample.latency_ms, Some(80));
        let egress = sample.egress.as_ref().expect("egress hydrated");
        assert_eq!(egress.location, "DE");
        assert_eq!(
            sample.verdicts["notebooklm"].result,
            AvailabilityVerdict::Unknown
        );
    }

    #[test]
    fn test_last_success_ref_stable_across_operations() {
        let node_id = uuid::Uuid::new_v4();
        let last = LastSuccessMetadata {
            node_ref: ConnectionNodeRef::Manual { node_id },
            connected_at: Utc::now(),
        };

        let json = serde_json::to_string(&last).unwrap();
        let loaded: LastSuccessMetadata = serde_json::from_str(&json).unwrap();

        assert_eq!(loaded.node_ref, last.node_ref);
    }

    fn manual_node(addr: &str, remark: &str) -> ManualNode {
        ManualNode::new(vless_node(addr, remark))
    }

    fn via_rule(via_node: Option<ConnectionNodeRef>) -> crate::models::RoutingRule {
        crate::models::RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: crate::models::RuleMatch::Domain {
                pattern: "api.z.ai".into(),
            },
            action: crate::models::RuleAction::Proxy,
            enabled: true,
            group: None,
            via_node,
        }
    }

    #[test]
    fn resolve_via_nodes_returns_pinned_node_and_keeps_the_reference() {
        let sub = subscription_with_nodes("Alpha", vec![(vless_node("a.com", "A"), true, None)]);
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };
        let mut rules = vec![via_rule(Some(node_ref))];

        let nodes = resolve_via_nodes(&mut rules, &[sub], &[]);

        assert_eq!(nodes.len(), 1);
        assert_eq!(nodes[0].address(), "a.com");
        assert_eq!(rules[0].via_node, Some(node_ref));
    }

    #[test]
    fn resolve_via_nodes_clears_references_that_no_longer_resolve() {
        let mut rules = vec![via_rule(Some(ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::new_v4(),
        }))];

        let nodes = resolve_via_nodes(&mut rules, &[], &[]);

        assert!(nodes.is_empty());
        assert_eq!(
            rules[0].via_node, None,
            "an unresolvable pin must fall back to the connected node"
        );
    }

    #[test]
    fn resolve_via_nodes_clears_references_to_disabled_nodes() {
        let sub = subscription_with_nodes("Alpha", vec![(vless_node("a.com", "A"), false, None)]);
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };
        let mut rules = vec![via_rule(Some(node_ref))];

        let nodes = resolve_via_nodes(&mut rules, &[sub], &[]);

        assert!(nodes.is_empty());
        assert_eq!(rules[0].via_node, None);
    }

    #[test]
    fn resolve_via_nodes_clears_references_inside_disabled_subscriptions() {
        let mut sub =
            subscription_with_nodes("Alpha", vec![(vless_node("a.com", "A"), true, None)]);
        sub.enabled = false;
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };
        let mut rules = vec![via_rule(Some(node_ref))];

        let nodes = resolve_via_nodes(&mut rules, &[sub], &[]);

        assert!(nodes.is_empty());
        assert_eq!(rules[0].via_node, None);
    }

    #[test]
    fn resolve_via_nodes_emits_one_node_per_distinct_reference() {
        let sub = subscription_with_nodes(
            "Alpha",
            vec![
                (vless_node("a.com", "A"), true, None),
                (vless_node("b.com", "B"), true, None),
            ],
        );
        let first = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };
        let second = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[1].id,
        };
        let mut rules = vec![
            via_rule(Some(first)),
            via_rule(Some(second)),
            via_rule(Some(first)),
        ];

        let nodes = resolve_via_nodes(&mut rules, &[sub], &[]);

        assert_eq!(nodes.len(), 2);
        assert_eq!(nodes[0].address(), "a.com");
        assert_eq!(nodes[1].address(), "b.com");
    }

    #[test]
    fn resolve_via_nodes_keeps_the_first_duplicate_subscription() {
        let mut first =
            subscription_with_nodes("Alpha", vec![(vless_node("a.com", "A"), true, None)]);
        first.enabled = false;
        let mut second =
            subscription_with_nodes("Alpha", vec![(vless_node("b.com", "B"), true, None)]);
        second.id = first.id;
        second.nodes[0].id = first.nodes[0].id;
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: first.id,
            node_id: first.nodes[0].id,
        };
        let mut rules = vec![via_rule(Some(node_ref))];

        let nodes = resolve_via_nodes(&mut rules, &[first, second], &[]);

        assert!(nodes.is_empty());
        assert_eq!(rules[0].via_node, None);
    }

    #[test]
    fn resolve_via_nodes_ignores_later_duplicate_subscriptions_with_missing_nodes() {
        let first = subscription_with_nodes("Alpha", vec![(vless_node("a.com", "A"), true, None)]);
        let mut second =
            subscription_with_nodes("Alpha", vec![(vless_node("b.com", "B"), true, None)]);
        second.id = first.id;
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: first.id,
            node_id: second.nodes[0].id,
        };
        let mut rules = vec![via_rule(Some(node_ref))];

        let nodes = resolve_via_nodes(&mut rules, &[first, second], &[]);

        assert!(nodes.is_empty());
        assert_eq!(rules[0].via_node, None);
    }

    #[test]
    fn resolve_via_nodes_keeps_the_first_duplicate_subscription_node_id() {
        let mut sub = subscription_with_nodes(
            "Alpha",
            vec![
                (vless_node("a.com", "A"), false, None),
                (vless_node("b.com", "B"), true, None),
            ],
        );
        sub.nodes[1].id = sub.nodes[0].id;
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };
        let mut rules = vec![via_rule(Some(node_ref))];

        let nodes = resolve_via_nodes(&mut rules, &[sub], &[]);

        assert!(nodes.is_empty());
        assert_eq!(rules[0].via_node, None);
    }

    #[test]
    fn resolve_via_nodes_keeps_the_first_duplicate_manual_node_id() {
        let mut first = manual_node("a.com", "A");
        first.enabled = false;
        let mut second = manual_node("b.com", "B");
        second.id = first.id;
        let node_ref = ConnectionNodeRef::Manual { node_id: first.id };
        let mut rules = vec![via_rule(Some(node_ref))];

        let nodes = resolve_via_nodes(&mut rules, &[], &[first, second]);

        assert!(nodes.is_empty());
        assert_eq!(rules[0].via_node, None);
    }

    #[test]
    fn resolve_via_nodes_prunes_disabled_rules_without_enabled_references() {
        let mut rule = via_rule(Some(ConnectionNodeRef::Manual {
            node_id: uuid::Uuid::new_v4(),
        }));
        rule.enabled = false;
        let mut rules = vec![rule];

        let nodes = resolve_via_nodes(&mut rules, &[], &[]);

        assert!(nodes.is_empty());
        assert_eq!(rules[0].via_node, None);
    }

    #[test]
    fn resolve_candidate_enabled_subscription_returns_candidate() {
        let node = vless_node("a.com", "A");
        let sub = subscription_with_nodes("Alpha", vec![(node.clone(), true, Some(50))]);
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };

        let candidate = resolve_candidate(node_ref, &[sub], &[], &LatencySnapshot::default())
            .expect("enabled subscription node resolves");

        assert_eq!(candidate.node_ref, node_ref);
        assert_eq!(candidate.source_name, "Alpha");
        assert_eq!(candidate.node.address(), "a.com");
        assert_eq!(candidate.latency_ms, Some(50));
    }

    #[test]
    fn resolve_candidate_enabled_manual_returns_candidate() {
        let manual = manual_node("m.com", "M");
        let node_ref = ConnectionNodeRef::Manual { node_id: manual.id };

        let candidate = resolve_candidate(node_ref, &[], &[manual], &LatencySnapshot::default())
            .expect("enabled manual node resolves");

        assert_eq!(candidate.node_ref, node_ref);
        assert_eq!(candidate.source_name, "Manual");
        assert_eq!(candidate.node.address(), "m.com");
    }

    #[test]
    fn resolve_candidate_disabled_manual_returns_none() {
        let mut manual = manual_node("m.com", "M");
        manual.enabled = false;
        let node_ref = ConnectionNodeRef::Manual { node_id: manual.id };

        assert!(resolve_candidate(node_ref, &[], &[manual], &LatencySnapshot::default()).is_none());
    }

    #[test]
    fn resolve_candidate_disabled_node_returns_none() {
        let node = vless_node("a.com", "A");
        let sub = subscription_with_nodes("Alpha", vec![(node, false, Some(50))]);
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };

        assert!(resolve_candidate(node_ref, &[sub], &[], &LatencySnapshot::default()).is_none());
    }

    #[test]
    fn resolve_candidate_disabled_subscription_returns_none() {
        let node = vless_node("a.com", "A");
        let mut sub = subscription_with_nodes("Alpha", vec![(node, true, Some(50))]);
        sub.enabled = false;
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };

        assert!(resolve_candidate(node_ref, &[sub], &[], &LatencySnapshot::default()).is_none());
    }

    #[test]
    fn resolve_candidate_missing_node_returns_none() {
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: uuid::Uuid::new_v4(),
            node_id: uuid::Uuid::new_v4(),
        };

        assert!(resolve_candidate(node_ref, &[], &[], &LatencySnapshot::default()).is_none());
    }

    #[test]
    fn resolve_candidate_populates_latency_from_snapshot() {
        let node = vless_node("a.com", "A");
        let sub = subscription_with_nodes("Alpha", vec![(node, true, Some(50))]);
        let node_ref = ConnectionNodeRef::Subscription {
            subscription_id: sub.id,
            node_id: sub.nodes[0].id,
        };
        let mut snapshot = LatencySnapshot::default();
        let now = Utc::now();
        snapshot.upsert(node_ref, 123, now);
        snapshot.upsert_real_delay(node_ref, 456, now);

        let candidate = resolve_candidate(node_ref, &[sub], &[], &snapshot).unwrap();

        assert_eq!(candidate.latency_ms, Some(123));
        assert_eq!(candidate.real_delay_ms, Some(456));
    }

    #[test]
    fn resolve_via_nodes_clears_non_proxy_rules_even_when_ref_is_shared() {
        use crate::models::RuleMatch;
        let manual = ManualNode::new(vless_node("via.example", "Via"));
        let shared = ConnectionNodeRef::Manual { node_id: manual.id };
        let mut rules = vec![
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Domain {
                    pattern: "proxy.example".into(),
                },
                action: RuleAction::Proxy,
                enabled: true,
                group: None,
                via_node: Some(shared),
            },
            RoutingRule {
                id: uuid::Uuid::new_v4(),
                match_condition: RuleMatch::Domain {
                    pattern: "direct.example".into(),
                },
                action: RuleAction::Direct,
                enabled: true,
                group: None,
                via_node: Some(shared),
            },
        ];

        let via = resolve_via_nodes(&mut rules, &[], &[manual]);
        assert_eq!(via.len(), 1);
        assert_eq!(rules[0].via_node, Some(shared));
        assert_eq!(rules[1].via_node, None);
    }
}
