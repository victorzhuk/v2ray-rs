use v2ray_rs_core::models::{ConnectionNodeRef, ProxyNode, Subscription};
use v2ray_rs_protocol::WorkspaceSnapshot;

use crate::output::{CliError, redact_text};

const UNNAMED_NODE: &str = "Unnamed Node";

fn display_name(node: &ProxyNode) -> &str {
    node.remark()
        .filter(|name| !name.is_empty())
        .unwrap_or(UNNAMED_NODE)
}

fn matches_name(node: &ProxyNode, selector: &str) -> bool {
    node.remark().is_some_and(|name| name == selector)
}

#[derive(Debug, Clone)]
struct Candidate {
    node_ref: ConnectionNodeRef,
    label: String,
}

fn manual_label(id: impl std::fmt::Display, node: &ProxyNode) -> String {
    format!("manual/{} ({id})", redact_text(display_name(node)))
}

fn subscription_node_label(
    subscription: &Subscription,
    node_id: impl std::fmt::Display,
    node: &ProxyNode,
) -> String {
    format!(
        "{}/{} ({node_id})",
        redact_text(&subscription.name),
        redact_text(display_name(node))
    )
}

fn ambiguous(selector: &str, candidates: &[Candidate]) -> CliError {
    let labels = candidates
        .iter()
        .map(|candidate| candidate.label.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    CliError::Usage(format!(
        "ambiguous node selector `{}`; candidates: {labels}",
        redact_text(selector)
    ))
}

fn manual_candidates(snapshot: &WorkspaceSnapshot, selector: &str) -> Vec<Candidate> {
    snapshot
        .manual_nodes
        .iter()
        .filter(|manual| matches_name(&manual.node, selector))
        .map(|manual| Candidate {
            node_ref: ConnectionNodeRef::Manual { node_id: manual.id },
            label: manual_label(manual.id, &manual.node),
        })
        .collect()
}

fn subscription_node_candidates(snapshot: &WorkspaceSnapshot, selector: &str) -> Vec<Candidate> {
    snapshot
        .subscriptions
        .iter()
        .flat_map(|subscription| {
            subscription
                .nodes
                .iter()
                .filter(|node| matches_name(&node.node, selector))
                .map(|node| Candidate {
                    node_ref: ConnectionNodeRef::Subscription {
                        subscription_id: subscription.id,
                        node_id: node.id,
                    },
                    label: subscription_node_label(subscription, node.id, &node.node),
                })
        })
        .collect()
}

pub fn node(snapshot: &WorkspaceSnapshot, selector: &str) -> Result<ConnectionNodeRef, CliError> {
    if selector.is_empty() {
        return Err(CliError::Usage("node selector is empty".into()));
    }

    let mut by_uuid = Vec::new();
    for manual in &snapshot.manual_nodes {
        if manual.id.to_string() == selector {
            by_uuid.push(Candidate {
                node_ref: ConnectionNodeRef::Manual { node_id: manual.id },
                label: manual_label(manual.id, &manual.node),
            });
        }
    }
    for subscription in &snapshot.subscriptions {
        for node in &subscription.nodes {
            if node.id.to_string() == selector {
                by_uuid.push(Candidate {
                    node_ref: ConnectionNodeRef::Subscription {
                        subscription_id: subscription.id,
                        node_id: node.id,
                    },
                    label: subscription_node_label(subscription, node.id, &node.node),
                });
            }
        }
    }
    match by_uuid.len() {
        1 => return Ok(by_uuid[0].node_ref),
        count if count > 1 => return Err(ambiguous(selector, &by_uuid)),
        _ => {}
    }

    if let Some((subscription_selector, node_selector)) = selector.split_once('/') {
        let mut subscriptions: Vec<&Subscription> = snapshot
            .subscriptions
            .iter()
            .filter(|subscription| subscription.id.to_string() == subscription_selector)
            .collect();
        if subscriptions.is_empty() {
            subscriptions = snapshot
                .subscriptions
                .iter()
                .filter(|subscription| subscription.name == subscription_selector)
                .collect();
        }
        match subscriptions.len() {
            0 => {}
            1 => {
                let subscription = subscriptions[0];
                let candidates: Vec<Candidate> = subscription
                    .nodes
                    .iter()
                    .filter(|node| matches_name(&node.node, node_selector))
                    .map(|node| Candidate {
                        node_ref: ConnectionNodeRef::Subscription {
                            subscription_id: subscription.id,
                            node_id: node.id,
                        },
                        label: subscription_node_label(subscription, node.id, &node.node),
                    })
                    .collect();
                return match candidates.len() {
                    1 => Ok(candidates[0].node_ref),
                    0 => Err(CliError::Usage(format!(
                        "unknown node `{}` in subscription `{}` ({})",
                        redact_text(node_selector),
                        redact_text(&subscription.name),
                        subscription.id
                    ))),
                    _ => Err(ambiguous(selector, &candidates)),
                };
            }
            _ => {
                let labels = subscriptions
                    .iter()
                    .map(|subscription| {
                        format!("{} ({})", redact_text(&subscription.name), subscription.id)
                    })
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(CliError::Usage(format!(
                    "ambiguous subscription `{}` in selector `{}`; candidates: {labels}",
                    redact_text(subscription_selector),
                    redact_text(selector)
                )));
            }
        }
    }

    let mut candidates = manual_candidates(snapshot, selector);
    candidates.extend(subscription_node_candidates(snapshot, selector));
    match candidates.len() {
        1 => Ok(candidates[0].node_ref),
        0 => Err(CliError::Usage(format!(
            "unknown node selector `{}`",
            redact_text(selector)
        ))),
        _ => Err(ambiguous(selector, &candidates)),
    }
}

pub fn subscription<'a>(
    snapshot: &'a WorkspaceSnapshot,
    selector: &str,
) -> Result<&'a Subscription, CliError> {
    if selector.is_empty() {
        return Err(CliError::Usage("subscription selector is empty".into()));
    }

    let mut matches: Vec<&Subscription> = snapshot
        .subscriptions
        .iter()
        .filter(|subscription| subscription.id.to_string() == selector)
        .collect();
    if matches.is_empty() {
        matches = snapshot
            .subscriptions
            .iter()
            .filter(|subscription| subscription.name == selector)
            .collect();
    }
    match matches.len() {
        1 => Ok(matches[0]),
        0 => Err(CliError::Usage(format!(
            "unknown subscription selector `{}`",
            redact_text(selector)
        ))),
        _ => {
            let labels = matches
                .iter()
                .map(|subscription| {
                    format!("{} ({})", redact_text(&subscription.name), subscription.id)
                })
                .collect::<Vec<_>>()
                .join(", ");
            Err(CliError::Usage(format!(
                "ambiguous subscription selector `{}`; candidates: {labels}",
                redact_text(selector)
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_core::models::{
        AppSettings, ManualNode, RoutingRuleSet, SubscriptionNode, TransportSettings, VlessConfig,
    };
    use v2ray_rs_core::resolve::LatencySnapshot;

    use crate::output::exit_code_for;

    fn vless(remark: &str) -> ProxyNode {
        ProxyNode::Vless(VlessConfig {
            address: "node.example.net".into(),
            port: 443,
            uuid: "11111111-1111-4111-8111-111111111111".into(),
            encryption: None,
            flow: None,
            transport: TransportSettings::Tcp,
            tls: None,
            remark: Some(remark.into()),
        })
    }

    fn manual(remark: &str) -> ManualNode {
        ManualNode::new(vless(remark))
    }

    fn make_subscription(name: &str, remarks: &[&str]) -> Subscription {
        let mut subscription = Subscription::new_from_url(name, "https://sub.example.com/list");
        for remark in remarks {
            subscription
                .nodes
                .push(SubscriptionNode::new(vless(remark)));
        }
        subscription
    }

    fn snapshot(
        manual_nodes: Vec<ManualNode>,
        subscriptions: Vec<Subscription>,
    ) -> WorkspaceSnapshot {
        WorkspaceSnapshot {
            revision: 1,
            settings: AppSettings::default(),
            routing_rules: RoutingRuleSet::default(),
            presets: Vec::new(),
            subscriptions,
            manual_nodes,
            latency: LatencySnapshot::default(),
            load_errors: Vec::new(),
        }
    }

    fn usage_message(result: Result<ConnectionNodeRef, CliError>) -> String {
        let error = result.expect_err("expected selector failure");
        assert_eq!(exit_code_for(&error), 2);
        error.to_string()
    }

    #[test]
    fn selects_uuid_before_subscription_and_name_matches() {
        let manual = manual("alpha");
        let manual_id = manual.id;
        let sub = make_subscription("manual", &["alpha"]);
        let snap = snapshot(vec![manual], vec![sub]);
        let selected = node(&snap, &manual_id.to_string()).unwrap();
        assert_eq!(selected, ConnectionNodeRef::Manual { node_id: manual_id });
    }

    #[test]
    fn selects_subscription_slash_node_by_name_and_subscription_uuid() {
        let sub = make_subscription("providers", &["alpha", "beta"]);
        let sub_id = sub.id;
        let node_id = sub.nodes[1].id;
        let snap = snapshot(Vec::new(), vec![sub]);

        assert_eq!(
            node(&snap, "providers/beta").unwrap(),
            ConnectionNodeRef::Subscription {
                subscription_id: sub_id,
                node_id,
            }
        );
        assert_eq!(
            node(&snap, &format!("{sub_id}/beta")).unwrap(),
            ConnectionNodeRef::Subscription {
                subscription_id: sub_id,
                node_id,
            }
        );
    }

    #[test]
    fn selects_unique_bare_name_across_manual_and_subscription_nodes() {
        let manual_node = manual("manual-only");
        let manual_id = manual_node.id;
        let sub = make_subscription("providers", &["sub-only"]);
        let sub_id = sub.id;
        let node_id = sub.nodes[0].id;
        let snap = snapshot(vec![manual_node], vec![sub]);

        assert_eq!(
            node(&snap, "manual-only").unwrap(),
            ConnectionNodeRef::Manual { node_id: manual_id }
        );
        assert_eq!(
            node(&snap, "sub-only").unwrap(),
            ConnectionNodeRef::Subscription {
                subscription_id: sub_id,
                node_id,
            }
        );
    }

    #[test]
    fn ambiguous_bare_name_lists_safe_candidates_without_mutating() {
        let manual_node = manual("shared");
        let manual_id = manual_node.id;
        let sub = make_subscription("providers", &["shared"]);
        let sub_id = sub.id;
        let node_id = sub.nodes[0].id;
        let snap = snapshot(vec![manual_node], vec![sub]);

        let message = usage_message(node(&snap, "shared"));
        assert!(message.contains("ambiguous node selector"));
        assert!(message.contains(&format!("manual/shared ({manual_id})")));
        assert!(message.contains(&format!("providers/shared ({node_id})")));
        assert!(message.contains("candidates:"));
        assert!(!message.contains("https://"));
        assert_eq!(snap.manual_nodes.len(), 1);
        assert_eq!(snap.subscriptions[0].nodes.len(), 1);
        assert_ne!(manual_id, node_id);
        assert_ne!(sub_id, manual_id);
    }

    #[test]
    fn ambiguous_node_within_subscription_lists_candidates() {
        let sub = make_subscription("providers", &["dup", "dup"]);
        let first = sub.nodes[0].id;
        let second = sub.nodes[1].id;
        let snap = snapshot(Vec::new(), vec![sub]);

        let message = usage_message(node(&snap, "providers/dup"));
        assert!(message.contains(&format!("({first})")));
        assert!(message.contains(&format!("({second})")));
    }

    #[test]
    fn ambiguous_subscription_name_and_node_name_are_usage_errors() {
        let first = make_subscription("same", &["one"]);
        let second = make_subscription("same", &["two"]);
        let snap = snapshot(Vec::new(), vec![first, second]);

        let message = usage_message(node(&snap, "same/one"));
        assert!(message.contains("ambiguous subscription"));
        assert!(message.contains("candidates:"));

        let sub_error = subscription(&snap, "same").expect_err("ambiguous subscription name");
        assert_eq!(exit_code_for(&sub_error), 2);
        let sub_message = sub_error.to_string();
        assert!(sub_message.contains("ambiguous subscription selector"));
        assert!(sub_message.contains("candidates:"));

        let unknown = usage_message(node(&snap, "missing"));
        assert!(unknown.contains("unknown node selector"));
    }

    #[test]
    fn subscription_resolves_uuid_then_unique_name() {
        let sub = make_subscription("providers", &[]);
        let sub_id = sub.id;
        let snap = snapshot(Vec::new(), vec![sub]);

        assert_eq!(subscription(&snap, &sub_id.to_string()).unwrap().id, sub_id);
        assert_eq!(subscription(&snap, "providers").unwrap().id, sub_id);
        let error = subscription(&snap, "missing").expect_err("unknown subscription");
        assert_eq!(exit_code_for(&error), 2);
    }

    #[test]
    fn selectors_are_read_only_and_unknown_slash_reports_unknown_node() {
        let sub = make_subscription("providers", &["alpha"]);
        let snap = snapshot(Vec::new(), vec![sub]);
        let message = usage_message(node(&snap, "providers/missing"));
        assert!(message.contains("unknown node"));
        assert!(message.contains("providers"));
        assert_eq!(snap.subscriptions[0].nodes.len(), 1);
    }

    #[test]
    fn display_name_falls_back_for_unnamed_nodes_and_url_like_names_are_redacted() {
        let mut unnamed = manual("x");
        if let ProxyNode::Vless(config) = &mut unnamed.node {
            config.remark = None;
        }
        let snap = snapshot(vec![unnamed], Vec::new());
        let message = usage_message(node(&snap, "Unnamed Node"));
        assert!(message.contains("unknown node selector"));

        let first = manual("https://user:pass@example.com/path");
        let second = manual("https://user:pass@example.com/path");
        let snap = snapshot(vec![first, second], Vec::new());
        let message = usage_message(node(&snap, "https://user:pass@example.com/path"));
        assert!(message.contains("ambiguous node selector"));
        assert!(!message.contains("user:pass"));
        assert!(!message.contains("/path"));
    }
}
