use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use v2ray_rs_core::models::{
    AppSettings, ManualNode, Preset, RoutingRuleSet, Subscription, SubscriptionNode,
};
use v2ray_rs_core::resolve::LatencySnapshot;

use crate::error::ProtocolError;
use crate::frame::serialized_len;
use crate::types::{CollectionLoadError, Event};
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
    #[serde(default)]
    pub load_errors: Vec<CollectionLoadError>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
#[expect(
    clippy::large_enum_variant,
    reason = "owned wire value: boxing the Subscription payload would add an allocation on the snapshot path and change the constructed shape"
)]
pub enum SnapshotBody {
    Core {
        offset: usize,
        total_len: usize,
        chunk: String,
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

#[derive(Serialize)]
struct CorePayloadRef<'a> {
    settings: &'a AppSettings,
    routing_rules: &'a RoutingRuleSet,
    presets: &'a [Preset],
    manual_nodes: &'a [ManualNode],
    latency: &'a LatencySnapshot,
    load_errors: &'a [CollectionLoadError],
}

#[derive(Deserialize)]
struct CorePayload {
    settings: AppSettings,
    routing_rules: RoutingRuleSet,
    presets: Vec<Preset>,
    manual_nodes: Vec<ManualNode>,
    latency: LatencySnapshot,
    #[serde(default)]
    load_errors: Vec<CollectionLoadError>,
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum MeasuredBody<'a> {
    Core {
        offset: usize,
        total_len: usize,
        chunk: &'a str,
    },
    Subscription {
        subscription: &'a Subscription,
        offset: usize,
        total_nodes: usize,
    },
}

#[derive(Serialize)]
struct MeasuredEvent<'a> {
    #[serde(rename = "type")]
    frame_type: &'static str,
    event: &'static str,
    revision: u64,
    part_index: u32,
    part_count: u32,
    body: MeasuredBody<'a>,
}

fn measured_event_len(
    revision: u64,
    part_index: u32,
    part_count: u32,
    body: MeasuredBody<'_>,
) -> Result<usize, ProtocolError> {
    let event = MeasuredEvent {
        frame_type: "event",
        event: "snapshot_part",
        revision,
        part_index,
        part_count,
        body,
    };
    Ok(serialized_len(&event)? + 1)
}

fn core_chunk_frame_len(
    revision: u64,
    part_index: u32,
    part_count: u32,
    offset: usize,
    total_len: usize,
    chunk: &str,
) -> Result<usize, ProtocolError> {
    measured_event_len(
        revision,
        part_index,
        part_count,
        MeasuredBody::Core {
            offset,
            total_len,
            chunk,
        },
    )
}

fn core_empty_frame_len(
    revision: u64,
    offset: usize,
    total_len: usize,
) -> Result<usize, ProtocolError> {
    let len = measured_event_len(
        revision,
        u32::MAX,
        u32::MAX,
        MeasuredBody::Core {
            offset,
            total_len,
            chunk: "",
        },
    )?;
    Ok(len - 2)
}

fn escaped_char_len(ch: char) -> usize {
    match ch {
        '"' | '\\' | '\u{08}' | '\u{09}' | '\u{0a}' | '\u{0c}' | '\u{0d}' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

fn split_core(snapshot: &WorkspaceSnapshot) -> Result<Vec<SnapshotBody>, ProtocolError> {
    let json = serde_json::to_string(&CorePayloadRef {
        settings: &snapshot.settings,
        routing_rules: &snapshot.routing_rules,
        presets: &snapshot.presets,
        manual_nodes: &snapshot.manual_nodes,
        latency: &snapshot.latency,
        load_errors: &snapshot.load_errors,
    })?;
    let total_len = json.len();
    let mut bodies = Vec::new();
    let mut offset = 0usize;
    while offset < total_len {
        let fixed_len = core_empty_frame_len(snapshot.revision, offset, total_len)?;
        if fixed_len > MAX_FRAME_BYTES {
            return Err(ProtocolError::PayloadTooLarge {
                limit: MAX_FRAME_BYTES,
            });
        }
        let budget = MAX_FRAME_BYTES - fixed_len;
        let mut escaped = 0usize;
        let mut end = offset;
        for (rel, ch) in json[offset..].char_indices() {
            let char_len = escaped_char_len(ch);
            if escaped + char_len > budget {
                break;
            }
            escaped += char_len;
            end = offset + rel + ch.len_utf8();
        }
        if end == offset {
            return Err(ProtocolError::PayloadTooLarge {
                limit: MAX_FRAME_BYTES,
            });
        }
        bodies.push(SnapshotBody::Core {
            offset,
            total_len,
            chunk: json[offset..end].to_string(),
        });
        offset = end;
    }
    Ok(bodies)
}

fn subscription_header(subscription: &Subscription) -> Subscription {
    Subscription {
        id: subscription.id,
        name: subscription.name.clone(),
        source: subscription.source.clone(),
        nodes: Vec::new(),
        last_updated: subscription.last_updated,
        auto_update_interval_secs: subscription.auto_update_interval_secs,
        enabled: subscription.enabled,
        imported_profile: subscription.imported_profile.clone(),
        use_imported_profile: subscription.use_imported_profile,
    }
}

fn subscription_frame_len(
    revision: u64,
    part_index: u32,
    part_count: u32,
    header: &Subscription,
    nodes: &[SubscriptionNode],
    offset: usize,
    total_nodes: usize,
) -> Result<usize, ProtocolError> {
    let mut len = measured_event_len(
        revision,
        part_index,
        part_count,
        MeasuredBody::Subscription {
            subscription: header,
            offset,
            total_nodes,
        },
    )?;
    for (idx, node) in nodes.iter().enumerate() {
        len += serialized_len(node)? + usize::from(idx > 0);
    }
    Ok(len)
}

fn body_frame_len(
    revision: u64,
    part_index: u32,
    part_count: u32,
    body: &SnapshotBody,
) -> Result<usize, ProtocolError> {
    match body {
        SnapshotBody::Core {
            offset,
            total_len,
            chunk,
        } => core_chunk_frame_len(revision, part_index, part_count, *offset, *total_len, chunk),
        SnapshotBody::Subscription {
            subscription,
            offset,
            total_nodes,
        } => {
            let header = subscription_header(subscription);
            subscription_frame_len(
                revision,
                part_index,
                part_count,
                &header,
                &subscription.nodes,
                *offset,
                *total_nodes,
            )
        }
    }
}

pub fn split_snapshot(snapshot: &WorkspaceSnapshot) -> Result<Vec<SnapshotPart>, ProtocolError> {
    let mut bodies = split_core(snapshot)?;

    for subscription in &snapshot.subscriptions {
        let total_nodes = subscription.nodes.len();
        let header = subscription_header(subscription);
        if total_nodes == 0 {
            let base_len =
                subscription_frame_len(snapshot.revision, u32::MAX, u32::MAX, &header, &[], 0, 0)?;
            if base_len > MAX_FRAME_BYTES {
                return Err(ProtocolError::PayloadTooLarge {
                    limit: MAX_FRAME_BYTES,
                });
            }
            bodies.push(SnapshotBody::Subscription {
                subscription: header,
                offset: 0,
                total_nodes: 0,
            });
            continue;
        }

        let mut start = 0;
        while start < total_nodes {
            let base_len = subscription_frame_len(
                snapshot.revision,
                u32::MAX,
                u32::MAX,
                &header,
                &[],
                start,
                total_nodes,
            )?;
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

            let mut chunk = header.clone();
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
        if body_frame_len(snapshot.revision, part_index, part_count, &body)? > MAX_FRAME_BYTES {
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
    let mut core_chunks: Option<(usize, String)> = None;
    let mut subscriptions: Vec<Subscription> = Vec::new();
    let mut current: Option<(Subscription, usize, usize)> = None;

    for (_, body) in bodies {
        match body {
            SnapshotBody::Core {
                offset,
                total_len,
                chunk,
            } => {
                if let Some((expected_total, json)) = core_chunks.as_mut() {
                    if *expected_total != total_len {
                        return Err(ProtocolError::InvalidSnapshotPart(
                            "core total length changed between parts".into(),
                        ));
                    }
                    if offset != json.len() {
                        return Err(ProtocolError::InvalidSnapshotPart(format!(
                            "core chunk starts at {offset}, expected {}",
                            json.len()
                        )));
                    }
                    offset
                        .checked_add(chunk.len())
                        .filter(|end| *end <= *expected_total)
                        .ok_or_else(|| {
                            ProtocolError::InvalidSnapshotPart(
                                "core chunk exceeds total length".into(),
                            )
                        })?;
                    json.push_str(&chunk);
                } else {
                    if offset != 0 {
                        return Err(ProtocolError::InvalidSnapshotPart(format!(
                            "core chunk starts at {offset}, expected 0"
                        )));
                    }
                    if chunk.len() > total_len {
                        return Err(ProtocolError::InvalidSnapshotPart(
                            "core chunk exceeds total length".into(),
                        ));
                    }
                    let mut json = String::new();
                    json.push_str(&chunk);
                    core_chunks = Some((total_len, json));
                }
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

    let Some((total_len, json)) = core_chunks else {
        return Err(ProtocolError::InvalidSnapshotPart(
            "snapshot is missing its core part".into(),
        ));
    };
    if json.len() != total_len {
        return Err(ProtocolError::InvalidSnapshotPart(format!(
            "core payload ended after {} of {total_len} bytes",
            json.len()
        )));
    }
    let core: CorePayload = serde_json::from_str(&json).map_err(|err| {
        ProtocolError::InvalidSnapshotPart(format!("invalid core payload: {err}"))
    })?;
    Ok(WorkspaceSnapshot {
        revision,
        settings: core.settings,
        routing_rules: core.routing_rules,
        presets: core.presets,
        subscriptions,
        manual_nodes: core.manual_nodes,
        latency: core.latency,
        load_errors: core.load_errors,
    })
}
