use std::path::PathBuf;
use std::time::Duration;

use clap::Subcommand;
use serde_json::{Value, json};
use v2ray_rs_core::models::{
    ConnectionNodeRef, ManualNode, ProxyNode, Subscription, SubscriptionNode, SubscriptionSource,
};
use v2ray_rs_protocol::{
    AddResult, ClientError, DaemonClient, Method, MutationResult, PingReport, ProtocolError,
    RealDelayReport, SubscriptionRefreshResult, WorkspaceSnapshot,
};

use crate::output::{self, CliError};
use crate::{Args, client, select};

const SUBSCRIPTION_REFRESH_TIMEOUT: Duration = Duration::from_secs(65);
const NODE_PING_TIMEOUT: Duration = Duration::from_secs(15);
const UNNAMED_NODE: &str = "Unnamed Node";

#[derive(Debug, Subcommand)]
pub enum NodeCommand {
    /// List manual and subscription nodes.
    List,
    /// Import a proxy URI as a manual node.
    Add {
        /// Proxy URI (vless, vmess, trojan, or shadowsocks).
        uri: String,
        /// Optional node display name.
        #[arg(long)]
        remark: Option<String>,
    },
    /// Remove a node by selector.
    Rm {
        /// Node UUID, `<subscription>/<node>` selector, or unique node name.
        selector: String,
    },
    /// Enable a node by selector.
    Enable {
        /// Node UUID, `<subscription>/<node>` selector, or unique node name.
        selector: String,
    },
    /// Disable a node by selector.
    Disable {
        /// Node UUID, `<subscription>/<node>` selector, or unique node name.
        selector: String,
    },
    /// Ping a node's TCP endpoint by selector.
    Ping {
        /// Node UUID, `<subscription>/<node>` selector, or unique node name.
        selector: String,
    },
    /// Measure a node's Real Delay by selector.
    #[command(name = "real-delay")]
    RealDelay {
        /// Node UUID, `<subscription>/<node>` selector, or unique node name.
        selector: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum SubCommand {
    /// List subscriptions with redacted sources.
    List,
    /// Add a subscription from a URL or an absolute file path.
    Add {
        /// Subscription display name.
        name: String,
        /// Subscription URL (`http://` or `https://`).
        #[arg(
            value_name = "URL",
            conflicts_with = "file",
            required_unless_present = "file"
        )]
        url: Option<String>,
        /// Absolute path to a local subscription file.
        #[arg(
            long,
            value_name = "PATH",
            conflicts_with = "url",
            required_unless_present = "url"
        )]
        file: Option<PathBuf>,
    },
    /// Refresh one subscription, or all subscriptions sequentially when no selector is given.
    Refresh {
        /// Subscription UUID or unique subscription name.
        selector: Option<String>,
    },
    /// Remove a subscription by UUID or unique name.
    Rm {
        /// Subscription UUID or unique subscription name.
        selector: String,
    },
}

#[derive(Debug, Clone, Copy)]
enum NodeMutation {
    Remove,
    SetEnabled(bool),
}

pub async fn run_node(args: &Args, command: &NodeCommand) -> Result<(), CliError> {
    match command {
        NodeCommand::List => node_list(args).await,
        NodeCommand::Add { uri, remark } => node_add(args, uri, remark.as_deref()).await,
        NodeCommand::Rm { selector } => node_mutate(args, selector, NodeMutation::Remove).await,
        NodeCommand::Enable { selector } => {
            node_mutate(args, selector, NodeMutation::SetEnabled(true)).await
        }
        NodeCommand::Disable { selector } => {
            node_mutate(args, selector, NodeMutation::SetEnabled(false)).await
        }
        NodeCommand::Ping { selector } => node_ping(args, selector).await,
        NodeCommand::RealDelay { selector } => node_real_delay(args, selector).await,
    }
}

pub async fn run_sub(args: &Args, command: &SubCommand) -> Result<(), CliError> {
    match command {
        SubCommand::List => sub_list(args).await,
        SubCommand::Add { name, url, file } => {
            sub_add(args, name, url.as_deref(), file.as_deref()).await
        }
        SubCommand::Refresh { selector } => sub_refresh(args, selector.as_deref()).await,
        SubCommand::Rm { selector } => sub_remove(args, selector).await,
    }
}

fn node_display_name(node: &ProxyNode) -> String {
    let name = node
        .remark()
        .filter(|name| !name.is_empty())
        .unwrap_or(UNNAMED_NODE);
    output::redact_text(name)
}

fn manual_identity(manual: &ManualNode) -> (String, String) {
    (manual.id.to_string(), node_display_name(&manual.node))
}

fn subscription_node_identity(
    _subscription: &Subscription,
    node: &SubscriptionNode,
) -> (String, String) {
    (node.id.to_string(), node_display_name(&node.node))
}

fn manual_row(manual: &ManualNode) -> Value {
    let (id, name) = manual_identity(manual);
    json!({
        "id": id,
        "kind": "manual",
        "subscription": Value::Null,
        "subscription_id": Value::Null,
        "name": name,
        "protocol": manual.node.protocol_name(),
        "address": manual.node.address(),
        "port": manual.node.port(),
        "enabled": manual.enabled,
    })
}

fn subscription_node_row(subscription: &Subscription, node: &SubscriptionNode) -> Value {
    let (id, name) = subscription_node_identity(subscription, node);
    json!({
        "id": id,
        "kind": "subscription",
        "subscription": output::redact_text(&subscription.name),
        "subscription_id": subscription.id.to_string(),
        "name": name,
        "protocol": node.node.protocol_name(),
        "address": node.node.address(),
        "port": node.node.port(),
        "enabled": node.enabled,
    })
}

fn enabled_label(enabled: bool) -> &'static str {
    if enabled { "enabled" } else { "disabled" }
}

fn manual_line(manual: &ManualNode) -> String {
    let (id, name) = manual_identity(manual);
    format!(
        "{id}\tmanual\t-\t{name}\t{}\t{}:{}\t{}",
        manual.node.protocol_name(),
        manual.node.address(),
        manual.node.port(),
        enabled_label(manual.enabled)
    )
}

fn subscription_node_line(subscription: &Subscription, node: &SubscriptionNode) -> String {
    let (id, name) = subscription_node_identity(subscription, node);
    format!(
        "{id}\tsubscription\t{}\t{name}\t{}\t{}:{}\t{}",
        output::redact_text(&subscription.name),
        node.node.protocol_name(),
        node.node.address(),
        node.node.port(),
        enabled_label(node.enabled)
    )
}

fn node_identity(
    snapshot: &WorkspaceSnapshot,
    node_ref: ConnectionNodeRef,
) -> Option<(String, String)> {
    match node_ref {
        ConnectionNodeRef::Manual { node_id } => snapshot
            .manual_nodes
            .iter()
            .find(|manual| manual.id == node_id)
            .map(manual_identity),
        ConnectionNodeRef::Subscription {
            subscription_id,
            node_id,
        } => snapshot
            .subscriptions
            .iter()
            .find(|subscription| subscription.id == subscription_id)
            .and_then(|subscription| {
                subscription
                    .nodes
                    .iter()
                    .find(|node| node.id == node_id)
                    .map(|node| subscription_node_identity(subscription, node))
            }),
    }
}

fn emit_node_row(json: bool, manual: &ManualNode) -> Result<(), CliError> {
    output::emit(json, manual_row(manual), manual_line(manual))
}

fn emit_revision(json: bool, revision: u64) -> Result<(), CliError> {
    output::emit(
        json,
        json!({ "revision": revision }),
        format!("revision {revision}"),
    )
}

async fn node_list(args: &Args) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for manual in &snapshot.manual_nodes {
        rows.push(manual_row(manual));
        lines.push(manual_line(manual));
    }
    for subscription in &snapshot.subscriptions {
        for node in &subscription.nodes {
            rows.push(subscription_node_row(subscription, node));
            lines.push(subscription_node_line(subscription, node));
        }
    }
    output::emit(args.json, Value::Array(rows), lines.join("\n"))
}

async fn node_add(args: &Args, uri: &str, remark: Option<&str>) -> Result<(), CliError> {
    if uri.trim().is_empty() {
        return Err(CliError::Usage("proxy URI is empty".into()));
    }
    let mut client = client::connect(args).await?;
    let result: AddResult = client
        .call(Method::ManualNodeImport {
            uri: uri.to_string(),
            remark: remark.map(str::to_string),
        })
        .await?;
    let after = client::snapshot(&mut client).await?;
    let added = find_manual_node(&after, &result.id)?;
    emit_node_row(args.json, added)
}

fn find_manual_node<'a>(
    snapshot: &'a WorkspaceSnapshot,
    id: &str,
) -> Result<&'a ManualNode, CliError> {
    snapshot
        .manual_nodes
        .iter()
        .find(|node| node.id.to_string() == id)
        .ok_or_else(|| {
            CliError::Operation(
                "manual node import completed but the new node was not found in the snapshot"
                    .into(),
            )
        })
}

async fn node_mutate(args: &Args, selector: &str, mutation: NodeMutation) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let node_ref = select::node(&snapshot, selector)?;
    let method = match node_ref {
        ConnectionNodeRef::Manual { node_id } => {
            let mut manual = snapshot
                .manual_nodes
                .iter()
                .find(|manual| manual.id == node_id)
                .cloned()
                .ok_or_else(|| {
                    CliError::Operation("selected manual node is missing from the snapshot".into())
                })?;
            match mutation {
                NodeMutation::Remove => Method::ManualNodeRemove {
                    id: node_id.to_string(),
                },
                NodeMutation::SetEnabled(enabled) => {
                    manual.enabled = enabled;
                    Method::ManualNodeUpdate { node: manual }
                }
            }
        }
        ConnectionNodeRef::Subscription {
            subscription_id,
            node_id,
        } => {
            let mut subscription = snapshot
                .subscriptions
                .iter()
                .find(|subscription| subscription.id == subscription_id)
                .cloned()
                .ok_or_else(|| {
                    CliError::Operation("selected subscription is missing from the snapshot".into())
                })?;
            match mutation {
                NodeMutation::Remove => {
                    let before_len = subscription.nodes.len();
                    subscription.nodes.retain(|node| node.id != node_id);
                    if subscription.nodes.len() == before_len {
                        return Err(CliError::Operation(
                            "selected subscription node is missing from the snapshot".into(),
                        ));
                    }
                }
                NodeMutation::SetEnabled(enabled) => {
                    let node = subscription
                        .nodes
                        .iter_mut()
                        .find(|node| node.id == node_id)
                        .ok_or_else(|| {
                            CliError::Operation(
                                "selected subscription node is missing from the snapshot".into(),
                            )
                        })?;
                    node.enabled = enabled;
                }
            }
            Method::SubscriptionUpdate {
                subscription,
                expected: snapshot.revision,
            }
        }
    };
    let result: MutationResult = client.call(method).await?;
    emit_revision(args.json, result.revision)
}

async fn node_ping(args: &Args, selector: &str) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let node_ref = select::node(&snapshot, selector)?;
    let (id, name) = node_identity(&snapshot, node_ref)
        .ok_or_else(|| CliError::Operation("selected node is missing from the snapshot".into()))?;
    let report: PingReport = client
        .call_with_timeout(
            Method::ProbePing {
                nodes: vec![node_ref],
            },
            NODE_PING_TIMEOUT,
        )
        .await?;
    let latency = *report.results.first().ok_or_else(|| {
        CliError::Operation("daemon returned no ping result for the selected node".into())
    })?;
    let human = latency
        .map(|ms| format!("{ms} ms"))
        .unwrap_or_else(|| "timeout".to_string());
    output::emit(
        args.json,
        json!({
            "id": id,
            "name": name,
            "latency_ms": latency,
        }),
        human,
    )
}

fn real_delay_timeout(snapshot: &WorkspaceSnapshot) -> Duration {
    let timeout_ms = u64::from(snapshot.settings.real_delay.timeout_ms);
    Duration::from_millis(timeout_ms.saturating_add(30_000).min(120_000))
}

async fn node_real_delay(args: &Args, selector: &str) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let node_ref = select::node(&snapshot, selector)?;
    let (id, name) = node_identity(&snapshot, node_ref)
        .ok_or_else(|| CliError::Operation("selected node is missing from the snapshot".into()))?;
    let timeout = real_delay_timeout(&snapshot);
    let report: RealDelayReport = client
        .call_with_timeout(
            Method::ProbeRealDelay {
                nodes: vec![node_ref],
            },
            timeout,
        )
        .await?;
    let latency = *report.results.first().ok_or_else(|| {
        CliError::Operation("daemon returned no Real Delay result for the selected node".into())
    })?;
    let human = latency
        .map(|ms| format!("{ms} ms"))
        .unwrap_or_else(|| "timeout".to_string());
    output::emit(
        args.json,
        json!({
            "id": id,
            "name": name,
            "real_delay_ms": latency,
            "egress": report.egress,
            "verdicts": report.verdicts,
            "diagnostic": report.diagnostic,
        }),
        human,
    )
}

fn subscription_source_text(source: &SubscriptionSource) -> String {
    match source {
        SubscriptionSource::Url { url } => output::redact_text(url),
        SubscriptionSource::File { path } => output::redact_text(path),
    }
}

fn subscription_row(subscription: &Subscription) -> Value {
    json!({
        "id": subscription.id.to_string(),
        "name": output::redact_text(&subscription.name),
        "source": subscription_source_text(&subscription.source),
        "enabled": subscription.enabled,
        "node_count": subscription.nodes.len(),
        "auto_update_interval_secs": subscription.auto_update_interval_secs,
        "last_updated": subscription
            .last_updated
            .as_ref()
            .map(|updated| updated.to_rfc3339()),
    })
}

fn subscription_line(subscription: &Subscription) -> String {
    let last_updated = subscription
        .last_updated
        .as_ref()
        .map(|updated| updated.to_rfc3339())
        .unwrap_or_else(|| "-".to_string());
    format!(
        "{}\t{}\t{}\t{}\t{}\t{last_updated}",
        subscription.id,
        output::redact_text(&subscription.name),
        subscription_source_text(&subscription.source),
        enabled_label(subscription.enabled),
        subscription.nodes.len()
    )
}

async fn sub_list(args: &Args) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let rows: Vec<Value> = snapshot
        .subscriptions
        .iter()
        .map(subscription_row)
        .collect();
    let lines: Vec<String> = snapshot
        .subscriptions
        .iter()
        .map(subscription_line)
        .collect();
    output::emit(args.json, Value::Array(rows), lines.join("\n"))
}

fn validate_subscription_url(url: &str) -> Result<(), CliError> {
    let Some(rest) = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))
    else {
        return Err(CliError::Usage(
            "subscription URL must start with http:// or https://".into(),
        ));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || rest.chars().any(char::is_whitespace) {
        return Err(CliError::Usage(
            "subscription URL must include a host and no whitespace".into(),
        ));
    }
    Ok(())
}

async fn sub_add(
    args: &Args,
    name: &str,
    url: Option<&str>,
    file: Option<&std::path::Path>,
) -> Result<(), CliError> {
    let source = match (url, file) {
        (Some(url), None) => {
            validate_subscription_url(url)?;
            SubscriptionSource::Url {
                url: url.to_string(),
            }
        }
        (None, Some(path)) => {
            if !path.is_absolute() {
                return Err(CliError::Usage(format!(
                    "subscription file path must be absolute: {}",
                    path.display()
                )));
            }
            let path_text = path.to_str().ok_or_else(|| {
                CliError::Usage("subscription file path is not valid UTF-8".into())
            })?;
            SubscriptionSource::File {
                path: path_text.to_string(),
            }
        }
        _ => {
            return Err(CliError::Usage(
                "provide exactly one of a subscription URL or --file <PATH>".into(),
            ));
        }
    };

    let mut client = client::connect(args).await?;
    let result: AddResult = client
        .call(Method::SubscriptionAdd {
            name: name.to_string(),
            source,
        })
        .await?;
    let after = client::snapshot(&mut client).await?;
    let added = find_subscription(&after, &result.id)?;
    output::emit(args.json, subscription_row(added), subscription_line(added))
}

fn find_subscription<'a>(
    snapshot: &'a WorkspaceSnapshot,
    id: &str,
) -> Result<&'a Subscription, CliError> {
    snapshot
        .subscriptions
        .iter()
        .find(|subscription| subscription.id.to_string() == id)
        .ok_or_else(|| {
            CliError::Operation(
                "subscription add completed but the new subscription was not found in the snapshot"
                    .into(),
            )
        })
}

#[derive(Debug)]
struct RefreshOutput {
    rows: Vec<Value>,
    lines: Vec<String>,
}

async fn refresh_one(
    client: &mut DaemonClient,
    id: &str,
    name: &str,
    timeout: Duration,
) -> Result<(Value, String), CliError> {
    let result = client
        .call_with_timeout::<SubscriptionRefreshResult>(
            Method::SubscriptionRefresh { id: id.to_string() },
            timeout,
        )
        .await?;
    let safe_name = output::redact_text(name);
    let line = format!(
        "{id}\t{safe_name}\t{}\t{}\t{}\t{}\t{}",
        result.node_count, result.added, result.removed, result.unchanged, result.revision
    );
    let row = json!({
        "id": id,
        "name": safe_name,
        "node_count": result.node_count,
        "added": result.added,
        "removed": result.removed,
        "unchanged": result.unchanged,
        "revision": result.revision,
    });
    Ok((row, line))
}

fn requires_reconnect(error: &CliError) -> bool {
    match error {
        CliError::Client(ClientError::Timeout { .. }) => true,
        CliError::Client(ClientError::Protocol(error)) => {
            !matches!(error, ProtocolError::Remote(_))
        }
        _ => false,
    }
}

async fn sub_refresh(args: &Args, selector: Option<&str>) -> Result<(), CliError> {
    let output = sub_refresh_data(args, selector, SUBSCRIPTION_REFRESH_TIMEOUT).await?;
    output::emit(
        args.json,
        Value::Array(output.rows),
        output.lines.join("\n"),
    )
}

async fn sub_refresh_data(
    args: &Args,
    selector: Option<&str>,
    refresh_timeout: Duration,
) -> Result<RefreshOutput, CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    if let Some(selector) = selector {
        let subscription = select::subscription(&snapshot, selector)?;
        let (row, line) = refresh_one(
            &mut client,
            &subscription.id.to_string(),
            &subscription.name,
            refresh_timeout,
        )
        .await?;
        return Ok(RefreshOutput {
            rows: vec![row],
            lines: vec![line],
        });
    }

    let targets: Vec<(String, String)> = snapshot
        .subscriptions
        .iter()
        .map(|subscription| (subscription.id.to_string(), subscription.name.clone()))
        .collect();
    let total = targets.len();
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    let mut failures = Vec::new();
    let mut needs_reconnect = false;
    for (id, name) in targets {
        if needs_reconnect {
            match client::connect(args).await {
                Ok(reconnected) => {
                    client = reconnected;
                    needs_reconnect = false;
                }
                Err(error) => {
                    failures.push(format!(
                        "{} ({id}): {}",
                        output::redact_text(&name),
                        output::redact_text(&error.to_string())
                    ));
                    continue;
                }
            }
        }
        match refresh_one(&mut client, &id, &name, refresh_timeout).await {
            Ok((row, line)) => {
                rows.push(row);
                lines.push(line);
            }
            Err(error) => {
                needs_reconnect = requires_reconnect(&error);
                failures.push(format!(
                    "{} ({id}): {}",
                    output::redact_text(&name),
                    output::redact_text(&error.to_string())
                ));
            }
        }
    }
    if !failures.is_empty() {
        return Err(CliError::Operation(format!(
            "subscription refresh failed for {} of {}: {}",
            failures.len(),
            total,
            failures.join("; ")
        )));
    }
    Ok(RefreshOutput { rows, lines })
}

async fn sub_remove(args: &Args, selector: &str) -> Result<(), CliError> {
    let mut client = client::connect(args).await?;
    let snapshot = client::snapshot(&mut client).await?;
    let subscription = select::subscription(&snapshot, selector)?;
    let id = subscription.id.to_string();
    let result: MutationResult = client.call(Method::SubscriptionRemove { id }).await?;
    emit_revision(args.json, result.revision)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::io::{AsyncRead, AsyncWrite};
    use tokio::net::UnixListener;
    use tokio::sync::oneshot;
    use v2ray_rs_core::models::{AppSettings, RoutingRuleSet};
    use v2ray_rs_core::resolve::LatencySnapshot;
    use v2ray_rs_protocol::{
        ErrorBody, ErrorCode, Event, ExpectedIdentity, Frame, FrameReader, FrameWriter,
        HelloResponse, PROTOCOL_VERSION, ProtocolError, Request, Response, SubscribeResult,
        Success, WorkspaceSnapshot, split_snapshot,
    };

    use super::*;
    use crate::output::exit_code_for;
    use crate::paths;

    fn snapshot_with_two_subscriptions() -> (WorkspaceSnapshot, String, String) {
        let first = Subscription::new_from_url("first", "https://sub.example.com/a");
        let second = Subscription::new_from_url("second", "https://sub.example.com/b");
        let first_id = first.id.to_string();
        let second_id = second.id.to_string();
        let snapshot = WorkspaceSnapshot {
            revision: 3,
            settings: AppSettings::default(),
            routing_rules: RoutingRuleSet::default(),
            presets: Vec::new(),
            subscriptions: vec![first, second],
            manual_nodes: Vec::new(),
            latency: LatencySnapshot::default(),
            load_errors: Vec::new(),
        };
        (snapshot, first_id, second_id)
    }

    fn hello_for(args: &Args) -> HelloResponse {
        let resolved = paths::resolve(args).expect("resolve paths");
        let expected = ExpectedIdentity::from_paths(&resolved.paths);
        HelloResponse {
            server_version: "test".into(),
            protocol_version: PROTOCOL_VERSION,
            capabilities: vec!["events".into(), "logs".into()],
            runtime_mode: expected.runtime_mode,
            profile: expected.profile,
            directories: expected.directories,
            daemon_uid: unsafe { libc::geteuid() },
        }
    }

    async fn read_request<R: AsyncRead + Unpin>(reader: &mut FrameReader<R>) -> Request {
        match reader.read_frame().await.expect("read request frame") {
            Some(Frame::Request(request)) => request,
            other => panic!("expected request frame, got {other:?}"),
        }
    }

    async fn write_response<W: AsyncWrite + Unpin>(
        writer: &mut FrameWriter<W>,
        response: Response,
    ) {
        writer
            .write_frame(&Frame::Response(response))
            .await
            .expect("write response frame");
    }

    async fn respond_snapshot<R: AsyncRead + Unpin, W: AsyncWrite + Unpin>(
        reader: &mut FrameReader<R>,
        writer: &mut FrameWriter<W>,
        hello: HelloResponse,
        snapshot: &WorkspaceSnapshot,
    ) {
        let hello_request = read_request(reader).await;
        assert_eq!(hello_request.method_name(), "hello");
        let response =
            Response::success(hello_request.id, Success::Hello(hello)).expect("hello response");
        write_response(writer, response).await;

        let subscribe_request = read_request(reader).await;
        assert_eq!(subscribe_request.method_name(), "subscribe");
        let response = Response::success(
            subscribe_request.id,
            Success::Subscribe(SubscribeResult {
                events: true,
                logs: false,
            }),
        )
        .expect("subscribe response");
        write_response(writer, response).await;

        for part in split_snapshot(snapshot).expect("split snapshot") {
            writer
                .write_frame(&Frame::Event(Event::SnapshotPart {
                    revision: part.revision,
                    part_index: part.part_index,
                    part_count: part.part_count,
                    body: part.body,
                }))
                .await
                .expect("write snapshot part");
        }
        writer
            .write_frame(&Frame::Event(Event::SnapshotCommit {
                revision: snapshot.revision,
            }))
            .await
            .expect("write snapshot commit");

        let unsubscribe_request = read_request(reader).await;
        assert_eq!(unsubscribe_request.method_name(), "unsubscribe");
        let response = Response::success(unsubscribe_request.id, Success::Unsubscribe(()))
            .expect("unsubscribe response");
        write_response(writer, response).await;
    }

    async fn serve_selector_error(
        listener: UnixListener,
        hello: HelloResponse,
        snapshot: WorkspaceSnapshot,
    ) {
        let (stream, _) = listener.accept().await.expect("accept connection");
        let (read_half, write_half) = stream.into_split();
        let mut reader = FrameReader::new(read_half);
        let mut writer = FrameWriter::new(write_half);
        respond_snapshot(&mut reader, &mut writer, hello, &snapshot).await;

        let refresh_request = read_request(&mut reader).await;
        assert_eq!(refresh_request.method_name(), "subscription_refresh");
        let response = Response::error(
            refresh_request.id,
            Some("subscription_refresh".into()),
            ErrorBody::new(
                ErrorCode::ValidationFailed,
                "invalid subscription payload",
                json!(null),
            ),
        );
        write_response(&mut writer, response).await;
        std::future::pending::<()>().await;
    }

    async fn serve_refresh_timeout_then_success(
        listener: UnixListener,
        hello: HelloResponse,
        snapshot: WorkspaceSnapshot,
        second_id: String,
        second_done: oneshot::Sender<()>,
    ) {
        let (stream1, _) = listener.accept().await.expect("accept first connection");
        let (read_half, write_half) = stream1.into_split();
        let mut reader = FrameReader::new(read_half);
        let mut writer = FrameWriter::new(write_half);
        respond_snapshot(&mut reader, &mut writer, hello.clone(), &snapshot).await;

        let first_refresh = read_request(&mut reader).await;
        assert_eq!(first_refresh.method_name(), "subscription_refresh");
        let stall = tokio::spawn(async move {
            let _keep_open = (reader, writer);
            std::future::pending::<()>().await;
        });

        let (stream2, _) = tokio::time::timeout(Duration::from_secs(2), listener.accept())
            .await
            .expect("client must reconnect after timeout before the next target")
            .expect("accept second connection");
        let (read_half, write_half) = stream2.into_split();
        let mut reader = FrameReader::new(read_half);
        let mut writer = FrameWriter::new(write_half);

        let hello_request = read_request(&mut reader).await;
        assert_eq!(hello_request.method_name(), "hello");
        let response =
            Response::success(hello_request.id, Success::Hello(hello)).expect("hello response");
        write_response(&mut writer, response).await;

        let second_refresh = read_request(&mut reader).await;
        assert_eq!(second_refresh.method_name(), "subscription_refresh");
        match &second_refresh.method {
            Method::SubscriptionRefresh { id } => assert_eq!(id, &second_id),
            other => panic!("unexpected method: {other:?}"),
        }
        let response = Response::success(
            second_refresh.id,
            Success::SubscriptionRefresh(SubscriptionRefreshResult {
                revision: 5,
                node_count: 2,
                added: 1,
                removed: 0,
                unchanged: 1,
            }),
        )
        .expect("refresh response");
        write_response(&mut writer, response).await;
        let _ = second_done.send(());
        stall.abort();
    }

    #[test]
    fn add_lookup_uses_result_id_despite_stale_neighbor_row() {
        let target = Subscription::new_from_url("target", "https://sub.example.com/t");
        let neighbor = Subscription::new_from_url("neighbor", "https://sub.example.com/n");
        let target_id = target.id.to_string();
        let snapshot = WorkspaceSnapshot {
            revision: 9,
            settings: AppSettings::default(),
            routing_rules: RoutingRuleSet::default(),
            presets: Vec::new(),
            subscriptions: vec![neighbor, target],
            manual_nodes: Vec::new(),
            latency: LatencySnapshot::default(),
            load_errors: Vec::new(),
        };
        let found = find_subscription(&snapshot, &target_id).expect("find by result id");
        assert_eq!(found.name, "target");

        let manual_target = ManualNode::new(ProxyNode::Vless(v2ray_rs_core::models::VlessConfig {
            address: "target.example.com".into(),
            port: 443,
            uuid: "target-uuid".into(),
            encryption: None,
            flow: None,
            transport: v2ray_rs_core::models::TransportSettings::Tcp,
            tls: None,
            remark: Some("target".into()),
        }));
        let manual_neighbor =
            ManualNode::new(ProxyNode::Vless(v2ray_rs_core::models::VlessConfig {
                address: "neighbor.example.com".into(),
                port: 443,
                uuid: "neighbor-uuid".into(),
                encryption: None,
                flow: None,
                transport: v2ray_rs_core::models::TransportSettings::Tcp,
                tls: None,
                remark: Some("neighbor".into()),
            }));
        let manual_target_id = manual_target.id.to_string();
        let manual_snapshot = WorkspaceSnapshot {
            manual_nodes: vec![manual_neighbor, manual_target],
            ..snapshot
        };
        let found =
            find_manual_node(&manual_snapshot, &manual_target_id).expect("find manual by id");
        assert_eq!(found.node.address(), "target.example.com");
    }

    #[tokio::test]
    async fn sub_refresh_selector_propagates_typed_remote_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        let socket = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&socket).expect("bind socket");
        let args = crate::test_args(dir.path(), &socket);
        let hello = hello_for(&args);
        let (snapshot, _, _) = snapshot_with_two_subscriptions();
        let server = tokio::spawn(serve_selector_error(listener, hello, snapshot));

        let error = sub_refresh_data(&args, Some("first"), Duration::from_secs(1))
            .await
            .expect_err("remote validation failure must fail the command");
        assert!(matches!(
            error,
            CliError::Client(ClientError::Protocol(ProtocolError::Remote(_)))
        ));
        assert_eq!(exit_code_for(&error), 2);
        assert!(
            error.to_string().contains("invalid subscription payload"),
            "{error}"
        );
        server.abort();
    }

    #[tokio::test]
    async fn sub_refresh_all_reconnects_after_timeout_before_next_target() {
        let dir = tempfile::tempdir().expect("tempdir");
        let socket = dir.path().join("daemon.sock");
        let listener = UnixListener::bind(&socket).expect("bind socket");
        let args = crate::test_args(dir.path(), &socket);
        let hello = hello_for(&args);
        let (snapshot, _, second_id) = snapshot_with_two_subscriptions();
        let (done_tx, done_rx) = oneshot::channel();
        let server = tokio::spawn(serve_refresh_timeout_then_success(
            listener, hello, snapshot, second_id, done_tx,
        ));

        let error = tokio::time::timeout(
            Duration::from_secs(5),
            sub_refresh_data(&args, None, Duration::from_millis(200)),
        )
        .await
        .expect("refresh-all must complete")
        .expect_err("first target timed out");
        assert_eq!(exit_code_for(&error), 1);
        let message = error.to_string();
        assert!(message.contains("first"), "{message}");
        assert!(message.contains("1 of 2"), "{message}");

        tokio::time::timeout(Duration::from_secs(2), done_rx)
            .await
            .expect("second target must refresh on a new connection")
            .expect("done signal");
        server.await.expect("server task");
    }
}
