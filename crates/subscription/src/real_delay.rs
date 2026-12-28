//! On-demand "Real Delay" probe orchestration.
//!
//! A Real Delay probe spawns a short-lived, isolated backend instance with a
//! generated config (see [`v2ray_rs_core::config::probe`]), drives the
//! backend's own delay-test surface to measure the end-to-end latency of an
//! HTTP request **through** each candidate node, then shuts the instance down.
//!
//! v2ray-rs never implements proxy protocols itself: the dial is performed by
//! the installed backend binary.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use tokio::sync::Mutex;
use tokio::sync::oneshot;
use tokio::sync::oneshot::error::TryRecvError;

use crate::fetch::redirect_policy;
use crate::observatory::{ObservatoryClient, ObservatoryError, ObservatoryStatus};
use chrono::Utc;
use serde_json::Value;
use v2ray_rs_core::config::{
    egress_inbound_ports, generate_clash_api_secret, pick_free_loopback_ports, probe_generator_for,
    probe_tag,
};
use v2ray_rs_core::geo_probe::{AvailabilityVerdict, ServiceCheck, derive_verdict};
use v2ray_rs_core::models::{
    BackendType, EgressSample, RealDelaySettings, SubscriptionNode, VerdictRecord,
};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_process::{ProbeError, ProbeRunner};

/// At most one ephemeral probe backend may exist at a time per process, to
/// bound resource use and avoid port conflicts between concurrent sessions.
/// Both Real Delay and availability sessions take this lock, so an availability
/// request during a running session queues instead of spawning a second
/// ephemeral backend.
static REAL_DELAY_LOCK: Mutex<()> = Mutex::const_new(());

const WAIT_READY_TIMEOUT: Duration = Duration::from_secs(2);

/// IP-echo endpoint queried through each node's tunnel to observe its egress.
/// Anycast, key-less, not geo-fenced, plain-text answer (`ip=…`, `loc=…`).
const EGRESS_ECHO_URL: &str = "https://www.cloudflare.com/cdn-cgi/trace";

/// Conventional browser identity: Google serves different gate pages to
/// unidentified clients.
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";

/// Redirect hops followed for an availability check.
const REDIRECT_CAP: usize = 5;
/// Body cap for an availability check reply.
const AVAILABILITY_BODY_CAP: usize = 2 * 1024 * 1024;
/// Body cap for a Clash API delay reply.
const CLASH_API_BODY_CAP: usize = 64 * 1024;
/// Body cap for the IP-echo reply.
const EGRESS_BODY_CAP: usize = 64 * 1024;

/// Upper bound on per-node probe futures in flight at once. Shared by the
/// delay pass and the sing-box API pass so a large node list does not put
/// every node's probe in flight simultaneously.
const MAX_CONCURRENT_NODE_PROBES: usize = 8;

/// Outcome of a Real Delay session: one result per input node (in order) plus
/// an optional human-readable diagnostic for the UI to surface as a toast.
/// The egress and verdict vectors run parallel to `results`; a node without an
/// egress inbound has `None` / an empty map there.
#[derive(Debug, Clone)]
pub struct RealDelayReport {
    pub results: Vec<Option<u64>>,
    pub egress: Vec<Option<EgressSample>>,
    pub verdicts: Vec<HashMap<String, VerdictRecord>>,
    pub diagnostic: Option<String>,
}

impl RealDelayReport {
    fn failed(len: usize, diagnostic: impl Into<String>) -> Self {
        Self {
            results: vec![None; len],
            egress: vec![None; len],
            verdicts: vec![HashMap::new(); len],
            diagnostic: Some(diagnostic.into()),
        }
    }
}

/// Result from polling the observatory service.
///
/// Contains the collected delays and an optional diagnostic if the service
/// failed to respond entirely.
#[derive(Debug, Clone)]
struct ObservatoryDelaysResult {
    results: Vec<Option<u64>>,
    diagnostic: Option<String>,
}

#[derive(Debug, Clone)]
struct SingboxDelaysResult {
    results: Vec<Option<u64>>,
    diagnostic: Option<String>,
}

fn present_probe_indices(config: &Value, count: usize) -> Vec<bool> {
    let mut present = vec![false; count];
    if let Some(outbounds) = config.get("outbounds").and_then(Value::as_array) {
        for outbound in outbounds {
            if let Some(tag) = outbound.get("tag").and_then(Value::as_str)
                && let Some(idx) = parse_probe_index(tag)
                && idx < count
            {
                present[idx] = true;
            }
        }
    }
    present
}

/// Measures the Real Delay of each node through an ephemeral backend instance,
/// also observing each node's egress. No availability checks are run; use
/// [`check_node_availability`] for that.
///
/// Returns one `Option<u64>` (milliseconds) per input node, in order; `None`
/// indicates a failed or timed-out probe for that node. Total failures (the
/// backend can't start, the API never becomes reachable, or the backend lacks
/// the required delay-test surface) yield all-`None` plus a `diagnostic`.
pub async fn measure_real_delay(
    backend: BackendType,
    binary: &Path,
    nodes: &[&SubscriptionNode],
    cfg: &RealDelaySettings,
    paths: &AppPaths,
) -> RealDelayReport {
    run_probe_session(backend, binary, nodes, cfg, paths, &[]).await
}

/// Runs an availability probe: the same ephemeral session as Real Delay, plus
/// one request per built-in service per node through the node's own tunnel,
/// deriving a per-service verdict for each node.
///
/// Subject to the same single-session rule as Real Delay: the request queues
/// behind a running session and never spawns a second ephemeral backend.
pub async fn check_node_availability(
    backend: BackendType,
    binary: &Path,
    nodes: &[&SubscriptionNode],
    cfg: &RealDelaySettings,
    paths: &AppPaths,
    services: &[ServiceCheck],
) -> RealDelayReport {
    run_probe_session(backend, binary, nodes, cfg, paths, services).await
}

/// Largest number of nodes one ephemeral probe backend is asked to hold.
/// Larger subscriptions are split into sequential batches so the generated
/// config, the backend's outbound table, and its file-descriptor use stay
/// bounded.
pub const MAX_PROBE_BATCH_SIZE: usize = 64;

/// Number of sequential backend batches a probe of `node_count` nodes needs.
/// Callers use it to scale their outer timeout to the number of batches.
#[must_use]
pub fn probe_batch_count(node_count: usize) -> usize {
    node_count.div_ceil(MAX_PROBE_BATCH_SIZE)
}

struct BatchOutcome {
    report: RealDelayReport,
    cleanup_failed: bool,
}

/// A probe backend whose stop could not confirm exit, together with the config
/// file it was started with. The slot is retried before a later session may
/// spawn another backend.
struct PendingProbe {
    runner: ProbeRunner,
    _temp: tempfile::NamedTempFile,
}

static PENDING_PROBE: std::sync::Mutex<Option<PendingProbe>> = std::sync::Mutex::new(None);

fn pending_slot() -> std::sync::MutexGuard<'static, Option<PendingProbe>> {
    PENDING_PROBE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn retain_pending_probe(runner: ProbeRunner, temp: tempfile::NamedTempFile) {
    *pending_slot() = Some(PendingProbe {
        runner,
        _temp: temp,
    });
}

struct PendingReturn(Option<PendingProbe>);

impl Drop for PendingReturn {
    fn drop(&mut self) {
        if let Some(pending) = self.0.take() {
            *pending_slot() = Some(pending);
        }
    }
}

async fn cleanup_pending_probe() -> Result<(), ProbeError> {
    let Some(pending) = pending_slot().take() else {
        return Ok(());
    };
    let mut held = PendingReturn(Some(pending));
    let result = held
        .0
        .as_mut()
        .expect("pending probe present")
        .runner
        .stop()
        .await;
    if result.is_ok() {
        held.0 = None;
    }
    result
}

struct ProbeSession {
    backend: BackendType,
    binary: PathBuf,
    nodes: Vec<SubscriptionNode>,
    cfg: RealDelaySettings,
    runtime_dir: PathBuf,
    services: Vec<ServiceCheck>,
}

impl ProbeSession {
    async fn run(self, mut cancelled: oneshot::Receiver<()>) -> RealDelayReport {
        // Serialize the whole session so only one ephemeral backend runs at a
        // time, including the stop that releases its routes and ports.
        let _guard = REAL_DELAY_LOCK.lock().await;

        if let Err(e) = cleanup_pending_probe().await {
            return RealDelayReport::failed(
                self.nodes.len(),
                format!("failed to stop a previous probe backend: {e}"),
            );
        }

        let mut results = Vec::with_capacity(self.nodes.len());
        let mut egress = Vec::with_capacity(self.nodes.len());
        let mut verdicts = Vec::with_capacity(self.nodes.len());
        let mut diagnostic = None;
        let mut cleanup_failed = false;

        for batch in self.nodes.chunks(MAX_PROBE_BATCH_SIZE) {
            if cleanup_failed {
                results.extend((0..batch.len()).map(|_| None));
                egress.extend((0..batch.len()).map(|_| None));
                verdicts.extend((0..batch.len()).map(|_| HashMap::new()));
                continue;
            }
            if matches!(cancelled.try_recv(), Err(TryRecvError::Closed)) {
                break;
            }
            let outcome = run_probe_batch(&self, batch, &mut cancelled).await;
            let RealDelayReport {
                results: batch_results,
                egress: batch_egress,
                verdicts: batch_verdicts,
                diagnostic: batch_diagnostic,
            } = outcome.report;
            results.extend(batch_results);
            egress.extend(batch_egress);
            verdicts.extend(batch_verdicts);
            if outcome.cleanup_failed {
                diagnostic = batch_diagnostic;
                cleanup_failed = true;
            } else if diagnostic.is_none() {
                diagnostic = batch_diagnostic;
            }
        }

        RealDelayReport {
            results,
            egress,
            verdicts,
            diagnostic,
        }
    }
}

async fn run_probe_session(
    backend: BackendType,
    binary: &Path,
    nodes: &[&SubscriptionNode],
    cfg: &RealDelaySettings,
    paths: &AppPaths,
    services: &[ServiceCheck],
) -> RealDelayReport {
    if nodes.is_empty() {
        return RealDelayReport {
            results: Vec::new(),
            egress: Vec::new(),
            verdicts: Vec::new(),
            diagnostic: None,
        };
    }

    if let Err(e) = paths.ensure_dirs() {
        return RealDelayReport::failed(nodes.len(), format!("failed to prepare runtime dir: {e}"));
    }

    let session = ProbeSession {
        backend,
        binary: binary.to_path_buf(),
        nodes: nodes.iter().map(|node| (*node).clone()).collect(),
        cfg: cfg.clone(),
        runtime_dir: paths.runtime_dir().to_path_buf(),
        services: services.to_vec(),
    };

    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    let _cancel_tx = cancel_tx;
    let handle = tokio::spawn(session.run(cancel_rx));
    match handle.await {
        Ok(report) => report,
        Err(e) => RealDelayReport::failed(nodes.len(), format!("probe session failed: {e}")),
    }
}

async fn run_probe_batch(
    session: &ProbeSession,
    nodes: &[SubscriptionNode],
    cancelled: &mut oneshot::Receiver<()>,
) -> BatchOutcome {
    let len = nodes.len();
    if len == 0 {
        return BatchOutcome {
            report: RealDelayReport {
                results: Vec::new(),
                egress: Vec::new(),
                verdicts: Vec::new(),
                diagnostic: None,
            },
            cleanup_failed: false,
        };
    }

    let Some(generator) = probe_generator_for(session.backend) else {
        return BatchOutcome {
            report: RealDelayReport::failed(
                len,
                format!("Real Delay is not supported by {}", session.backend),
            ),
            cleanup_failed: false,
        };
    };

    let Some(ports) = pick_free_loopback_ports(len + 1) else {
        return BatchOutcome {
            report: RealDelayReport::failed(len, "could not allocate loopback probe ports"),
            cleanup_failed: false,
        };
    };
    let mut ports = ports;
    let api_port = ports.remove(0);
    let egress_ports = ports;

    let api_secret = (session.backend == BackendType::SingBox).then(generate_clash_api_secret);
    let node_refs: Vec<&SubscriptionNode> = nodes.iter().collect();
    let config = generator.generate_with_secret(
        &node_refs,
        api_port,
        &session.cfg.test_url,
        session.cfg.timeout_ms,
        &egress_ports,
        api_secret.as_deref(),
    );
    let config_json = match serde_json::to_vec_pretty(&config) {
        Ok(bytes) => bytes,
        Err(e) => {
            return BatchOutcome {
                report: RealDelayReport::failed(
                    len,
                    format!("failed to serialize probe config: {e}"),
                ),
                cleanup_failed: false,
            };
        }
    };

    let temp = match tempfile::Builder::new()
        .prefix("real-delay-")
        .suffix(".json")
        .tempfile_in(&session.runtime_dir)
    {
        Ok(mut f) => {
            use std::io::Write;
            if let Err(e) = f.write_all(&config_json) {
                return BatchOutcome {
                    report: RealDelayReport::failed(
                        len,
                        format!("failed to write probe config: {e}"),
                    ),
                    cleanup_failed: false,
                };
            }
            f
        }
        Err(e) => {
            return BatchOutcome {
                report: RealDelayReport::failed(len, format!("failed to create probe config: {e}")),
                cleanup_failed: false,
            };
        }
    };

    let mut runner = ProbeRunner::new(session.binary.clone(), temp.path().to_path_buf(), api_port);

    if let Err(e) = runner.start().await {
        return BatchOutcome {
            report: RealDelayReport::failed(len, format!("failed to start probe backend: {e}")),
            cleanup_failed: false,
        };
    }

    let report = tokio::select! {
        _ = &mut *cancelled => None,
        report = measure_with_runner(
            &mut runner,
            session,
            api_port,
            api_secret.as_deref(),
            &config,
            len,
        ) => Some(report),
    };
    let report = match report {
        Some(report) => report,
        None => RealDelayReport::failed(len, "probe session cancelled"),
    };
    let stop_result = runner.stop().await;
    finish_probe_batch(report, stop_result, runner, temp)
}

fn finish_probe_batch(
    report: RealDelayReport,
    stop_result: Result<(), ProbeError>,
    runner: ProbeRunner,
    temp: tempfile::NamedTempFile,
) -> BatchOutcome {
    match stop_result {
        Ok(()) => {
            drop(temp);
            BatchOutcome {
                report,
                cleanup_failed: false,
            }
        }
        Err(e) => {
            let len = report.results.len();
            retain_pending_probe(runner, temp);
            BatchOutcome {
                report: RealDelayReport::failed(len, format!("failed to stop probe backend: {e}")),
                cleanup_failed: true,
            }
        }
    }
}

async fn measure_with_runner(
    runner: &mut ProbeRunner,
    session: &ProbeSession,
    api_port: u16,
    api_secret: Option<&str>,
    config: &Value,
    len: usize,
) -> RealDelayReport {
    let backend = session.backend;
    let cfg = &session.cfg;
    let services = &session.services;
    if let Err(e) = runner.wait_ready(WAIT_READY_TIMEOUT).await {
        let diagnostic = match e {
            ProbeError::ApiNotReady(_) => {
                format!("Backend does not support real-delay tests ({backend} API required)")
            }
            other => format!("probe backend error: {other}"),
        };
        return RealDelayReport::failed(len, diagnostic);
    }

    // The per-node pass (egress fetch, then one availability request per
    // service) rides the same session, after the delay collection. The pass
    // is bounded: at most MAX_CONCURRENT_NODE_PROBES futures are in flight.
    let node_pass = |config: &Value, delays: &[Option<u64>]| {
        let ports = egress_inbound_ports(config);
        let timeout = Duration::from_millis(u64::from(cfg.timeout_ms));
        let services: Vec<ServiceCheck> = services.to_vec();
        let delays = delays.to_vec();
        run_bounded(
            MAX_CONCURRENT_NODE_PROBES,
            (0..len).map(move |i| {
                let services = services.clone();
                let port = ports.get(&i).copied();
                // A failed delay leaves the outbound unusable, so egress is
                // only observed for nodes that answered the latency probe.
                let detect_egress = delays.get(i).copied().flatten().is_some();
                async move {
                    match port {
                        Some(port) => {
                            probe_node_extras(port, &services, timeout, detect_egress).await
                        }
                        None => (None, HashMap::new()),
                    }
                }
            }),
        )
    };

    let present = present_probe_indices(config, len);
    match backend {
        BackendType::SingBox => {
            let singbox = singbox_delays(
                api_port,
                &present,
                &cfg.test_url,
                cfg.timeout_ms,
                api_secret,
            )
            .await;
            let extras = node_pass(config, &singbox.results).await;
            finalize_report(singbox.results, extras, singbox.diagnostic)
        }
        BackendType::Xray => {
            let obs_result =
                observatory_delays(BackendType::Xray, api_port, &present, cfg.timeout_ms).await;
            let extras = node_pass(config, &obs_result.results).await;
            finalize_report(obs_result.results, extras, obs_result.diagnostic)
        }
        BackendType::V2ray => {
            let obs_result =
                observatory_delays(BackendType::V2ray, api_port, &present, cfg.timeout_ms).await;
            let extras = node_pass(config, &obs_result.results).await;
            finalize_report(obs_result.results, extras, obs_result.diagnostic)
        }
    }
}

/// Polls the backend observatory over one reused gRPC channel.
async fn observatory_delays(
    backend: BackendType,
    api_port: u16,
    present: &[bool],
    timeout_ms: u32,
) -> ObservatoryDelaysResult {
    let client: Arc<tokio::sync::Mutex<Option<ObservatoryClient>>> = Arc::new(Mutex::new(None));
    let query = move || {
        let client = Arc::clone(&client);
        async move {
            let mut guard = client.lock().await;
            if guard.is_none() {
                let connected = match backend {
                    BackendType::Xray => ObservatoryClient::connect_xray(api_port).await,
                    _ => ObservatoryClient::connect_v2ray(api_port).await,
                };
                *guard = Some(connected?);
            }
            let result = guard
                .as_mut()
                .expect("client was just connected")
                .query()
                .await;
            if result.is_err() {
                *guard = None;
            }
            result
        }
    };
    observatory_delays_with_query(present, timeout_ms, query).await
}

/// Assembles the session report from the delay results and the per-node
/// egress/verdict extras.
fn finalize_report(
    results: Vec<Option<u64>>,
    extras: Vec<(Option<EgressSample>, HashMap<String, VerdictRecord>)>,
    diagnostic: Option<String>,
) -> RealDelayReport {
    let mut egress = Vec::with_capacity(extras.len());
    let mut verdicts = Vec::with_capacity(extras.len());
    for (sample, verdict_map) in extras {
        egress.push(sample);
        verdicts.push(verdict_map);
    }
    RealDelayReport {
        results,
        egress,
        verdicts,
        diagnostic,
    }
}

/// Runs the per-node HTTP pass through the node's loopback inbound: one
/// IP-echo request to observe the egress, then one availability request per
/// service. A transport failure yields an unknown verdict, never blocked.
async fn probe_node_extras(
    port: u16,
    services: &[ServiceCheck],
    timeout: Duration,
    detect_egress: bool,
) -> (Option<EgressSample>, HashMap<String, VerdictRecord>) {
    let Some(client) = node_proxy_client(port, timeout) else {
        return (None, HashMap::new());
    };
    let egress = if detect_egress {
        fetch_egress(&client, EGRESS_ECHO_URL).await
    } else {
        None
    };
    let mut verdicts = HashMap::with_capacity(services.len());
    for check in services {
        verdicts.insert(check.id.to_string(), check_service(&client, check).await);
    }
    (egress, verdicts)
}

/// Builds an HTTP client that sends all traffic, including HTTPS, through the
/// node's loopback proxy inbound on `port`. Ambient proxy variables are ignored
/// so the host environment cannot divert a probe around the node.
fn node_proxy_client(port: u16, timeout: Duration) -> Option<reqwest::Client> {
    let proxy = reqwest::Proxy::all(format!("http://127.0.0.1:{port}")).ok()?;
    reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .user_agent(BROWSER_USER_AGENT)
        .redirect(redirect_policy(REDIRECT_CAP))
        .timeout(timeout)
        .build()
        .ok()
}

/// Reads the response body in chunks, capped at `cap` bytes.
async fn fetch_capped(
    response: &mut reqwest::Response,
    cap: usize,
) -> Result<String, reqwest::Error> {
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if bytes.len() + chunk.len() > cap {
            let remaining = cap - bytes.len();
            bytes.extend_from_slice(&chunk[..remaining]);
            break;
        }
        bytes.extend_from_slice(&chunk);
        if bytes.len() >= cap {
            break;
        }
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// Observes the node's egress through its tunnel. Any failure (timeout,
/// non-200, unparseable body) yields `None` and leaves any previous sample
/// intact — the caller simply does not record a new one.
async fn fetch_egress(client: &reqwest::Client, echo_url: &str) -> Option<EgressSample> {
    let mut response = client.get(echo_url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let body = fetch_capped(&mut response, EGRESS_BODY_CAP).await.ok()?;
    let mut address = None;
    let mut location = None;
    for line in body.lines() {
        if let Some(value) = line.strip_prefix("ip=") {
            address = Some(value.trim().to_string());
        } else if let Some(value) = line.strip_prefix("loc=") {
            location = Some(value.trim().to_string());
        }
    }
    let address = address.filter(|a| !a.is_empty())?;
    let location = location.filter(|l| !l.is_empty())?;
    Some(EgressSample {
        address,
        location,
        checked_at: Utc::now(),
    })
}

/// Runs one service check through the node's tunnel and derives the verdict
/// from the final URL and body of the redirect chain. Transport failure maps
/// to [`AvailabilityVerdict::Unknown`], never `blocked`.
async fn check_service(client: &reqwest::Client, check: &ServiceCheck) -> VerdictRecord {
    let checked_at = Utc::now();
    let reply = async {
        let mut response = client.get(check.url).send().await?;
        let status = response.status().as_u16();
        let final_url = response.url().to_string();
        let body = fetch_capped(&mut response, AVAILABILITY_BODY_CAP).await?;
        Ok::<_, reqwest::Error>((final_url, status, body))
    };
    let result = match reply.await {
        Ok((final_url, status, body)) => derive_verdict(check, &final_url, status, &body),
        Err(_) => AvailabilityVerdict::Unknown,
    };
    VerdictRecord { result, checked_at }
}

/// Issues parallel `GET /proxies/{tag}/delay` requests against the sing-box
/// Clash API and collects per-node results, skipping omitted indices.
async fn singbox_delays(
    api_port: u16,
    present: &[bool],
    test_url: &str,
    timeout_ms: u32,
    api_secret: Option<&str>,
) -> SingboxDelaysResult {
    let count = present.len();
    let client = match reqwest::Client::builder().no_proxy().build() {
        Ok(c) => c,
        Err(err) => {
            return SingboxDelaysResult {
                results: vec![None; count],
                diagnostic: Some(format!(
                    "failed to initialize sing-box Clash API client: {err}"
                )),
            };
        }
    };
    let encoded_url = utf8_percent_encode(test_url, NON_ALPHANUMERIC).to_string();
    // Allow the backend's own per-probe timeout to elapse before we give up.
    let request_timeout = Duration::from_millis(u64::from(timeout_ms).saturating_add(3000));
    let api_secret = api_secret.map(str::to_owned);

    let futures = present.iter().copied().enumerate().map(|(i, is_present)| {
        let client = client.clone();
        let api_secret = api_secret.clone();
        let url = format!(
            "http://127.0.0.1:{api_port}/proxies/{tag}/delay?url={encoded_url}&timeout={timeout_ms}",
            tag = probe_tag(i),
        );
        async move {
            if !is_present {
                return None;
            }
            Some(query_singbox_delay(&client, &url, request_timeout, api_secret.as_deref()).await)
        }
    });
    let outcomes = run_bounded(MAX_CONCURRENT_NODE_PROBES, futures).await;
    let mut results = Vec::with_capacity(count);
    let mut queried = 0usize;
    let mut errors = 0usize;
    let mut first_error = None;
    for outcome in outcomes {
        match outcome {
            None => results.push(None),
            Some(Ok(delay)) => {
                queried += 1;
                results.push(Some(delay));
            }
            Some(Err(err)) => {
                queried += 1;
                errors += 1;
                if first_error.is_none() {
                    first_error = Some(err);
                }
                results.push(None);
            }
        }
    }
    let diagnostic = if queried > 0 && errors == queried {
        first_error
            .map(|err| format!("sing-box Clash API failed for all {queried} probed node(s): {err}"))
    } else {
        None
    };
    SingboxDelaysResult {
        results,
        diagnostic,
    }
}

/// Polls per-item futures with at most `limit` in flight, returning results
/// in input order.
async fn run_bounded<I, F, T>(limit: usize, items: I) -> Vec<T>
where
    I: IntoIterator<Item = F>,
    F: Future<Output = T>,
{
    use futures::StreamExt;
    futures::stream::iter(items).buffered(limit).collect().await
}

async fn query_singbox_delay(
    client: &reqwest::Client,
    url: &str,
    timeout: Duration,
    api_secret: Option<&str>,
) -> Result<u64, String> {
    let mut req = client.get(url).timeout(timeout);
    if let Some(secret) = api_secret.filter(|s| !s.is_empty()) {
        req = req.bearer_auth(secret);
    }
    let mut response = req.send().await.map_err(|e| e.without_url().to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status().as_u16()));
    }
    let text = fetch_capped(&mut response, CLASH_API_BODY_CAP)
        .await
        .map_err(|e| e.without_url().to_string())?;
    let body: serde_json::Value =
        serde_json::from_str(&text).map_err(|e| format!("invalid JSON response: {e}"))?;
    body.get("delay")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "missing delay field in response".to_string())
}

/// Parses "probe-<idx>" tag suffix to extract the node index.
fn parse_probe_index(tag: &str) -> Option<usize> {
    tag.strip_prefix(v2ray_rs_core::config::PROBE_TAG_PREFIX)
        .and_then(|suffix| suffix.parse::<usize>().ok())
}

/// Internal version of observatory_delays that accepts a query function for testing.
///
/// This function polls the observatory repeatedly until either:
/// - All expected probe tags have results
/// - The deadline expires
///
/// Returns an `ObservatoryDelaysResult` with results and an optional diagnostic.
/// A diagnostic is produced only if:
/// - Zero results were collected
/// - At least one gRPC error occurred during polling
async fn observatory_delays_with_query<F, Fut>(
    present: &[bool],
    timeout_ms: u32,
    query_fn: F,
) -> ObservatoryDelaysResult
where
    F: Fn() -> Fut + Send + Sync,
    Fut: std::future::Future<Output = Result<Vec<ObservatoryStatus>, ObservatoryError>> + Send,
{
    let count = present.len();
    let deadline = tokio::time::Instant::now()
        + Duration::from_millis(u64::from(timeout_ms).saturating_add(1500).max(2000));
    let poll_interval = Duration::from_millis(300);

    let mut results: Vec<Option<u64>> = vec![None; count];
    let mut settled: Vec<bool> = present.iter().map(|&is_present| !is_present).collect();
    let mut had_grpc_error = false;

    if settled.iter().all(|seen| *seen) {
        return ObservatoryDelaysResult {
            results,
            diagnostic: None,
        };
    }

    loop {
        let query_result = match tokio::time::timeout_at(deadline, query_fn()).await {
            Ok(result) => result,
            Err(_) => {
                had_grpc_error = true;
                break;
            }
        };

        match query_result {
            Ok(statuses) => {
                for status in &statuses {
                    if let Some(idx) = parse_probe_index(&status.outbound_tag)
                        && idx < count
                    {
                        // A later poll can report the same outbound as not
                        // alive after an earlier successful probe; keep the
                        // delay already observed in this session instead of
                        // discarding it.
                        if status.delay_ms.is_some() {
                            results[idx] = status.delay_ms;
                        }
                        settled[idx] = true;
                    }
                }
                // A dead node reports "not alive" without a delay, so any
                // reported status settles it; waiting for delays alone would
                // poll a dead batch until the deadline.
                if settled.iter().all(|seen| *seen) {
                    break;
                }
            }
            Err(_) => {
                // gRPC not ready yet, continue polling
                had_grpc_error = true;
            }
        }

        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }

        tokio::time::sleep_until((now + poll_interval).min(deadline)).await;
    }

    // Produce diagnostic if we got zero results and had gRPC errors
    let diagnostic = if results.iter().all(|r| r.is_none()) && had_grpc_error {
        Some(
            "Observatory service did not respond — the backend may not support ObservatoryService"
                .to_string(),
        )
    } else {
        None
    };

    ObservatoryDelaysResult {
        results,
        diagnostic,
    }
}

#[cfg(test)]
mod availability_tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener as TokioListener;

    /// A canned response from the stub proxy: status code and body.
    type Canned = (u16, &'static str);

    fn http_response(status: u16, body: &str) -> String {
        let reason = match status {
            200 => "OK",
            302 => "Found",
            403 => "Forbidden",
            404 => "Not Found",
            _ => "Unknown",
        };
        format!(
            "HTTP/1.1 {status} {reason}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        )
    }

    /// Spawns a stub HTTP proxy that answers every request with the next canned
    /// response in sequence, repeating the last one; `None` answers nothing
    /// (the client times out). Returns its loopback port.
    async fn spawn_stub_proxy(responses: Vec<Option<Canned>>) -> u16 {
        let listener = TokioListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let cursor = std::sync::Arc::new(StdMutex::new(0usize));
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let responses = responses.clone();
                let cursor = cursor.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let _ = socket.read(&mut buf).await;
                    let answer = {
                        let mut idx = cursor.lock().unwrap();
                        let answer = responses
                            .get(*idx)
                            .copied()
                            .flatten()
                            .or(responses.last().copied().flatten());
                        *idx = (*idx + 1).min(responses.len().saturating_sub(1));
                        answer
                    };
                    if let Some((status, body)) = answer {
                        let wire = http_response(status, body);
                        let _ = socket.write_all(wire.as_bytes()).await;
                        let _ = socket.flush().await;
                    }
                    // Dropping the socket without answering hangs the client
                    // into its timeout.
                });
            }
        });
        port
    }

    fn stub_check(url: String) -> ServiceCheck {
        ServiceCheck {
            id: "stub",
            name: "Stub",
            url: Box::leak(url.into_boxed_str()),
            blocked_url_markers: &["location=unsupported"],
            blocked_body_markers: &["not available in your country"],
        }
    }

    fn stub_client(port: u16, timeout_ms: u64) -> reqwest::Client {
        node_proxy_client(port, Duration::from_millis(timeout_ms)).unwrap()
    }

    #[tokio::test]
    async fn check_service_passes_on_unmarked_body() {
        let port = spawn_stub_proxy(vec![Some((200, "sign-in page"))]).await;
        let check = stub_check(format!("http://127.0.0.1:{port}/check"));
        let client = stub_client(port, 2000);
        let record = check_service(&client, &check).await;
        assert_eq!(record.result, AvailabilityVerdict::Available);
    }

    #[tokio::test]
    async fn check_service_redirect_chain_evaluated_at_final_url() {
        // The gate semantics live in derive_verdict: the final URL of the
        // chain, not the first hop, is what is matched.
        let check = stub_check("http://127.0.0.1:1/check".into());
        let verdict = derive_verdict(
            &check,
            "http://example.test/?location=unsupported",
            200,
            "sign-in page",
        );
        assert_eq!(verdict, AvailabilityVerdict::Blocked);
        let first_hop_only = derive_verdict(&check, "http://example.test/", 200, "sign-in page");
        assert_eq!(first_hop_only, AvailabilityVerdict::Available);
    }

    #[tokio::test]
    async fn check_service_blocked_on_refusal_body() {
        let port = spawn_stub_proxy(vec![Some((
            200,
            "Sorry, this service is not available in your country.",
        ))])
        .await;
        let check = stub_check(format!("http://127.0.0.1:{port}/check"));
        let client = stub_client(port, 2000);
        let record = check_service(&client, &check).await;
        assert_eq!(record.result, AvailabilityVerdict::Blocked);
    }

    #[tokio::test]
    async fn check_service_timeout_is_unknown() {
        // The stub accepts the connection but never answers.
        let port = spawn_stub_proxy(vec![None]).await;
        let check = stub_check(format!("http://127.0.0.1:{port}/check"));
        let client = stub_client(port, 400);
        let record = check_service(&client, &check).await;
        assert_eq!(record.result, AvailabilityVerdict::Unknown);
    }

    #[tokio::test]
    async fn check_service_non_200_final_status_is_unknown() {
        let port = spawn_stub_proxy(vec![Some((403, "blocked"))]).await;
        let check = stub_check(format!("http://127.0.0.1:{port}/check"));
        let client = stub_client(port, 2000);
        let record = check_service(&client, &check).await;
        assert_eq!(record.result, AvailabilityVerdict::Unknown);
    }

    #[tokio::test]
    async fn fetch_egress_parses_ip_and_loc() {
        let port = spawn_stub_proxy(vec![Some((200, "fl=1\nip=2001:db8::1\nloc=AT\n"))]).await;
        let client = stub_client(port, 2000);
        let sample = fetch_egress(&client, &format!("http://127.0.0.1:{port}/trace"))
            .await
            .expect("sample parsed");
        assert_eq!(sample.address, "2001:db8::1");
        assert_eq!(sample.location, "AT");
    }

    #[tokio::test]
    async fn fetch_egress_none_on_non_200() {
        let port = spawn_stub_proxy(vec![Some((404, "nope"))]).await;
        let client = stub_client(port, 2000);
        assert!(
            fetch_egress(&client, &format!("http://127.0.0.1:{port}/trace"))
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn fetch_egress_none_on_malformed_body() {
        let port = spawn_stub_proxy(vec![Some((200, "hello world\nno keys here"))]).await;
        let client = stub_client(port, 2000);
        assert!(
            fetch_egress(&client, &format!("http://127.0.0.1:{port}/trace"))
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn fetch_egress_none_on_timeout() {
        let port = spawn_stub_proxy(vec![None]).await;
        let client = stub_client(port, 400);
        assert!(
            fetch_egress(&client, &format!("http://127.0.0.1:{port}/trace"))
                .await
                .is_none()
        );
    }

    /// Accepts one connection, reports its request line, and closes without a
    /// response. The request line shows whether a probe used the proxy at all.
    async fn spawn_capture_proxy() -> (u16, tokio::sync::oneshot::Receiver<String>) {
        let listener = TokioListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            if let Ok((mut socket, _)) = listener.accept().await {
                let mut buf = vec![0u8; 4096];
                let read = socket.read(&mut buf).await.unwrap_or(0);
                let line = String::from_utf8_lossy(&buf[..read])
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .to_string();
                let _ = tx.send(line);
            }
        });
        (port, rx)
    }

    #[tokio::test]
    async fn failed_delay_skips_egress_probe() {
        let (port, rx) = spawn_capture_proxy().await;
        let (egress, verdicts) =
            probe_node_extras(port, &[], Duration::from_millis(500), false).await;
        assert!(egress.is_none());
        assert!(verdicts.is_empty());
        assert!(
            tokio::time::timeout(Duration::from_millis(250), rx)
                .await
                .is_err(),
            "a failed delay node must not send an egress request"
        );
    }

    #[test]
    fn node_proxy_client_ignores_ambient_proxy_env() {
        const CHILD: &str = "V2RAY_RS_PROBE_PROXY_ENV_CHILD";
        if std::env::var_os(CHILD).is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "real_delay::availability_tests::node_proxy_client_ignores_ambient_proxy_env",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env(CHILD, "1")
                .env("HTTP_PROXY", "http://127.0.0.1:9")
                .env("HTTPS_PROXY", "http://127.0.0.1:9")
                .env("ALL_PROXY", "http://127.0.0.1:9")
                .env("NO_PROXY", "*")
                .status()
                .unwrap();
            assert!(status.success(), "ambient proxy env leaked a probe");
            return;
        }

        let _ = rustls::crypto::ring::default_provider().install_default();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async {
                let (port, rx) = spawn_capture_proxy().await;
                let client = node_proxy_client(port, Duration::from_millis(500)).unwrap();
                let _ = client.get("https://egress.invalid/trace").send().await;
                let line = tokio::time::timeout(Duration::from_secs(2), rx)
                    .await
                    .expect("proxy saw no request")
                    .unwrap();
                assert!(
                    line.starts_with("CONNECT egress.invalid:443"),
                    "HTTPS must tunnel through the node inbound: {line}"
                );
            });
    }

    #[test]
    fn finalize_report_keeps_delay_results_despite_failed_egress() {
        let results = vec![Some(120), None];
        let extras = vec![(None, HashMap::new()), (None, HashMap::new())];
        let report = finalize_report(results.clone(), extras, None);
        assert_eq!(report.results, results);
        assert!(report.egress.iter().all(|e| e.is_none()));
        assert!(report.verdicts.iter().all(|v| v.is_empty()));
        assert_eq!(report.results.len(), report.egress.len());
        assert_eq!(report.results.len(), report.verdicts.len());
    }

    #[tokio::test]
    async fn availability_session_queues_behind_a_running_session() {
        // Hold the shared session lock, as a running Real Delay session would.
        let guard = REAL_DELAY_LOCK.lock().await;

        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(v2ray_rs_core::profile::AppProfile::Test, dir.path());
        let node = SubscriptionNode::new(v2ray_rs_core::models::ProxyNode::Shadowsocks(
            v2ray_rs_core::models::ShadowsocksConfig {
                address: "ss.example.com".into(),
                port: 8388,
                method: "aes-256-gcm".into(),
                password: "pw".into(),
                remark: None,
            },
        ));

        let task = tokio::spawn(async move {
            let binary = Path::new("/nonexistent/v2ray");
            let nodes = [&node];
            check_node_availability(
                BackendType::V2ray,
                binary,
                &nodes,
                &RealDelaySettings::default(),
                &paths,
                &[],
            )
            .await
        });

        tokio::time::sleep(Duration::from_millis(150)).await;
        assert!(
            !task.is_finished(),
            "availability probe must queue while a session holds the lock"
        );

        drop(guard);
        let report = tokio::time::timeout(Duration::from_secs(5), task)
            .await
            .expect("probe completes after the lock is released")
            .expect("no join error");
        // It proceeded to the (failing) session instead of spawning a second
        // backend concurrently.
        assert!(report.diagnostic.is_some());
    }

    #[tokio::test]
    async fn cancelled_session_keeps_slot_until_backend_is_reaped() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(v2ray_rs_core::profile::AppProfile::Test, dir.path());
        let binary = dir.path().join("fake-backend");
        std::fs::write(
            &binary,
            "#!/bin/sh\ntrap '' TERM\necho $$ > \"$0.pid\"\nwhile :; do sleep 1; done\n",
        )
        .unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let pid_file = dir.path().join("fake-backend.pid");

        let node = SubscriptionNode::new(v2ray_rs_core::models::ProxyNode::Shadowsocks(
            v2ray_rs_core::models::ShadowsocksConfig {
                address: "ss.example.com".into(),
                port: 8388,
                method: "aes-256-gcm".into(),
                password: "pw".into(),
                remark: None,
            },
        ));

        let task = tokio::spawn(async move {
            measure_real_delay(
                BackendType::Xray,
                &binary,
                &[&node],
                &RealDelaySettings::default(),
                &paths,
            )
            .await
        });

        let wait_until = tokio::time::Instant::now() + Duration::from_secs(2);
        let pid = loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse::<i32>()
            {
                break pid;
            }
            assert!(
                tokio::time::Instant::now() < wait_until,
                "fixture backend never wrote its pid"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };

        task.abort();

        let started = tokio::time::Instant::now();
        let guard = REAL_DELAY_LOCK.lock().await;
        let held = started.elapsed();
        assert!(
            held >= Duration::from_millis(4500),
            "probe slot released before the backend was reaped: held {held:?}"
        );

        let alive = unsafe { libc::kill(pid, 0) };
        assert_eq!(alive, -1, "backend pid {pid} still exists");
        let err = std::io::Error::last_os_error();
        assert_eq!(
            err.raw_os_error(),
            Some(libc::ESRCH),
            "unexpected kill errno: {err}"
        );
        drop(guard);
    }

    fn probe_process_reaped(pid: i32) -> bool {
        let alive = unsafe { libc::kill(pid, 0) };
        alive == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
    }

    fn test_node() -> SubscriptionNode {
        SubscriptionNode::new(v2ray_rs_core::models::ProxyNode::Shadowsocks(
            v2ray_rs_core::models::ShadowsocksConfig {
                address: "ss.example.com".into(),
                port: 8388,
                method: "aes-256-gcm".into(),
                password: "pw".into(),
                remark: None,
            },
        ))
    }

    async fn start_sleeper_probe(
        dir: &std::path::Path,
    ) -> (ProbeRunner, tempfile::NamedTempFile, i32) {
        use std::os::unix::fs::PermissionsExt;

        let binary = dir.join("fake-backend");
        std::fs::write(&binary, "#!/bin/sh\necho $$ > \"$0.pid\"\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();
        let temp = tempfile::Builder::new()
            .prefix("real-delay-")
            .suffix(".json")
            .tempfile_in(dir)
            .unwrap();
        let mut runner = ProbeRunner::new(binary.clone(), temp.path().to_path_buf(), 1);
        runner.start().await.unwrap();

        let pid_file = dir.join("fake-backend.pid");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        let pid = loop {
            if let Ok(text) = std::fs::read_to_string(&pid_file)
                && let Ok(pid) = text.trim().parse::<i32>()
            {
                break pid;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "fake backend never wrote its pid"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        (runner, temp, pid)
    }

    #[tokio::test]
    async fn failed_stop_retains_probe_until_cleanup_retry() {
        let dir = tempfile::tempdir().unwrap();
        let guard = REAL_DELAY_LOCK.lock().await;
        let (runner, temp, pid) = start_sleeper_probe(dir.path()).await;
        let temp_path = temp.path().to_path_buf();
        let report = finalize_report(vec![Some(42)], vec![(None, HashMap::new())], None);
        let stop_err = ProbeError::Wait(std::io::Error::other("injected cleanup failure"));

        let outcome = finish_probe_batch(report, Err(stop_err), runner, temp);
        assert!(outcome.cleanup_failed);
        assert_eq!(outcome.report.results, vec![None]);
        assert!(
            outcome
                .report
                .diagnostic
                .unwrap()
                .contains("failed to stop probe backend")
        );
        assert!(
            pending_slot().is_some(),
            "failed stop must retain the probe"
        );
        assert!(
            temp_path.exists(),
            "failed stop must retain the config temp file"
        );
        assert!(!probe_process_reaped(pid));

        cleanup_pending_probe().await.unwrap();
        assert!(pending_slot().is_none());
        assert!(!temp_path.exists(), "cleanup must drop the temp config");
        assert!(probe_process_reaped(pid));
        drop(guard);
    }

    #[tokio::test]
    async fn next_session_retries_cleanup_before_spawning() {
        let dir = tempfile::tempdir().unwrap();
        let guard = REAL_DELAY_LOCK.lock().await;
        let (runner, temp, pid) = start_sleeper_probe(dir.path()).await;
        let temp_path = temp.path().to_path_buf();
        let report = finalize_report(vec![Some(42)], vec![(None, HashMap::new())], None);
        let stop_err = ProbeError::Wait(std::io::Error::other("injected cleanup failure"));
        let outcome = finish_probe_batch(report, Err(stop_err), runner, temp);
        assert!(outcome.cleanup_failed);
        drop(guard);

        let marker = dir.path().join("second-started");
        let binary = dir.path().join("second-backend");
        std::fs::write(
            &binary,
            format!("#!/bin/sh\necho started > '{}'\nexit 0\n", marker.display()),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&binary, std::fs::Permissions::from_mode(0o755)).unwrap();

        let paths = AppPaths::for_profile_in(v2ray_rs_core::profile::AppProfile::Test, dir.path());
        let node = test_node();
        let report = measure_real_delay(
            BackendType::Xray,
            &binary,
            &[&node],
            &RealDelaySettings::default(),
            &paths,
        )
        .await;

        assert!(
            marker.exists(),
            "next session must run after the pending probe is reaped"
        );
        assert!(pending_slot().is_none());
        assert!(!temp_path.exists());
        assert!(probe_process_reaped(pid));
        assert!(
            report
                .diagnostic
                .as_deref()
                .is_some_and(|d| d.contains("probe backend")),
            "unexpected diagnostic: {:?}",
            report.diagnostic
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Once;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener as TokioListener;

    fn install_crypto_provider() {
        static RUSTLS_PROVIDER: Once = Once::new();
        RUSTLS_PROVIDER.call_once(|| {
            let _ = rustls::crypto::ring::default_provider().install_default();
        });
    }

    /// Minimal mock Clash API: for `GET /proxies/probe-<i>/delay`, returns the
    /// i-th canned response when authorized with `expected_secret` (if set).
    async fn spawn_mock_clash(
        responses: Vec<Option<u64>>,
        expected_secret: Option<&'static str>,
    ) -> u16 {
        let listener = TokioListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let Ok((mut socket, _)) = listener.accept().await else {
                    break;
                };
                let responses = responses.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 2048];
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let authorized = match expected_secret {
                        Some(secret) => req.lines().any(|line| {
                            line.strip_prefix("authorization: ")
                                .or_else(|| line.strip_prefix("Authorization: "))
                                .is_some_and(|v| v.trim() == format!("Bearer {secret}"))
                        }),
                        None => true,
                    };
                    if !authorized {
                        let body = "{\"message\":\"unauthorized\"}";
                        let response = format!(
                            "HTTP/1.1 401 Unauthorized\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            body.len(),
                            body
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        let _ = socket.flush().await;
                        return;
                    }
                    let first_line = req.lines().next().unwrap_or("");
                    let idx = first_line
                        .split_whitespace()
                        .nth(1)
                        .and_then(|path| path.strip_prefix("/proxies/probe-"))
                        .and_then(|rest| rest.split('/').next())
                        .and_then(|num| num.parse::<usize>().ok());

                    let response = match idx.and_then(|i| responses.get(i).copied()) {
                        Some(Some(delay)) => {
                            let body = format!("{{\"delay\":{delay}}}");
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        }
                        _ => {
                            let body = "{\"message\":\"timeout\"}";
                            format!(
                                "HTTP/1.1 408 Request Timeout\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                                body.len(),
                                body
                            )
                        }
                    };
                    let _ = socket.write_all(response.as_bytes()).await;
                    let _ = socket.flush().await;
                });
            }
        });
        port
    }

    #[tokio::test]
    async fn singbox_delays_success_and_partial_failures() {
        install_crypto_provider();
        let port = spawn_mock_clash(vec![Some(120), None, Some(248)], Some("test-secret")).await;
        let present = [true, true, true];
        let outcome = singbox_delays(
            port,
            &present,
            "https://www.gstatic.com/generate_204",
            5000,
            Some("test-secret"),
        )
        .await;
        assert_eq!(outcome.results, vec![Some(120), None, Some(248)]);
        assert!(outcome.diagnostic.is_none());

        let unauth_outcome = singbox_delays(
            port,
            &present,
            "https://www.gstatic.com/generate_204",
            5000,
            None,
        )
        .await;
        assert_eq!(unauth_outcome.results, vec![None, None, None]);
        assert!(unauth_outcome.diagnostic.is_some());
    }

    #[tokio::test]
    async fn singbox_delays_all_failures_when_server_absent() {
        install_crypto_provider();
        // Bind and immediately drop to get a dead port.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);

        let present = [true, true];
        let outcome = singbox_delays(
            port,
            &present,
            "https://www.gstatic.com/generate_204",
            200,
            Some("secret"),
        )
        .await;
        assert_eq!(outcome.results, vec![None, None]);
        assert!(outcome.diagnostic.is_some());
    }

    #[tokio::test]
    async fn singbox_delays_skips_omitted_indices_and_surfaces_total_api_failure() {
        install_crypto_provider();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen_paths = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let paths_task = Arc::clone(&seen_paths);
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                let seen_paths = Arc::clone(&paths_task);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]);
                    if let Some(first_line) = req.lines().next() {
                        let path = first_line
                            .split_whitespace()
                            .nth(1)
                            .unwrap_or("")
                            .to_owned();
                        seen_paths.lock().unwrap().push(path);
                    }
                    let body = r#"{"delay":77}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.flush().await;
                });
            }
        });

        let present = [false, true];
        let outcome = singbox_delays(
            port,
            &present,
            "https://www.gstatic.com/generate_204",
            2000,
            None,
        )
        .await;
        assert_eq!(outcome.results, vec![None, Some(77)]);
        assert!(outcome.diagnostic.is_none());
        let recorded = seen_paths.lock().unwrap();
        assert_eq!(recorded.len(), 1);
        assert!(recorded[0].contains("/proxies/probe-1/delay"));
        assert!(!recorded.iter().any(|p| p.contains("probe-0")));
    }

    #[tokio::test]
    async fn probe_batch_count_rounds_up() {
        assert_eq!(probe_batch_count(0), 0);
        assert_eq!(probe_batch_count(1), 1);
        assert_eq!(probe_batch_count(MAX_PROBE_BATCH_SIZE), 1);
        assert_eq!(probe_batch_count(MAX_PROBE_BATCH_SIZE + 1), 2);
        assert_eq!(probe_batch_count(500), 8);
    }

    #[tokio::test]
    async fn measure_real_delay_empty_nodes() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(v2ray_rs_core::profile::AppProfile::Test, dir.path());
        let report = measure_real_delay(
            BackendType::SingBox,
            Path::new("/nonexistent/sing-box"),
            &[],
            &RealDelaySettings::default(),
            &paths,
        )
        .await;
        assert!(report.results.is_empty());
        assert!(report.diagnostic.is_none());
    }

    #[tokio::test]
    async fn measure_real_delay_unsupported_backend() {
        let dir = tempfile::tempdir().unwrap();
        let paths = AppPaths::for_profile_in(v2ray_rs_core::profile::AppProfile::Test, dir.path());
        let node = SubscriptionNode::new(v2ray_rs_core::models::ProxyNode::Shadowsocks(
            v2ray_rs_core::models::ShadowsocksConfig {
                address: "ss.example.com".into(),
                port: 8388,
                method: "aes-256-gcm".into(),
                password: "pw".into(),
                remark: None,
            },
        ));
        let report = measure_real_delay(
            BackendType::V2ray,
            Path::new("/nonexistent/v2ray"),
            &[&node],
            &RealDelaySettings::default(),
            &paths,
        )
        .await;
        assert_eq!(report.results, vec![None]);
        assert!(report.diagnostic.is_some());
    }

    #[test]
    fn test_parse_probe_index() {
        // Valid probe tags
        assert_eq!(parse_probe_index("probe-0"), Some(0));
        assert_eq!(parse_probe_index("probe-5"), Some(5));
        assert_eq!(parse_probe_index("probe-123"), Some(123));

        // Invalid probe tags
        assert_eq!(parse_probe_index("other"), None);
        assert_eq!(parse_probe_index("probe-abc"), None);
        assert_eq!(parse_probe_index("probe--1"), None);
        assert_eq!(parse_probe_index("probe-"), None);
        assert_eq!(parse_probe_index("xprobe-0"), None);
        assert_eq!(parse_probe_index(""), None);
    }

    #[test]
    fn test_map_observatory_results() {
        use crate::observatory::ObservatoryStatus;

        // Helper function similar to the one in observatory_delays
        fn map_observatory_results(
            statuses: &[ObservatoryStatus],
            count: usize,
        ) -> Vec<Option<u64>> {
            let mut results = vec![None; count];
            for status in statuses {
                if let Some(idx) = parse_probe_index(&status.outbound_tag)
                    && idx < count
                {
                    results[idx] = status.delay_ms;
                }
            }
            results
        }

        // All successful
        let statuses = vec![
            ObservatoryStatus {
                outbound_tag: "probe-0".to_string(),
                delay_ms: Some(150),
                alive: true,
                last_error: None,
            },
            ObservatoryStatus {
                outbound_tag: "probe-1".to_string(),
                delay_ms: Some(300),
                alive: true,
                last_error: None,
            },
            ObservatoryStatus {
                outbound_tag: "probe-2".to_string(),
                delay_ms: Some(200),
                alive: true,
                last_error: None,
            },
        ];
        let results = map_observatory_results(&statuses, 3);
        assert_eq!(results, vec![Some(150), Some(300), Some(200)]);

        // Partial success (some nodes missing)
        let statuses = vec![
            ObservatoryStatus {
                outbound_tag: "probe-0".to_string(),
                delay_ms: Some(150),
                alive: true,
                last_error: None,
            },
            // probe-1 is missing
            ObservatoryStatus {
                outbound_tag: "probe-2".to_string(),
                delay_ms: Some(200),
                alive: true,
                last_error: None,
            },
        ];
        let results = map_observatory_results(&statuses, 3);
        assert_eq!(results, vec![Some(150), None, Some(200)]);

        // Unknown tags ignored
        let statuses = vec![
            ObservatoryStatus {
                outbound_tag: "probe-0".to_string(),
                delay_ms: Some(150),
                alive: true,
                last_error: None,
            },
            ObservatoryStatus {
                outbound_tag: "other-tag".to_string(),
                delay_ms: Some(300),
                alive: true,
                last_error: None,
            },
            ObservatoryStatus {
                outbound_tag: "probe-2".to_string(),
                delay_ms: Some(200),
                alive: true,
                last_error: None,
            },
        ];
        let results = map_observatory_results(&statuses, 3);
        assert_eq!(results, vec![Some(150), None, Some(200)]);

        // Mixed alive/dead nodes
        let statuses = vec![
            ObservatoryStatus {
                outbound_tag: "probe-0".to_string(),
                delay_ms: Some(150),
                alive: true,
                last_error: None,
            },
            ObservatoryStatus {
                outbound_tag: "probe-1".to_string(),
                delay_ms: None, // Dead node
                alive: false,
                last_error: Some("connection refused".to_string()),
            },
            ObservatoryStatus {
                outbound_tag: "probe-2".to_string(),
                delay_ms: Some(200),
                alive: true,
                last_error: None,
            },
        ];
        let results = map_observatory_results(&statuses, 3);
        assert_eq!(results, vec![Some(150), None, Some(200)]);

        // Index out of bounds ignored
        let statuses = vec![
            ObservatoryStatus {
                outbound_tag: "probe-0".to_string(),
                delay_ms: Some(150),
                alive: true,
                last_error: None,
            },
            ObservatoryStatus {
                outbound_tag: "probe-5".to_string(), // Out of bounds for count=3
                delay_ms: Some(300),
                alive: true,
                last_error: None,
            },
            ObservatoryStatus {
                outbound_tag: "probe-2".to_string(),
                delay_ms: Some(200),
                alive: true,
                last_error: None,
            },
        ];
        let results = map_observatory_results(&statuses, 3);
        assert_eq!(results, vec![Some(150), None, Some(200)]);
    }

    #[tokio::test]
    async fn observatory_delays_full_success() {
        // Mock that returns all results on first query
        use std::sync::atomic::{AtomicUsize, Ordering};
        let call_count = std::sync::Arc::new(AtomicUsize::new(0));
        let cc = call_count.clone();
        let query_fn = move || {
            let cc = cc.clone();
            async move {
                cc.fetch_add(1, Ordering::SeqCst);
                Ok(vec![
                    ObservatoryStatus {
                        outbound_tag: "probe-0".to_string(),
                        delay_ms: Some(150),
                        alive: true,
                        last_error: None,
                    },
                    ObservatoryStatus {
                        outbound_tag: "probe-1".to_string(),
                        delay_ms: Some(300),
                        alive: true,
                        last_error: None,
                    },
                    ObservatoryStatus {
                        outbound_tag: "probe-2".to_string(),
                        delay_ms: Some(200),
                        alive: true,
                        last_error: None,
                    },
                ])
            }
        };

        let result = observatory_delays_with_query(&[true, true, true], 5000, query_fn).await;
        assert_eq!(result.results, vec![Some(150), Some(300), Some(200)]);
        assert!(result.diagnostic.is_none());
        assert_eq!(call_count.load(Ordering::SeqCst), 1); // Should stop after first successful query
    }

    #[tokio::test]
    async fn observatory_delays_partial_success() {
        // Mock that returns partial results on first query, then completes
        use std::sync::atomic::{AtomicUsize, Ordering};
        let call_count = std::sync::Arc::new(AtomicUsize::new(0));
        let cc = call_count.clone();
        let query_fn = move || {
            let cc = cc.clone();
            async move {
                let c = cc.fetch_add(1, Ordering::SeqCst) + 1;
                if c == 1 {
                    // First query: only probe-0 and probe-2 have results
                    Ok(vec![
                        ObservatoryStatus {
                            outbound_tag: "probe-0".to_string(),
                            delay_ms: Some(150),
                            alive: true,
                            last_error: None,
                        },
                        ObservatoryStatus {
                            outbound_tag: "probe-2".to_string(),
                            delay_ms: Some(200),
                            alive: true,
                            last_error: None,
                        },
                    ])
                } else {
                    // Second query: probe-1 arrives
                    Ok(vec![
                        ObservatoryStatus {
                            outbound_tag: "probe-0".to_string(),
                            delay_ms: Some(150),
                            alive: true,
                            last_error: None,
                        },
                        ObservatoryStatus {
                            outbound_tag: "probe-1".to_string(),
                            delay_ms: Some(300),
                            alive: true,
                            last_error: None,
                        },
                        ObservatoryStatus {
                            outbound_tag: "probe-2".to_string(),
                            delay_ms: Some(200),
                            alive: true,
                            last_error: None,
                        },
                    ])
                }
            }
        };

        let result = observatory_delays_with_query(&[true, true, true], 5000, query_fn).await;
        assert_eq!(result.results, vec![Some(150), Some(300), Some(200)]);
        assert!(result.diagnostic.is_none());
        assert!(call_count.load(Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn observatory_delays_keep_delay_observed_in_earlier_poll() {
        // v2ray reports a sub-millisecond average as zero and can later report
        // the same outbound as dead. The observed delay must survive.
        use std::sync::atomic::{AtomicUsize, Ordering};
        let call_count = std::sync::Arc::new(AtomicUsize::new(0));
        let cc = call_count.clone();
        let query_fn = move || {
            let cc = cc.clone();
            async move {
                let c = cc.fetch_add(1, Ordering::SeqCst) + 1;
                if c == 1 {
                    Ok(vec![ObservatoryStatus {
                        outbound_tag: "probe-0".to_string(),
                        delay_ms: Some(0),
                        alive: true,
                        last_error: None,
                    }])
                } else {
                    Ok(vec![
                        ObservatoryStatus {
                            outbound_tag: "probe-0".to_string(),
                            delay_ms: None,
                            alive: true,
                            last_error: None,
                        },
                        ObservatoryStatus {
                            outbound_tag: "probe-1".to_string(),
                            delay_ms: None,
                            alive: false,
                            last_error: None,
                        },
                    ])
                }
            }
        };

        let result = observatory_delays_with_query(&[true, true], 5000, query_fn).await;
        assert_eq!(result.results, vec![Some(0), None]);
        assert!(result.diagnostic.is_none());
        assert!(call_count.load(Ordering::SeqCst) >= 2);
    }

    #[tokio::test]
    async fn observatory_delays_all_timeout_no_results() {
        // Mock that always fails with a connection error
        let query_fn = || async move {
            Err(ObservatoryError::from_status(tonic::Status::unavailable(
                "connection refused",
            )))
        };

        let result = observatory_delays_with_query(&[true, true, true], 5000, query_fn).await;
        assert_eq!(result.results, vec![None, None, None]);
        assert!(result.diagnostic.is_some());
        assert!(
            result
                .diagnostic
                .unwrap()
                .contains("Observatory service did not respond")
        );
    }

    #[tokio::test]
    async fn observatory_delays_grpc_error_with_partial_results() {
        // Mock that fails first few times, then returns partial results
        use std::sync::atomic::{AtomicUsize, Ordering};
        let call_count = std::sync::Arc::new(AtomicUsize::new(0));
        let cc = call_count.clone();
        let query_fn = move || {
            let cc = cc.clone();
            async move {
                let c = cc.fetch_add(1, Ordering::SeqCst) + 1;
                if c < 3 {
                    Err(ObservatoryError::from_status(tonic::Status::unavailable(
                        "connection refused",
                    )))
                } else {
                    // Eventually return some results
                    Ok(vec![
                        ObservatoryStatus {
                            outbound_tag: "probe-0".to_string(),
                            delay_ms: Some(150),
                            alive: true,
                            last_error: None,
                        },
                        // probe-1 and probe-2 never arrive
                    ])
                }
            }
        };

        let result = observatory_delays_with_query(&[true, true, true], 5000, query_fn).await;
        assert_eq!(result.results, vec![Some(150), None, None]);
        // No diagnostic because we got at least one result
        assert!(result.diagnostic.is_none());
    }

    #[tokio::test]
    async fn observatory_delays_immediate_completion() {
        // Mock that returns all results immediately (even faster than poll interval)
        use std::sync::atomic::{AtomicUsize, Ordering};
        let call_count = std::sync::Arc::new(AtomicUsize::new(0));
        let cc = call_count.clone();
        let query_fn = move || {
            let cc = cc.clone();
            async move {
                cc.fetch_add(1, Ordering::SeqCst);
                Ok(vec![
                    ObservatoryStatus {
                        outbound_tag: "probe-0".to_string(),
                        delay_ms: Some(100),
                        alive: true,
                        last_error: None,
                    },
                    ObservatoryStatus {
                        outbound_tag: "probe-1".to_string(),
                        delay_ms: Some(200),
                        alive: true,
                        last_error: None,
                    },
                ])
            }
        };

        let result = observatory_delays_with_query(&[true, true], 100, query_fn).await;
        assert_eq!(result.results, vec![Some(100), Some(200)]);
        assert!(result.diagnostic.is_none());
        assert_eq!(call_count.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn observatory_delays_exit_early_when_all_nodes_report_dead() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let call_count = std::sync::Arc::new(AtomicUsize::new(0));
        let cc = call_count.clone();
        let query_fn = move || {
            let cc = cc.clone();
            async move {
                cc.fetch_add(1, Ordering::SeqCst);
                Ok(vec![
                    ObservatoryStatus {
                        outbound_tag: "probe-0".to_string(),
                        delay_ms: None,
                        alive: false,
                        last_error: Some("refused".into()),
                    },
                    ObservatoryStatus {
                        outbound_tag: "probe-1".to_string(),
                        delay_ms: None,
                        alive: false,
                        last_error: Some("timeout".into()),
                    },
                ])
            }
        };

        let start = std::time::Instant::now();
        let result = observatory_delays_with_query(&[true, true], 5000, query_fn).await;

        assert_eq!(result.results, vec![None, None]);
        assert_eq!(call_count.load(Ordering::SeqCst), 1);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn observatory_delays_skips_omitted_indices_and_exits_early() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let call_count = Arc::new(AtomicUsize::new(0));
        let cc = Arc::clone(&call_count);
        let query_fn = move || {
            let cc = Arc::clone(&cc);
            async move {
                cc.fetch_add(1, Ordering::SeqCst);
                Ok(vec![
                    ObservatoryStatus {
                        outbound_tag: "probe-1".to_string(),
                        delay_ms: Some(50),
                        alive: true,
                        last_error: None,
                    },
                    ObservatoryStatus {
                        outbound_tag: "probe-2".to_string(),
                        delay_ms: None,
                        alive: false,
                        last_error: Some("timeout".into()),
                    },
                ])
            }
        };

        let start = std::time::Instant::now();
        let result = observatory_delays_with_query(&[false, true, true], 5000, query_fn).await;
        assert_eq!(result.results, vec![None, Some(50), None]);
        assert!(result.diagnostic.is_none());
        assert_eq!(call_count.load(Ordering::SeqCst), 1);
        assert!(start.elapsed() < Duration::from_secs(2));
    }

    #[tokio::test]
    async fn observatory_delays_minimum_deadline_guard() {
        // Test that even with a tiny timeout, we get at least 2 seconds of polling
        use std::time::Instant;

        let start = Instant::now();
        let query_fn = || async move {
            Err(ObservatoryError::from_status(tonic::Status::unavailable(
                "connection refused",
            )))
        };

        // Use a very small timeout (10ms) - should still poll for at least 2 seconds
        let result = observatory_delays_with_query(&[true, true], 10, query_fn).await;
        let elapsed = start.elapsed();

        assert_eq!(result.results, vec![None, None]);
        assert!(result.diagnostic.is_some());
        assert!(
            elapsed.as_millis() >= 1900,
            "Minimum deadline guard failed: elapsed only {}ms",
            elapsed.as_millis()
        );
    }

    #[tokio::test]
    async fn poll_past_the_deadline_is_cut() {
        let start = tokio::time::Instant::now();
        let query_fn = || async {
            tokio::time::sleep(Duration::from_secs(6)).await;
            Ok::<Vec<ObservatoryStatus>, ObservatoryError>(Vec::new())
        };

        let result = observatory_delays_with_query(&[true], 301, query_fn).await;
        let elapsed = start.elapsed();

        assert_eq!(result.results, vec![None]);
        assert!(
            elapsed < Duration::from_millis(2900),
            "poll was not cut at the deadline: elapsed {}ms",
            elapsed.as_millis()
        );
    }

    #[tokio::test]
    async fn poll_sleep_is_clamped_to_the_deadline() {
        let start = tokio::time::Instant::now();
        let query_fn = || async { Ok::<Vec<ObservatoryStatus>, ObservatoryError>(Vec::new()) };

        let result = observatory_delays_with_query(&[true], 301, query_fn).await;
        let elapsed = start.elapsed();

        assert_eq!(result.results, vec![None]);
        assert!(
            elapsed < Duration::from_millis(2100),
            "sleep overran the deadline: elapsed {}ms",
            elapsed.as_millis()
        );
    }
}

#[cfg(test)]
mod concurrency_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn bounded_pass_caps_peak_in_flight_and_keeps_order() {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let futures = (0..200).map(|i| {
            let in_flight = Arc::clone(&in_flight);
            let peak = Arc::clone(&peak);
            async move {
                let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
                in_flight.fetch_sub(1, Ordering::SeqCst);
                i
            }
        });
        let results = run_bounded(MAX_CONCURRENT_NODE_PROBES, futures).await;
        assert_eq!(results, (0..200).collect::<Vec<_>>());
        assert!(
            peak.load(Ordering::SeqCst) <= MAX_CONCURRENT_NODE_PROBES,
            "peak in-flight {} exceeded cap {}",
            peak.load(Ordering::SeqCst),
            MAX_CONCURRENT_NODE_PROBES
        );
    }
}
