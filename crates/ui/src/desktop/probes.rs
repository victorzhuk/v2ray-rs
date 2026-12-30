#[cfg(any(test, feature = "gpui-ui"))]
use std::collections::HashMap;
#[cfg(any(test, feature = "gpui-ui"))]
use std::sync::{Arc, Mutex};

#[cfg(any(test, feature = "gpui-ui"))]
use uuid::Uuid;
#[cfg(feature = "gpui-ui")]
use v2ray_rs_core::models::{ConnectionNodeRef, ManualNode};
#[cfg(any(test, feature = "gpui-ui"))]
use v2ray_rs_core::models::{ProxyNode, Subscription, SubscriptionNode};

#[cfg(any(test, feature = "gpui-ui"))]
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

#[cfg(any(test, feature = "gpui-ui"))]
fn same_connection(left: &ProxyNode, right: &ProxyNode) -> bool {
    without_remark(left) == without_remark(right)
}

#[cfg(any(test, feature = "gpui-ui"))]
const MAX_PROBE_JOBS: usize = 32;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum ProbeKind {
    Latency,
    RealDelay,
    Availability,
}

#[cfg(any(test, feature = "gpui-ui"))]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) struct ProbeJob {
    pub(crate) source: Uuid,
    pub(crate) kind: ProbeKind,
    generation: u64,
}

#[cfg(any(test, feature = "gpui-ui"))]
impl ProbeJob {
    #[cfg(test)]
    pub(crate) fn generation(self) -> u64 {
        self.generation
    }
}

#[cfg(any(test, feature = "gpui-ui"))]
#[derive(Debug)]
pub(crate) struct ProbeTarget {
    pub(crate) node_id: Uuid,
    pub(crate) connection: ProxyNode,
}

#[cfg(any(test, feature = "gpui-ui"))]
impl ProbeTarget {
    pub(crate) fn matches(&self, node: &SubscriptionNode) -> bool {
        self.node_id == node.id && same_connection(&self.connection, &node.node)
    }

    #[cfg(feature = "gpui-ui")]
    pub(crate) fn matches_manual(&self, node: &ManualNode) -> bool {
        self.node_id == node.id && same_connection(&self.connection, &node.node)
    }
}

/// An accepted probe result to persist in one snapshot transaction.
#[cfg(feature = "gpui-ui")]
#[derive(Debug)]
pub(crate) enum ProbeSample {
    Tcp(Option<u64>),
    RealDelay { delay_ms: Option<u64> },
}

/// Orders monotonic probe revisions so a late completion cannot overwrite a
/// newer sample for the same node.
#[cfg(feature = "gpui-ui")]
#[derive(Default)]
pub(crate) struct LatencyWriteState {
    revision: u64,
    applied: HashMap<ConnectionNodeRef, u64>,
}

#[cfg(feature = "gpui-ui")]
impl LatencyWriteState {
    pub(crate) fn next_revision(&mut self) -> u64 {
        self.revision = self.revision.wrapping_add(1);
        self.revision
    }

    pub(crate) fn accept(&mut self, key: ConnectionNodeRef, revision: u64) -> bool {
        let applied = self.applied.entry(key).or_insert(0);
        if revision > *applied {
            *applied = revision;
            true
        } else {
            false
        }
    }
}

#[cfg(any(test, feature = "gpui-ui"))]
pub(crate) fn probe_targets(nodes: &[SubscriptionNode]) -> Vec<ProbeTarget> {
    nodes
        .iter()
        .map(|node| ProbeTarget {
            node_id: node.id,
            connection: node.node.clone(),
        })
        .collect()
}

#[cfg(any(test, feature = "gpui-ui"))]
pub(crate) fn current_probe_targets<'a>(
    subscription: &Subscription,
    targets: &'a [ProbeTarget],
) -> impl Iterator<Item = (usize, &'a ProbeTarget)> {
    let nodes: HashMap<_, _> = subscription
        .nodes
        .iter()
        .map(|node| (node.id, node))
        .collect();
    targets.iter().enumerate().filter(move |(_, target)| {
        nodes
            .get(&target.node_id)
            .is_some_and(|node| target.matches(node))
    })
}

#[cfg(any(test, feature = "gpui-ui"))]
pub(crate) struct ProbeResults<T> {
    generation: u64,
    jobs: HashMap<ProbeJob, bool>,
    #[cfg(test)]
    ready: Vec<(ProbeJob, T)>,
    #[cfg(test)]
    wake_pending: bool,
    #[cfg(not(test))]
    _marker: std::marker::PhantomData<T>,
}

#[cfg(any(test, feature = "gpui-ui"))]
impl<T> Default for ProbeResults<T> {
    fn default() -> Self {
        Self {
            generation: 0,
            jobs: HashMap::new(),
            #[cfg(test)]
            ready: Vec::new(),
            #[cfg(test)]
            wake_pending: false,
            #[cfg(not(test))]
            _marker: std::marker::PhantomData,
        }
    }
}

#[cfg(any(test, feature = "gpui-ui"))]
impl<T> ProbeResults<T> {
    pub(crate) fn available(&self) -> usize {
        MAX_PROBE_JOBS - self.jobs.len()
    }

    pub(crate) fn admit(&mut self, source: Uuid, kind: ProbeKind) -> Option<ProbeJob> {
        if self.available() == 0
            || self
                .jobs
                .iter()
                .any(|(job, current)| *current && job.source == source && job.kind == kind)
        {
            return None;
        }
        self.generation = self.generation.wrapping_add(1);
        let job = ProbeJob {
            source,
            kind,
            generation: self.generation,
        };
        self.jobs.insert(job, true);
        Some(job)
    }

    pub(crate) fn accepts(&self, job: ProbeJob) -> bool {
        self.jobs.get(&job) == Some(&true)
    }

    pub(crate) fn invalidate_backend_jobs(&mut self) {
        for (job, current) in &mut self.jobs {
            if job.kind != ProbeKind::Latency {
                *current = false;
            }
        }
        #[cfg(test)]
        self.ready.retain(|(job, _)| {
            let current = job.kind == ProbeKind::Latency;
            if !current {
                self.jobs.remove(job);
            }
            current
        });
    }

    /// True only when the view needs a wake. Admission holds the slot until
    /// the view takes the completion, even if the worker has finished.
    #[cfg(test)]
    pub(crate) fn finish(&mut self, job: ProbeJob, result: T) -> bool {
        match self.jobs.get(&job) {
            Some(false) => {
                self.jobs.remove(&job);
                return false;
            }
            None => return false,
            Some(true) => {}
        }
        if self.ready.iter().any(|(ready, _)| *ready == job) {
            return false;
        }
        self.ready.push((job, result));
        !std::mem::replace(&mut self.wake_pending, true)
    }

    pub(crate) fn abandon(&mut self, job: ProbeJob) {
        #[cfg(test)]
        if self.ready.iter().any(|(ready, _)| *ready == job) {
            return;
        }
        self.jobs.remove(&job);
    }

    #[cfg(test)]
    pub(crate) fn take_ready(&mut self) -> Vec<(ProbeJob, T)> {
        self.wake_pending = false;
        let ready = std::mem::take(&mut self.ready);
        for (job, _) in &ready {
            self.jobs.remove(job);
        }
        ready
    }
}

#[cfg(any(test, feature = "gpui-ui"))]
pub(crate) struct ProbeGuard<T> {
    mailbox: Arc<Mutex<ProbeResults<T>>>,
    job: Option<ProbeJob>,
}

#[cfg(any(test, feature = "gpui-ui"))]
impl<T> ProbeGuard<T> {
    pub(crate) fn new(mailbox: Arc<Mutex<ProbeResults<T>>>, job: ProbeJob) -> Self {
        Self {
            mailbox,
            job: Some(job),
        }
    }

    pub(crate) fn disarm(&mut self) -> Option<ProbeJob> {
        self.job.take()
    }
}

#[cfg(any(test, feature = "gpui-ui"))]
impl<T> Drop for ProbeGuard<T> {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            self.mailbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .abandon(job);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_core::models::ShadowsocksConfig;

    #[test]
    fn probe_burst_holds_one_wake_while_view_is_suspended() {
        let mut results = ProbeResults::default();
        let source = Uuid::from_u128(1);
        let first = results.admit(source, ProbeKind::Latency).unwrap();
        assert!(results.finish(first, 1));
        for _ in 0..6_000 {
            assert!(results.admit(source, ProbeKind::Latency).is_none());
            assert!(!results.finish(first, 0));
        }
        for index in 2..=MAX_PROBE_JOBS {
            let job = results
                .admit(Uuid::from_u128(index as u128), ProbeKind::Latency)
                .unwrap();
            assert!(!results.finish(job, index));
        }
        assert!(results.admit(Uuid::nil(), ProbeKind::Latency).is_none());
        let ready = results.take_ready();
        assert_eq!(
            ready
                .into_iter()
                .map(|(_, sample)| sample)
                .collect::<Vec<_>>(),
            (1..=MAX_PROBE_JOBS).collect::<Vec<_>>(),
        );
        let next = results.admit(source, ProbeKind::Latency).unwrap();
        assert!(results.finish(next, 0));
    }

    #[test]
    fn obsolete_backend_completions_cannot_replace_the_new_run() {
        let mut results = ProbeResults::default();
        let source = Uuid::nil();
        let obsolete = results.admit(source, ProbeKind::RealDelay).unwrap();
        let queued = results.admit(source, ProbeKind::Availability).unwrap();
        let latency = results.admit(source, ProbeKind::Latency).unwrap();
        assert!(results.finish(queued, 100));
        results.invalidate_backend_jobs();
        let current = results.admit(source, ProbeKind::RealDelay).unwrap();
        assert_ne!(obsolete.generation(), current.generation());
        assert!(!results.accepts(obsolete));
        assert!(results.accepts(current));
        assert!(results.accepts(latency));
        assert!(!results.finish(current, 22));
        assert!(!results.finish(obsolete, 99));
        assert!(!results.finish(latency, 35));
        assert_eq!(results.take_ready(), vec![(current, 22), (latency, 35)]);
    }

    #[test]
    fn probe_samples_follow_node_identity_after_refresh() {
        let node = |id, port| {
            SubscriptionNode::with_id(
                Uuid::from_u128(id),
                ProxyNode::Shadowsocks(ShadowsocksConfig {
                    address: "example.invalid".to_string(),
                    port,
                    method: "aes-128-gcm".to_string(),
                    password: String::new(),
                    remark: None,
                }),
                true,
            )
        };
        let mut subscription = Subscription::new_from_file("Test", "/subscription.txt");
        subscription.nodes = vec![node(1, 1001), node(2, 1002), node(3, 1003)];
        let targets = probe_targets(&subscription.nodes);
        subscription.nodes = vec![node(3, 1003), node(1, 2001), node(4, 1004)];

        assert_eq!(
            current_probe_targets(&subscription, &targets)
                .map(|(index, target)| (index, target.node_id))
                .collect::<Vec<_>>(),
            vec![(2, Uuid::from_u128(3))],
        );
    }

    #[test]
    fn dropped_or_panicked_probe_guard_releases_slot() {
        let mailbox = Arc::new(Mutex::new(ProbeResults::<u64>::default()));
        let source = Uuid::from_u128(99);
        let job = mailbox
            .lock()
            .unwrap()
            .admit(source, ProbeKind::RealDelay)
            .unwrap();
        assert!(
            mailbox
                .lock()
                .unwrap()
                .admit(source, ProbeKind::RealDelay)
                .is_none()
        );

        let guard_mailbox = Arc::clone(&mailbox);
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = ProbeGuard::new(guard_mailbox, job);
            panic!("simulated probe abort");
        }));
        assert!(panicked.is_err());

        let next = mailbox
            .lock()
            .unwrap()
            .admit(source, ProbeKind::RealDelay)
            .expect("slot released after panic drop");
        assert!(mailbox.lock().unwrap().accepts(next));

        let mut guard = ProbeGuard::new(Arc::clone(&mailbox), next);
        {
            let mut pending = mailbox.lock().unwrap();
            assert_eq!(guard.disarm(), Some(next));
            assert!(pending.finish(next, 42));
        }
        drop(guard);
        assert_eq!(mailbox.lock().unwrap().take_ready(), vec![(next, 42)]);
    }
}
