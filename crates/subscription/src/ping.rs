use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr, ToSocketAddrs};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::future::Shared;
use futures::{FutureExt, StreamExt, stream};
use thiserror::Error;
use tokio::net::TcpStream;
use tokio::sync::{Mutex, Semaphore};
use tokio::time::timeout;

use v2ray_rs_core::models::SubscriptionNode;

#[derive(Error, Debug)]
pub enum PingError {
    #[error("connection timed out")]
    Timeout,
    #[error("connection failed: {0}")]
    ConnectionFailed(#[from] std::io::Error),
}

const PING_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CONCURRENT_PINGS: usize = 50;
const MAX_CONCURRENT_DNS: usize = 16;

type ProbeFuture = Pin<Box<dyn Future<Output = Result<Duration, PingError>> + Send>>;
type DnsResolverFn =
    Arc<dyn Fn(String) -> Result<Vec<IpAddr>, std::io::Error> + Send + Sync + 'static>;
type SharedDnsFuture = Shared<Pin<Box<dyn Future<Output = Result<Vec<IpAddr>, String>> + Send>>>;
type DnsCache = Arc<Mutex<HashMap<String, SharedDnsFuture>>>;

/// Default process-wide admission gate: every `ping_nodes` call, concurrent
/// or not, shares these `MAX_CONCURRENT_PINGS` permits.
static PING_GATE: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_PINGS)));

/// Process-wide DNS lookup gate: permits move into `spawn_blocking` so a
/// caller timeout never releases a slot while `getaddrinfo` is still blocked.
static DNS_GATE: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_DNS)));

fn std_resolve_ips(host: String) -> Result<Vec<IpAddr>, std::io::Error> {
    let addrs = (host.as_str(), 0u16).to_socket_addrs()?;
    let ips: Vec<IpAddr> = addrs.map(|addr| addr.ip()).collect();
    if ips.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "hostname resolved to no addresses",
        ));
    }
    Ok(ips)
}

fn spawn_bounded_dns_lookup(
    host: String,
    dns_gate: Arc<Semaphore>,
    resolver: DnsResolverFn,
) -> SharedDnsFuture {
    let (tx, rx) = tokio::sync::oneshot::channel();
    tokio::spawn(async move {
        let result = match dns_gate.acquire_owned().await {
            Ok(permit) => tokio::task::spawn_blocking(move || {
                // Keep the permit alive until blocking DNS actually finishes.
                let _permit = permit;
                resolver(host)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|res| res.map_err(|e| e.to_string())),
            Err(_) => Err("DNS gate closed".to_string()),
        };
        let _ = tx.send(result);
    });
    async move {
        rx.await
            .map_err(|_| "DNS lookup task aborted".to_string())?
    }
    .boxed()
    .shared()
}

async fn resolve_with_cache(
    addr: &str,
    dns_gate: &Arc<Semaphore>,
    cache: Option<&DnsCache>,
    resolver: &DnsResolverFn,
    deadline: tokio::time::Instant,
) -> Result<Vec<IpAddr>, PingError> {
    if let Ok(ip) = addr.parse::<IpAddr>() {
        return Ok(vec![ip]);
    }
    let key = addr.trim().to_ascii_lowercase();
    let shared = match cache {
        Some(cache) => {
            let mut map = cache.lock().await;
            if let Some(existing) = map.get(&key) {
                existing.clone()
            } else {
                let fut = spawn_bounded_dns_lookup(
                    addr.to_owned(),
                    Arc::clone(dns_gate),
                    Arc::clone(resolver),
                );
                map.insert(key, fut.clone());
                fut
            }
        }
        None => {
            spawn_bounded_dns_lookup(addr.to_owned(), Arc::clone(dns_gate), Arc::clone(resolver))
        }
    };
    let ips = tokio::time::timeout_at(deadline, shared)
        .await
        .map_err(|_| PingError::Timeout)?
        .map_err(|msg| PingError::ConnectionFailed(std::io::Error::other(msg)))?;
    Ok(ips)
}

async fn tcp_ping_with_dns(
    addr: &str,
    port: u16,
    dns_gate: &Arc<Semaphore>,
    cache: Option<&DnsCache>,
    resolver: &DnsResolverFn,
    ping_timeout: Duration,
) -> Result<Duration, PingError> {
    let start = Instant::now();
    let deadline = tokio::time::Instant::now() + ping_timeout;
    let ips = resolve_with_cache(addr, dns_gate, cache, resolver, deadline).await?;
    let addrs: Vec<SocketAddr> = ips
        .into_iter()
        .map(|ip| SocketAddr::new(ip, port))
        .collect();
    let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
    if remaining.is_zero() {
        return Err(PingError::Timeout);
    }
    timeout(remaining, TcpStream::connect(addrs.as_slice()))
        .await
        .map_err(|_| PingError::Timeout)?
        .map_err(PingError::ConnectionFailed)?;
    Ok(start.elapsed())
}

#[cfg(test)]
pub async fn tcp_ping(addr: &str, port: u16) -> Result<Duration, PingError> {
    let resolver: DnsResolverFn = Arc::new(std_resolve_ips);
    tcp_ping_with_dns(addr, port, &DNS_GATE, None, &resolver, PING_TIMEOUT).await
}

/// Pings every node, bounded by the process-wide [`MAX_CONCURRENT_PINGS`]
/// permit gate shared by all callers. The returned future is boxed so it is
/// unconditionally `Send` and usable inside `oneshot_command`.
pub fn ping_nodes(
    nodes: &[SubscriptionNode],
) -> std::pin::Pin<Box<dyn Future<Output = Vec<Option<u64>>> + Send + '_>> {
    ping_nodes_with_gate(nodes, Arc::clone(&PING_GATE))
}

/// Pings every node through a caller-supplied admission gate, so concurrent
/// callers can share one probe budget. A permit is acquired only once a probe
/// future is polled: the stream bound keeps at most `MAX_CONCURRENT_PINGS`
/// futures in flight, and the gate bounds them further when it holds fewer
/// permits. Results are returned in input order without head-of-line blocking.
pub fn ping_nodes_with_gate(
    nodes: &[SubscriptionNode],
    gate: Arc<Semaphore>,
) -> std::pin::Pin<Box<dyn Future<Output = Vec<Option<u64>>> + Send + '_>> {
    Box::pin(async move {
        let dns_gate = Arc::clone(&DNS_GATE);
        let cache: DnsCache = Arc::new(Mutex::new(HashMap::new()));
        let resolver: DnsResolverFn = Arc::new(std_resolve_ips);
        ping_nodes_bounded(nodes, gate, move |addr, port| {
            let dns_gate = Arc::clone(&dns_gate);
            let cache = Arc::clone(&cache);
            let resolver = Arc::clone(&resolver);
            Box::pin(async move {
                tcp_ping_with_dns(
                    &addr,
                    port,
                    &dns_gate,
                    Some(&cache),
                    &resolver,
                    PING_TIMEOUT,
                )
                .await
            })
        })
        .await
    })
}

async fn ping_nodes_bounded<F>(
    nodes: &[SubscriptionNode],
    gate: Arc<Semaphore>,
    probe: F,
) -> Vec<Option<u64>>
where
    F: Fn(String, u16) -> ProbeFuture + Clone + Send,
{
    let mut results = vec![None; nodes.len()];
    let mut futs = Vec::with_capacity(nodes.len());
    for (idx, node) in nodes.iter().enumerate() {
        let addr = node.node.address().to_string();
        let port = node.node.port();
        let gate = Arc::clone(&gate);
        let probe = probe.clone();
        futs.push(async move {
            let _permit = gate.acquire().await.ok();
            let ms = if _permit.is_some() {
                probe(addr, port).await.ok().map(|d| d.as_millis() as u64)
            } else {
                None
            };
            (idx, ms)
        });
    }
    let mut stream = stream::iter(futs).buffer_unordered(MAX_CONCURRENT_PINGS);
    while let Some((idx, ms)) = stream.next().await {
        results[idx] = ms;
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use uuid::Uuid;
    use v2ray_rs_core::models::{ProxyNode, TransportSettings, VlessConfig};

    fn node() -> SubscriptionNode {
        node_with_addr("127.0.0.1")
    }

    fn node_with_addr(addr: &str) -> SubscriptionNode {
        SubscriptionNode {
            id: Uuid::new_v4(),
            node: ProxyNode::Vless(VlessConfig {
                address: addr.into(),
                port: 9,
                uuid: "550e8400-e29b-41d4-a716-446655440000".into(),
                encryption: None,
                flow: None,
                transport: TransportSettings::Tcp,
                tls: None,
                remark: None,
            }),
            enabled: true,
            last_latency_ms: None,
            last_real_delay_ms: None,
        }
    }

    #[tokio::test]
    async fn tcp_ping_dials_bare_ipv6_literal() {
        let Ok(listener) = tokio::net::TcpListener::bind("[::1]:0").await else {
            return;
        };
        let port = listener.local_addr().unwrap().port();
        tcp_ping("::1", port).await.unwrap();
    }

    #[tokio::test]
    async fn concurrent_ping_passes_share_admission_cap() {
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let probe = {
            let in_flight = Arc::clone(&in_flight);
            let peak = Arc::clone(&peak);
            move |_: String, _: u16| {
                let in_flight = Arc::clone(&in_flight);
                let peak = Arc::clone(&peak);
                let f: ProbeFuture = Box::pin(async move {
                    let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    peak.fetch_max(now, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(5)).await;
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    Ok(Duration::from_millis(1))
                });
                f
            }
        };

        let nodes: Vec<_> = (0..80).map(|_| node()).collect();
        let gate = Arc::new(Semaphore::new(MAX_CONCURRENT_PINGS));
        let (first, second) = tokio::join!(
            ping_nodes_bounded(&nodes, Arc::clone(&gate), probe.clone()),
            ping_nodes_bounded(&nodes, Arc::clone(&gate), probe)
        );

        assert_eq!(first.len(), 80);
        assert_eq!(second.len(), 80);
        assert!(first.iter().all(|r| r.is_some()));
        assert!(second.iter().all(|r| r.is_some()));
        assert!(
            peak.load(Ordering::SeqCst) <= MAX_CONCURRENT_PINGS,
            "peak in-flight {} exceeded cap {}",
            peak.load(Ordering::SeqCst),
            MAX_CONCURRENT_PINGS
        );
    }

    #[tokio::test]
    async fn buffer_unordered_avoids_head_of_line_blocking_and_preserves_order() {
        let first_done = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_fast_before_slow = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let nodes: Vec<_> = (0..40)
            .map(|i| node_with_addr(&format!("host-{i}.invalid")))
            .collect();
        let gate = Arc::new(Semaphore::new(8));
        let results = ping_nodes_bounded(&nodes, gate, {
            let first_done = Arc::clone(&first_done);
            let saw_fast_before_slow = Arc::clone(&saw_fast_before_slow);
            move |addr, _| {
                let first_done = Arc::clone(&first_done);
                let saw_fast_before_slow = Arc::clone(&saw_fast_before_slow);
                Box::pin(async move {
                    let idx: u64 = addr
                        .strip_prefix("host-")
                        .and_then(|s| s.strip_suffix(".invalid"))
                        .and_then(|s| s.parse().ok())
                        .unwrap();
                    if idx == 0 {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        first_done.store(true, Ordering::SeqCst);
                    } else {
                        tokio::time::sleep(Duration::from_millis(1)).await;
                        if !first_done.load(Ordering::SeqCst) {
                            saw_fast_before_slow.store(true, Ordering::SeqCst);
                        }
                    }
                    Ok(Duration::from_millis(idx + 1))
                })
            }
        })
        .await;

        assert!(saw_fast_before_slow.load(Ordering::SeqCst));
        assert_eq!(results, (0u64..40).map(|i| Some(i + 1)).collect::<Vec<_>>());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn stalled_dns_holds_permits_until_lookup_returns_and_deduplicates_hosts() {
        use std::sync::Condvar;
        let dns_gate = Arc::new(Semaphore::new(2));
        let cache: DnsCache = Arc::new(Mutex::new(HashMap::new()));
        let lookups = Arc::new(AtomicUsize::new(0));
        let in_flight = Arc::new(AtomicUsize::new(0));
        let peak = Arc::new(AtomicUsize::new(0));
        let release = Arc::new((std::sync::Mutex::new(false), Condvar::new()));
        let resolver: DnsResolverFn = {
            let lookups = Arc::clone(&lookups);
            let in_flight = Arc::clone(&in_flight);
            let peak = Arc::clone(&peak);
            let release = Arc::clone(&release);
            Arc::new(move |_| {
                lookups.fetch_add(1, Ordering::SeqCst);
                let now = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                let (lock, cvar) = &*release;
                let mut open = lock.lock().unwrap();
                while !*open {
                    open = cvar.wait(open).unwrap();
                }
                drop(open);
                in_flight.fetch_sub(1, Ordering::SeqCst);
                Ok(vec![IpAddr::from([127, 0, 0, 1])])
            })
        };

        let hosts = [
            "dup.example",
            "DUP.EXAMPLE",
            "other.example",
            "third.example",
        ];
        let mut results = Vec::new();
        let mut tasks = Vec::new();
        for host in hosts {
            let dns_gate = Arc::clone(&dns_gate);
            let cache = Arc::clone(&cache);
            let resolver = Arc::clone(&resolver);
            tasks.push(tokio::spawn(async move {
                let deadline = tokio::time::Instant::now() + Duration::from_millis(60);
                resolve_with_cache(host, &dns_gate, Some(&cache), &resolver, deadline).await
            }));
        }
        for task in tasks {
            results.push(task.await.unwrap());
        }

        assert!(results.iter().all(|r| matches!(r, Err(PingError::Timeout))));
        assert_eq!(dns_gate.available_permits(), 0);
        assert!(peak.load(Ordering::SeqCst) <= 2);

        {
            let (lock, cvar) = &*release;
            *lock.lock().unwrap() = true;
            cvar.notify_all();
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        while dns_gate.available_permits() < 2 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(dns_gate.available_permits(), 2);
        assert!(
            lookups.load(Ordering::SeqCst) <= 3,
            "duplicate host should be resolved once, got {}",
            lookups.load(Ordering::SeqCst)
        );
    }
}
