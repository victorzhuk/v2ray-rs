use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use v2ray_rs_core::models::{AppSettings, ManualNode, Preset, RoutingRuleSet, Subscription};
use v2ray_rs_core::resolve::LatencySnapshot;

use crate::error::ProtocolError;
use crate::frame::{Frame, frame_encoded_len, serialized_len};
use crate::types::Event;
use crate::{MAX_FRAME_BYTES, MAX_SNAPSHOT_NODES_PER_PART};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub revision: u64,
    pub settings: AppSettings,
    pub routing_rules: RoutingRuleSet,
    pub presets: Vec<Preset>,
    pub subscriptions: Vec<Subscription>,
    pub manual_nodes: Vec<ManualNode>,
    pub latency: LatencySnapshot,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SnapshotBody {
    Core {
        settings: AppSettings,
        routing_rules: RoutingRuleSet,
        presets: Vec<Preset>,
        manual_nodes: Vec<ManualNode>,
        latency: LatencySnapshot,
    },
    Subscription {
        subscription: Subscription,
        offset: usize,
        total_nodes: usize,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SnapshotPart {
    pub revision: u64,
    pub part_index: u32,
    pub part_count: u32,
    pub body: SnapshotBody,
}

fn event_for_part(revision: u64, part_index: u32, part_count: u32, body: SnapshotBody) -> Event {
    Event::SnapshotPart {
        revision,
        part_index,
        part_count,
        body,
    }
}

fn placeholder_part_len(revision: u64, body: &SnapshotBody) -> Result<usize, ProtocolError> {
    let event = event_for_part(revision, u32::MAX, u32::MAX, body.clone());
    frame_encoded_len(&Frame::Event(event))
}

pub fn split_snapshot(snapshot: &WorkspaceSnapshot) -> Result<Vec<SnapshotPart>, ProtocolError> {
    let mut bodies = Vec::new();

    let core = SnapshotBody::Core {
        settings: snapshot.settings.clone(),
        routing_rules: snapshot.routing_rules.clone(),
        presets: snapshot.presets.clone(),
        manual_nodes: snapshot.manual_nodes.clone(),
        latency: snapshot.latency.clone(),
    };
    if placeholder_part_len(snapshot.revision, &core)? > MAX_FRAME_BYTES {
        return Err(ProtocolError::PayloadTooLarge {
            limit: MAX_FRAME_BYTES,
        });
    }
    bodies.push(core);

    for subscription in &snapshot.subscriptions {
        let total_nodes = subscription.nodes.len();
        if total_nodes == 0 {
            let body = SnapshotBody::Subscription {
                subscription: subscription.clone(),
                offset: 0,
                total_nodes: 0,
            };
            if placeholder_part_len(snapshot.revision, &body)? > MAX_FRAME_BYTES {
                return Err(ProtocolError::PayloadTooLarge {
                    limit: MAX_FRAME_BYTES,
                });
            }
            bodies.push(body);
            continue;
        }

        let mut start = 0;
        while start < total_nodes {
            let mut header = subscription.clone();
            header.nodes.clear();
            let base_body = SnapshotBody::Subscription {
                subscription: header,
                offset: start,
                total_nodes,
            };
            let base_len = placeholder_part_len(snapshot.revision, &base_body)?;
            if base_len > MAX_FRAME_BYTES {
                return Err(ProtocolError::PayloadTooLarge {
                    limit: MAX_FRAME_BYTES,
                });
            }

            let mut end = start;
            let mut added = 0usize;
            while end < total_nodes && end - start < MAX_SNAPSHOT_NODES_PER_PART {
                let node_len = serialized_len(&subscription.nodes[end])?;
                let extra = node_len + usize::from(end > start);
                if base_len + added + extra > MAX_FRAME_BYTES {
                    break;
                }
                added += extra;
                end += 1;
            }
            if end == start {
                return Err(ProtocolError::PayloadTooLarge {
                    limit: MAX_FRAME_BYTES,
                });
            }

            let mut chunk = subscription.clone();
            chunk.nodes = subscription.nodes[start..end].to_vec();
            bodies.push(SnapshotBody::Subscription {
                subscription: chunk,
                offset: start,
                total_nodes,
            });
            start = end;
        }
    }

    let part_count = u32::try_from(bodies.len()).map_err(|_| ProtocolError::PayloadTooLarge {
        limit: MAX_FRAME_BYTES,
    })?;
    let mut parts = Vec::with_capacity(bodies.len());
    for (idx, body) in bodies.into_iter().enumerate() {
        let part_index = u32::try_from(idx).map_err(|_| ProtocolError::PayloadTooLarge {
            limit: MAX_FRAME_BYTES,
        })?;
        let event = event_for_part(snapshot.revision, part_index, part_count, body.clone());
        if frame_encoded_len(&Frame::Event(event))? > MAX_FRAME_BYTES {
            return Err(ProtocolError::PayloadTooLarge {
                limit: MAX_FRAME_BYTES,
            });
        }
        parts.push(SnapshotPart {
            revision: snapshot.revision,
            part_index,
            part_count,
            body,
        });
    }
    Ok(parts)
}

#[derive(Debug, Default)]
pub struct SnapshotAssembler {
    revision: Option<u64>,
    part_count: Option<u32>,
    parts: BTreeMap<u32, SnapshotBody>,
}

impl SnapshotAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn active_revision(&self) -> Option<u64> {
        self.revision
    }

    fn reset(&mut self) {
        self.revision = None;
        self.part_count = None;
        self.parts.clear();
    }

    pub fn push_part(&mut self, part: SnapshotPart) -> Result<(), ProtocolError> {
        if part.part_count == 0 || part.part_index >= part.part_count {
            return Err(ProtocolError::InvalidSnapshotPart(format!(
                "part {} of {} is out of range",
                part.part_index, part.part_count
            )));
        }
        match self.revision {
            Some(active) if active != part.revision => {
                return Err(ProtocolError::MixedSnapshotRevision {
                    expected: active,
                    got: part.revision,
                });
            }
            Some(_) => {
                if self.part_count != Some(part.part_count) {
                    return Err(ProtocolError::InvalidSnapshotPart(format!(
                        "part count changed from {:?} to {}",
                        self.part_count, part.part_count
                    )));
                }
            }
            None => {
                self.revision = Some(part.revision);
                self.part_count = Some(part.part_count);
            }
        }
        if self.parts.contains_key(&part.part_index) {
            return Err(ProtocolError::InvalidSnapshotPart(format!(
                "duplicate part {}",
                part.part_index
            )));
        }
        self.parts.insert(part.part_index, part.body);
        Ok(())
    }

    pub fn commit(&mut self, revision: u64) -> Result<Option<WorkspaceSnapshot>, ProtocolError> {
        let Some(active) = self.revision else {
            return Ok(None);
        };
        if active != revision {
            self.reset();
            return Err(ProtocolError::MixedSnapshotRevision {
                expected: active,
                got: revision,
            });
        }
        let expected = self.part_count.unwrap_or(0) as usize;
        if self.parts.len() != expected {
            self.reset();
            return Ok(None);
        }
        let parts = std::mem::take(&mut self.parts);
        self.reset();
        assemble(revision, parts).map(Some)
    }

    pub fn apply_event(
        &mut self,
        event: &Event,
    ) -> Result<Option<WorkspaceSnapshot>, ProtocolError> {
        match event {
            Event::SnapshotPart {
                revision,
                part_index,
                part_count,
                body,
            } => {
                self.push_part(SnapshotPart {
                    revision: *revision,
                    part_index: *part_index,
                    part_count: *part_count,
                    body: body.clone(),
                })?;
                Ok(None)
            }
            Event::SnapshotCommit { revision } => self.commit(*revision),
            _ => Ok(None),
        }
    }
}

fn assemble(
    revision: u64,
    bodies: BTreeMap<u32, SnapshotBody>,
) -> Result<WorkspaceSnapshot, ProtocolError> {
    struct CoreFields {
        settings: AppSettings,
        routing_rules: RoutingRuleSet,
        presets: Vec<Preset>,
        manual_nodes: Vec<ManualNode>,
        latency: LatencySnapshot,
    }

    let mut core: Option<CoreFields> = None;
    let mut subscriptions: Vec<Subscription> = Vec::new();
    let mut current: Option<(Subscription, usize, usize)> = None;

    for (_, body) in bodies {
        match body {
            SnapshotBody::Core {
                settings,
                routing_rules,
                presets,
                manual_nodes,
                latency,
            } => {
                if core.is_some() {
                    return Err(ProtocolError::InvalidSnapshotPart(
                        "snapshot contains more than one core part".into(),
                    ));
                }
                core = Some(CoreFields {
                    settings,
                    routing_rules,
                    presets,
                    manual_nodes,
                    latency,
                });
            }
            SnapshotBody::Subscription {
                subscription,
                offset,
                total_nodes,
            } => {
                if offset == 0 {
                    if let Some((sub, next, total)) = current.take() {
                        if next != total {
                            return Err(ProtocolError::InvalidSnapshotPart(format!(
                                "subscription {} ended after {next} of {total} nodes",
                                sub.id
                            )));
                        }
                        subscriptions.push(sub);
                    }
                    let next = subscription.nodes.len();
                    if next > total_nodes {
                        return Err(ProtocolError::InvalidSnapshotPart(format!(
                            "subscription {} chunk exceeds total node count",
                            subscription.id
                        )));
                    }
                    current = Some((subscription, next, total_nodes));
                } else {
                    let Some((mut sub, next, total)) = current.take() else {
                        return Err(ProtocolError::InvalidSnapshotPart(
                            "subscription chunk arrived without its header".into(),
                        ));
                    };
                    if total_nodes != total {
                        return Err(ProtocolError::InvalidSnapshotPart(format!(
                            "subscription {} total node count changed",
                            sub.id
                        )));
                    }
                    if offset != next {
                        return Err(ProtocolError::InvalidSnapshotPart(format!(
                            "subscription {} chunk starts at {offset}, expected {next}",
                            sub.id
                        )));
                    }
                    if subscription.id != sub.id {
                        return Err(ProtocolError::InvalidSnapshotPart(
                            "subscription chunk belongs to a different subscription".into(),
                        ));
                    }
                    sub.nodes.extend(subscription.nodes);
                    let next = sub.nodes.len();
                    if next > total {
                        return Err(ProtocolError::InvalidSnapshotPart(format!(
                            "subscription {} chunk exceeds total node count",
                            sub.id
                        )));
                    }
                    current = Some((sub, next, total));
                }
            }
        }
    }

    if let Some((sub, next, total)) = current.take() {
        if next != total {
            return Err(ProtocolError::InvalidSnapshotPart(format!(
                "subscription {} ended after {next} of {total} nodes",
                sub.id
            )));
        }
        subscriptions.push(sub);
    }

    let Some(core) = core else {
        return Err(ProtocolError::InvalidSnapshotPart(
            "snapshot is missing its core part".into(),
        ));
    };
    Ok(WorkspaceSnapshot {
        revision,
        settings: core.settings,
        routing_rules: core.routing_rules,
        presets: core.presets,
        subscriptions,
        manual_nodes: core.manual_nodes,
        latency: core.latency,
    })
}
