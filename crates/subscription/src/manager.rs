use std::sync::Arc;

use futures::{StreamExt, stream};
use thiserror::Error;
use tokio::sync::Semaphore;
use uuid::Uuid;
use v2ray_rs_core::models::{Subscription, SubscriptionSource};
use v2ray_rs_core::workspace::WorkspaceStore;

use crate::fetch::{
    CONNECT_TIMEOUT, PublicTargetsResolver, REDIRECT_CAP, REQUEST_TIMEOUT, USER_AGENT,
    redirect_policy,
};
use crate::update::{self, UpdateError, UpdateResult, same_connection};

const MAX_CONCURRENT_REFRESHES: usize = 4;

pub async fn commit_refreshed_subscription(
    store: &WorkspaceStore,
    fetched: Subscription,
    expected_source: SubscriptionSource,
) -> Result<(usize, Arc<Vec<Subscription>>), String> {
    let count = fetched.nodes.len();
    let sub_id = fetched.id;
    let receipt = store.enqueue_guarded_refresh_subscriptions(move |subscriptions| {
        let Some(slot) = subscriptions.iter_mut().find(|s| s.id == sub_id) else {
            return Err("Subscription source changed during the refresh".to_string());
        };
        if slot.source != expected_source {
            return Err("Subscription source changed during the refresh".to_string());
        }
        let Subscription {
            mut nodes,
            last_updated,
            imported_profile,
            ..
        } = fetched;
        for node in &mut nodes {
            if let Some(existing) = slot
                .nodes
                .iter()
                .find(|old| old.id == node.id && same_connection(&old.node, &node.node))
            {
                node.enabled = existing.enabled;
                node.last_latency_ms = existing.last_latency_ms;
                node.last_real_delay_ms = existing.last_real_delay_ms;
            }
        }
        slot.nodes = nodes;
        slot.last_updated = last_updated;
        slot.imported_profile = imported_profile;
        Ok(count)
    });
    match receipt.await {
        Ok(Ok(Ok(pair))) => Ok(pair),
        Ok(Ok(Err(err))) => Err(err),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("workspace writer stopped".to_string()),
    }
}

/// Process-wide default admission gate shared by all `SubscriptionService`
/// instances so separate services cannot exceed `MAX_CONCURRENT_REFRESHES`.
static REFRESH_GATE: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(MAX_CONCURRENT_REFRESHES)));

/// Builds the subscription HTTP client. Production builds attach
/// [`PublicTargetsResolver`] so a rebinding DNS answer fails at connect time;
/// loopback fixtures opt out explicitly via `allow_private_targets`.
fn client_builder(allow_private_targets: bool) -> reqwest::ClientBuilder {
    let builder = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(REQUEST_TIMEOUT)
        .user_agent(USER_AGENT)
        .redirect(redirect_policy(REDIRECT_CAP));
    if allow_private_targets {
        builder
    } else {
        builder.dns_resolver(PublicTargetsResolver::new())
    }
}

#[derive(Debug, Clone)]
pub struct SubscriptionImportOutcome {
    pub subscription: Subscription,
    pub result: UpdateResult,
}

#[derive(Debug, Error)]
pub enum SubscriptionError {
    #[error("subscription client initialization failed: {0}")]
    ClientInit(String),
    #[error("update failed: {0}")]
    Update(#[from] UpdateError),
}

#[derive(Clone)]
pub struct SubscriptionService {
    client: Option<reqwest::Client>,
    client_error: Option<String>,
    /// Shared admission for every refresh entry point. Clones of the service
    /// hold the same permits, so overlapping `refresh`, `add_and_fetch`, and
    /// `refresh_all_overdue` calls never exceed `MAX_CONCURRENT_REFRESHES`
    /// concurrent updates in total.
    refresh_gate: Arc<Semaphore>,
    #[cfg(any(test, feature = "test-utils"))]
    allow_private_targets: bool,
}

impl Default for SubscriptionService {
    fn default() -> Self {
        Self::new()
    }
}

impl SubscriptionService {
    /// Production constructor. The HTTP client enforces the public-target
    /// policy on initial URLs (in `fetch_with_client`) and on every
    /// DNS-resolved socket address; loopback-only fixtures must use
    /// [`SubscriptionService::new_allowing_private_targets`].
    pub fn new() -> Self {
        Self::build(client_builder(false).build(), false)
    }

    /// Test-only constructor for loopback HTTP fixtures. The client drops the
    /// DNS-answer filter so `127.0.0.1` servers are reachable; every caller
    /// here is an explicit fixture opt-in.
    #[cfg(any(test, feature = "test-utils"))]
    pub fn new_allowing_private_targets() -> Self {
        Self::build(client_builder(true).build(), true)
    }

    fn build(client: Result<reqwest::Client, reqwest::Error>, _allow: bool) -> Self {
        let refresh_gate = Arc::clone(&REFRESH_GATE);

        match client {
            Ok(client) => Self {
                client: Some(client),
                client_error: None,
                refresh_gate,
                #[cfg(any(test, feature = "test-utils"))]
                allow_private_targets: _allow,
            },
            Err(err) => {
                log::error!("subscription HTTP client init: {err}");
                Self {
                    client: None,
                    client_error: Some(err.to_string()),
                    refresh_gate,
                    #[cfg(any(test, feature = "test-utils"))]
                    allow_private_targets: _allow,
                }
            }
        }
    }

    fn client(&self) -> Result<&reqwest::Client, SubscriptionError> {
        self.client.as_ref().ok_or_else(|| {
            SubscriptionError::ClientInit(
                self.client_error
                    .clone()
                    .unwrap_or_else(|| "HTTP client unavailable".into()),
            )
        })
    }

    pub async fn add_and_fetch(
        &self,
        name: String,
        source: SubscriptionSource,
    ) -> Result<SubscriptionImportOutcome, SubscriptionError> {
        let _permit = self.refresh_gate.acquire().await.ok();
        let client = self.client()?;
        let mut sub = match source {
            SubscriptionSource::Url { url } => Subscription::new_from_url(name, url),
            SubscriptionSource::File { path } => Subscription::new_from_file(name, path),
        };
        #[cfg(any(test, feature = "test-utils"))]
        let result = if self.allow_private_targets {
            update::update_subscription_allow_private(client, &mut sub).await?
        } else {
            update::update_subscription(client, &mut sub).await?
        };
        #[cfg(not(any(test, feature = "test-utils")))]
        let result = update::update_subscription(client, &mut sub).await?;

        Ok(SubscriptionImportOutcome {
            subscription: sub,
            result,
        })
    }

    pub async fn refresh(
        &self,
        mut sub: Subscription,
    ) -> Result<(Subscription, UpdateResult), SubscriptionError> {
        let _permit = self.refresh_gate.acquire().await.ok();
        let client = self.client()?;
        #[cfg(any(test, feature = "test-utils"))]
        let result = if self.allow_private_targets {
            update::update_subscription_allow_private(client, &mut sub).await?
        } else {
            update::update_subscription(client, &mut sub).await?
        };
        #[cfg(not(any(test, feature = "test-utils")))]
        let result = update::update_subscription(client, &mut sub).await?;

        Ok((sub, result))
    }

    pub async fn refresh_all_overdue(
        &self,
        subscriptions: Vec<Subscription>,
        global_interval_secs: u64,
    ) -> Vec<(
        Uuid,
        Result<(Subscription, UpdateResult), SubscriptionError>,
    )> {
        let now = chrono::Utc::now();
        let overdue: Vec<_> = subscriptions
            .into_iter()
            .filter(|s| s.enabled)
            .filter(|sub| {
                let interval = sub
                    .auto_update_interval_secs
                    .unwrap_or(global_interval_secs);

                match sub.last_updated {
                    Some(last) => {
                        let elapsed = (now - last).num_seconds().max(0) as u64;
                        elapsed >= interval
                    }
                    None => true,
                }
            })
            .collect();

        if overdue.is_empty() {
            return Vec::new();
        }

        if let Some(err) = &self.client_error {
            return overdue
                .into_iter()
                .map(|sub| (sub.id, Err(SubscriptionError::ClientInit(err.clone()))))
                .collect();
        }

        stream::iter(overdue.into_iter().map(|sub| {
            let svc = self.clone();
            async move {
                let id = sub.id;
                let result = svc.refresh(sub).await;
                (id, result)
            }
        }))
        .buffer_unordered(MAX_CONCURRENT_REFRESHES)
        .collect()
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_refresh_admission() {
        let service = SubscriptionService::new();
        let clone = service.clone();
        assert!(Arc::ptr_eq(&service.refresh_gate, &clone.refresh_gate));
        assert_eq!(
            service.refresh_gate.available_permits(),
            MAX_CONCURRENT_REFRESHES
        );
    }

    #[test]
    fn separate_services_share_process_wide_refresh_gate() {
        let first = SubscriptionService::new();
        let second = SubscriptionService::new();
        assert!(Arc::ptr_eq(&first.refresh_gate, &second.refresh_gate));
    }

    #[tokio::test]
    async fn production_client_ignores_ambient_http_proxy() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::process::{Command, Stdio};
        use std::sync::atomic::{AtomicUsize, Ordering};

        const CHILD_ENV: &str = "V2RAY_RS_NO_PROXY_CHILD";
        const TARGET_ENV: &str = "V2RAY_RS_NO_PROXY_TARGET";
        if let Some(target_url) = std::env::var_os(TARGET_ENV)
            && std::env::var_os(CHILD_ENV).is_some()
        {
            let _ = rustls::crypto::ring::default_provider().install_default();
            let target_url = target_url.to_string_lossy().into_owned();
            let prod = SubscriptionService::new();
            let _ = prod
                .add_and_fetch(
                    "prod".into(),
                    SubscriptionSource::Url {
                        url: "http://127.0.0.1:9/sub".into(),
                    },
                )
                .await;
            let fixture = SubscriptionService::new_allowing_private_targets();
            let outcome = fixture
                .add_and_fetch(
                    "fixture".into(),
                    SubscriptionSource::Url { url: target_url },
                )
                .await
                .expect("direct loopback fetch succeeds ignoring ambient proxy");
            assert_eq!(outcome.subscription.nodes.len(), 1);
            return;
        }

        let proxy_hits = Arc::new(AtomicUsize::new(0));
        let proxy_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy_addr = proxy_listener.local_addr().unwrap();
        proxy_listener.set_nonblocking(true).unwrap();
        let proxy_stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let proxy_thread = std::thread::spawn({
            let proxy_hits = Arc::clone(&proxy_hits);
            let proxy_stop = Arc::clone(&proxy_stop);
            move || {
                while !proxy_stop.load(Ordering::SeqCst) {
                    if let Ok((_sock, _)) = proxy_listener.accept() {
                        proxy_hits.fetch_add(1, Ordering::SeqCst);
                    } else {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                }
            }
        });

        let target_listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let target_addr = target_listener.local_addr().unwrap();
        let target_thread = std::thread::spawn(move || {
            if let Ok((mut sock, _)) = target_listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = sock.read(&mut buf);
                let body = "vless://550e8400-e29b-41d4-a716-446655440000@node.example.com:443#N\n";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(resp.as_bytes());
                let _ = sock.flush();
            }
        });

        let proxy_url = format!("http://{proxy_addr}");
        let exe = std::env::current_exe().unwrap();
        let status = Command::new(exe)
            .args([
                "--exact",
                "manager::tests::production_client_ignores_ambient_http_proxy",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env(TARGET_ENV, format!("http://{target_addr}/sub"))
            .env("HTTP_PROXY", &proxy_url)
            .env("ALL_PROXY", &proxy_url)
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .unwrap();
        proxy_stop.store(true, Ordering::SeqCst);
        let _ = proxy_thread.join();
        let _ = target_thread.join();
        assert!(status.success(), "child process failed: {status}");
        assert_eq!(proxy_hits.load(Ordering::SeqCst), 0);
    }
}
