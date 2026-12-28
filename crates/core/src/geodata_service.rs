#[cfg(feature = "workspace")]
use crate::failure_streak::FailureStreak;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
#[cfg(feature = "workspace")]
use std::time::Duration;

use crate::backend::DetectedBackend;
use crate::geodata::canonical_rule_set_tag;
use crate::models::{
    AppSettings, BackendType, DnsConfig, DnsRuleMatch, RoutingRule, RoutingRuleSet, RuleMatch,
    Subscription,
};
use crate::persistence::AppPaths;

#[derive(Clone)]
pub struct GeodataRefreshConfig {
    pub paths: AppPaths,
    pub backend_type: BackendType,
    pub enabled: bool,
    pub interval_secs: u64,
    pub singbox_rule_set_tags: Vec<String>,
}

impl PartialEq for GeodataRefreshConfig {
    fn eq(&self, other: &Self) -> bool {
        self.paths.config_dir() == other.paths.config_dir()
            && self.paths.data_dir() == other.paths.data_dir()
            && self.paths.cache_dir() == other.paths.cache_dir()
            && self.paths.runtime_dir() == other.paths.runtime_dir()
            && self.paths.state_dir() == other.paths.state_dir()
            && self.paths.profile() == other.paths.profile()
            && self.backend_type == other.backend_type
            && self.enabled == other.enabled
            && self.interval_secs == other.interval_secs
            && self.singbox_rule_set_tags == other.singbox_rule_set_tags
    }
}

impl GeodataRefreshConfig {
    pub fn from_settings(
        paths: &AppPaths,
        settings: &AppSettings,
        rules: &RoutingRuleSet,
        subscriptions: &[Subscription],
        backend_available: bool,
    ) -> Self {
        Self {
            paths: paths.clone(),
            backend_type: settings.backend.backend_type,
            enabled: settings.auto_update_geodata && backend_available,
            interval_secs: settings.geodata_update_interval_secs.max(60),
            singbox_rule_set_tags: singbox_rule_set_tags(rules, subscriptions, settings),
        }
    }
}

fn is_executable_file(path: &Path) -> bool {
    std::fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

fn resolve_backend_binary_with(
    settings: &AppSettings,
    detect: impl FnOnce() -> Vec<DetectedBackend>,
) -> Option<PathBuf> {
    if let Some(custom) = &settings.backend.binary_path {
        return is_executable_file(custom).then(|| custom.clone());
    }
    detect()
        .into_iter()
        .find(|b| b.backend_type == settings.backend.backend_type && b.is_available())
        .map(|b| b.binary_path)
}

pub fn resolve_backend_binary(settings: &AppSettings) -> Option<PathBuf> {
    resolve_backend_binary_with(settings, crate::backend::detect_all)
}

pub fn backend_available(settings: &AppSettings) -> bool {
    resolve_backend_binary(settings).is_some()
}

/// Derives the full sing-box rule-set tags (`geoip-ru`, `geosite-google`, ...)
/// referenced by the enabled global routing rules, the active DNS rule set, and
/// every subscription's active imported profile, for fetching and indexing only
/// the geodata actually in use. A profile's rules are otherwise invisible to
/// this scan - without it, sing-box hits an uncached category at connect time
/// and does a live, blocking, FATAL-on-failure fetch instead.
pub fn singbox_rule_set_tags(
    rules: &RoutingRuleSet,
    subscriptions: &[Subscription],
    settings: &AppSettings,
) -> Vec<String> {
    let mut tags: Vec<String> = rules
        .rules()
        .iter()
        .filter(|r| r.enabled)
        .filter_map(rule_set_tag)
        .collect();

    dns_geosite_tags(&settings.dns, &mut tags);

    for sub in subscriptions {
        if !sub.enabled || !sub.use_imported_profile {
            continue;
        }
        let Some(profile) = &sub.imported_profile else {
            continue;
        };
        tags.extend(
            profile
                .rules
                .iter()
                .filter(|r| r.enabled)
                .filter_map(rule_set_tag),
        );
        if let Some(dns) = &profile.dns {
            dns_geosite_tags(dns, &mut tags);
        }
    }

    tags.sort();
    tags.dedup();
    tags
}

fn dns_geosite_tags(dns: &DnsConfig, tags: &mut Vec<String>) {
    if !dns.enabled || !dns.use_custom_rules {
        return;
    }
    for rule in &dns.rules {
        if let DnsRuleMatch::GeoSite { category } = &rule.match_condition
            && let Some(tag) = canonical_rule_set_tag(&format!("geosite-{category}"))
        {
            tags.push(tag);
        }
    }
}

fn rule_set_tag(rule: &RoutingRule) -> Option<String> {
    match &rule.match_condition {
        // No downloadable rule-set exists for this pseudo-category (see
        // singbox.rs's ip_is_private handling) - nothing to prefetch.
        RuleMatch::GeoIp { country_code } if country_code.eq_ignore_ascii_case("private") => None,
        RuleMatch::GeoIp { country_code } => {
            canonical_rule_set_tag(&format!("geoip-{}", country_code.to_lowercase()))
        }
        RuleMatch::GeoSite { category } => {
            canonical_rule_set_tag(&format!("geosite-{}", category.to_lowercase()))
        }
        _ => None,
    }
}

#[cfg(feature = "workspace")]
const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(2);

#[cfg(feature = "workspace")]
pub struct GeodataRefreshService {
    config_tx: tokio::sync::watch::Sender<GeodataRefreshConfig>,
    handle: tokio::task::JoinHandle<()>,
}

#[cfg(feature = "workspace")]
impl GeodataRefreshService {
    pub fn spawn(
        initial: GeodataRefreshConfig,
        toasts: tokio::sync::mpsc::UnboundedSender<String>,
    ) -> Self {
        Self::spawn_with(initial, toasts, refresh_once)
    }

    fn spawn_with(
        initial: GeodataRefreshConfig,
        toasts: tokio::sync::mpsc::UnboundedSender<String>,
        refresh: impl Fn(GeodataRefreshConfig, bool) -> Result<(), String> + Clone + Send + 'static,
    ) -> Self {
        let (config_tx, config_rx) = tokio::sync::watch::channel(initial);
        let handle = tokio::spawn(async move {
            run_loop_with(config_rx, toasts, refresh).await;
        });
        Self { config_tx, handle }
    }

    pub fn update(&self, config: GeodataRefreshConfig) {
        self.config_tx.send_if_modified(|current| {
            if *current == config {
                false
            } else {
                *current = config;
                true
            }
        });
    }

    pub async fn shutdown(self) {
        self.shutdown_with_timeout(SHUTDOWN_TIMEOUT).await;
    }

    async fn shutdown_with_timeout(self, timeout: Duration) {
        let Self { config_tx, handle } = self;
        drop(config_tx);
        let mut handle = handle;
        if tokio::time::timeout(timeout, &mut handle).await.is_err() {
            handle.abort();
            let _ = handle.await;
        }
    }
}

#[cfg(feature = "workspace")]
fn refresh_outcome_toast(
    streak: &mut FailureStreak,
    outcome: &Result<(), String>,
) -> Option<String> {
    match outcome {
        Ok(()) => {
            streak.record_success();
            None
        }
        Err(err) => streak
            .record_failure()
            .then(|| format!("Geodata refresh failed: {err}")),
    }
}

#[cfg(feature = "workspace")]
async fn run_loop_with(
    mut config_rx: tokio::sync::watch::Receiver<GeodataRefreshConfig>,
    toasts: tokio::sync::mpsc::UnboundedSender<String>,
    refresh: impl Fn(GeodataRefreshConfig, bool) -> Result<(), String> + Clone + Send + 'static,
) {
    let mut streak = FailureStreak::new();
    let mut force_all = false;
    loop {
        let config = config_rx.borrow().clone();
        if !config.enabled {
            if config_rx.changed().await.is_err() {
                break;
            }
            force_all = false;
            continue;
        }

        let refresh_config = config.clone();
        let refresh_fn = refresh.clone();
        let (done_tx, mut done_rx) = tokio::sync::oneshot::channel();
        let spawned = std::thread::Builder::new()
            .name("geodata-refresh".into())
            .spawn(move || {
                let _ = done_tx.send(refresh_fn(refresh_config, force_all));
            });
        let mut config_changed = false;
        let outcome: Result<(), String> = match spawned {
            Err(err) => {
                log::warn!("spawn geodata refresh thread failed: {err}");
                Err(err.to_string())
            }
            Ok(_) => loop {
                tokio::select! {
                    result = &mut done_rx => {
                        break match result {
                            Ok(Ok(())) => Ok(()),
                            Ok(Err(err)) => {
                                log::warn!("geodata refresh failed: {err}");
                                Err(err)
                            }
                            Err(_) => {
                                log::warn!("geodata refresh thread exited without result");
                                Err("geodata refresh thread exited".to_string())
                            }
                        };
                    }
                    changed = config_rx.changed() => {
                        match changed {
                            Err(_) => return,
                            Ok(()) => config_changed = true,
                        }
                    }
                }
            },
        };
        if let Some(toast) = refresh_outcome_toast(&mut streak, &outcome) {
            let _ = toasts.send(toast);
        }
        if config_changed {
            force_all = false;
            continue;
        }

        let sleep = tokio::time::sleep(Duration::from_secs(config.interval_secs));
        tokio::pin!(sleep);

        tokio::select! {
            _ = &mut sleep => {
                force_all = true;
            }
            changed = config_rx.changed() => {
                if changed.is_err() {
                    break;
                }
                force_all = false;
            }
        }
    }
}

#[cfg(feature = "workspace")]
fn refresh_once(config: GeodataRefreshConfig, force_all: bool) -> Result<(), String> {
    #[cfg(feature = "geodata-fetch")]
    {
        use crate::geodata::{
            GeodataManager, check_and_download, download_singbox_rule_sets, rule_sets_to_fetch,
        };
        use crate::geodata_index::GeodataIndexManager;

        let manager = GeodataManager::new(&config.paths);
        let index_manager = GeodataIndexManager::new(&config.paths);

        if config.backend_type == BackendType::SingBox {
            let index_missing = index_manager
                .load_index(BackendType::SingBox)
                .map_err(|err| err.to_string())?
                .is_none();

            let fetch = rule_sets_to_fetch(&manager, &config.singbox_rule_set_tags, force_all);

            if !fetch.is_empty() {
                download_singbox_rule_sets(&manager, &fetch, force_all)
                    .map_err(|err| err.to_string())?;
            }

            if fetch.is_empty() && index_missing {
                manager
                    .reindex(BackendType::SingBox)
                    .map_err(|err| err.to_string())?;
            }
        } else {
            let interval = Duration::from_secs(config.interval_secs);
            let changed = check_and_download(&manager, interval).map_err(|err| err.to_string())?;

            let index_missing = index_manager
                .load_index(config.backend_type)
                .map_err(|err| err.to_string())?
                .is_none();

            if changed.is_none() && index_missing {
                manager
                    .reindex(config.backend_type)
                    .map_err(|err| err.to_string())?;
            }
        }

        Ok(())
    }

    #[cfg(not(feature = "geodata-fetch"))]
    {
        let _ = (config, force_all);
        Ok(())
    }
}

#[cfg(feature = "workspace")]
pub fn update_geodata(paths: &AppPaths, backend: BackendType) -> Result<(), String> {
    #[cfg(feature = "geodata-fetch")]
    {
        use crate::geodata::{
            GeodataManager, download_geodata, download_singbox_rule_sets, rule_sets_to_fetch,
        };
        use crate::geodata_index::GeodataIndexManager;
        use crate::persistence::{
            load_routing_rules, load_settings_or_default, load_subscriptions,
        };

        let geodata_manager = GeodataManager::new(paths);
        let index_manager = GeodataIndexManager::new(paths);

        if backend == BackendType::SingBox {
            let rules = load_routing_rules(paths).unwrap_or_default();
            let subscriptions = load_subscriptions(paths).unwrap_or_default();
            let settings = load_settings_or_default(paths);
            let tags = singbox_rule_set_tags(&rules, &subscriptions, &settings);
            let fetch = rule_sets_to_fetch(&geodata_manager, &tags, true);
            let index_missing = index_manager
                .load_index(BackendType::SingBox)
                .map_err(|e| format!("Index load failed: {}", e))?
                .is_none();

            if !fetch.is_empty() {
                download_singbox_rule_sets(&geodata_manager, &fetch, true)
                    .map_err(|e| format!("Download failed: {}", e))?;
            }

            if fetch.is_empty() && index_missing {
                index_manager
                    .build_singbox_index(&geodata_manager.rule_sets_dir())
                    .map_err(|e| format!("Index build failed: {}", e))?;
            }
        } else {
            download_geodata(&geodata_manager).map_err(|e| format!("Download failed: {}", e))?;
        }

        Ok(())
    }

    #[cfg(not(feature = "geodata-fetch"))]
    {
        let _ = (paths, backend);
        Err("Geodata download feature not enabled".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{ImportedProfile, ProxyNode, RuleAction, SubscriptionNode};
    use crate::models::{TransportSettings, VlessConfig};

    fn geo_rule(condition: RuleMatch, enabled: bool) -> RoutingRule {
        RoutingRule {
            id: uuid::Uuid::new_v4(),
            match_condition: condition,
            action: RuleAction::Proxy,
            enabled,
            group: None,
            via_node: None,
        }
    }

    fn vless_node() -> ProxyNode {
        ProxyNode::Vless(VlessConfig {
            address: "example.com".into(),
            port: 443,
            uuid: "test-uuid".into(),
            encryption: None,
            flow: None,
            transport: TransportSettings::Tcp,
            tls: None,
            remark: None,
        })
    }

    #[test]
    fn geoip_private_is_never_collected_as_a_downloadable_tag() {
        let rules = RoutingRuleSet::default();
        let mut rules = rules;
        rules
            .add_at(
                0,
                geo_rule(
                    RuleMatch::GeoIp {
                        country_code: "PRIVATE".into(),
                    },
                    true,
                ),
            )
            .unwrap();

        let tags = singbox_rule_set_tags(&rules, &[], &AppSettings::default());

        assert!(tags.is_empty(), "private has no .srs to fetch: {tags:?}");
    }

    #[test]
    fn active_custom_dns_geosite_categories_are_prefetched() {
        let mut settings = AppSettings::default();
        settings.dns.enabled = true;
        settings.dns.use_custom_rules = true;
        settings.dns.rules = vec![crate::models::DnsRule {
            match_condition: crate::models::DnsRuleMatch::GeoSite {
                category: "OpenAI".into(),
            },
            server_tag: "remote".into(),
        }];

        let tags = singbox_rule_set_tags(&RoutingRuleSet::default(), &[], &settings);

        assert_eq!(tags, vec!["geosite-openai".to_string()]);
    }

    #[test]
    fn active_imported_profile_categories_are_included() {
        let mut sub = Subscription::new_from_url("Provider", "https://example.com/sub");
        sub.nodes = vec![SubscriptionNode::new(vless_node())];
        sub.use_imported_profile = true;
        sub.imported_profile = Some(ImportedProfile {
            rules: vec![geo_rule(
                RuleMatch::GeoSite {
                    category: "netflix".into(),
                },
                true,
            )],
            dns: None,
            skipped: vec![],
            imported_at: chrono::Utc::now(),
        });

        let tags =
            singbox_rule_set_tags(&RoutingRuleSet::default(), &[sub], &AppSettings::default());

        assert_eq!(tags, vec!["geosite-netflix".to_string()]);
    }

    #[test]
    fn inactive_imported_profile_is_not_prefetched() {
        let mut sub = Subscription::new_from_url("Provider", "https://example.com/sub");
        sub.nodes = vec![SubscriptionNode::new(vless_node())];
        sub.use_imported_profile = false;
        sub.imported_profile = Some(ImportedProfile {
            rules: vec![geo_rule(
                RuleMatch::GeoSite {
                    category: "netflix".into(),
                },
                true,
            )],
            dns: None,
            skipped: vec![],
            imported_at: chrono::Utc::now(),
        });

        let tags =
            singbox_rule_set_tags(&RoutingRuleSet::default(), &[sub], &AppSettings::default());

        assert!(tags.is_empty());
    }

    #[test]
    fn auto_update_is_enabled_for_a_backend_on_path() {
        let paths =
            AppPaths::for_profile_in(crate::profile::AppProfile::Test, &std::env::temp_dir());
        let mut settings = AppSettings {
            auto_update_geodata: true,
            ..Default::default()
        };
        settings.backend.binary_path = None;
        let cfg = GeodataRefreshConfig::from_settings(
            &paths,
            &settings,
            &RoutingRuleSet::default(),
            &[],
            true,
        );
        assert!(cfg.enabled);
    }

    #[cfg(feature = "workspace")]
    fn refresh_config(enabled: bool) -> GeodataRefreshConfig {
        GeodataRefreshConfig {
            paths: AppPaths::for_profile_in(
                crate::profile::AppProfile::Test,
                &std::env::temp_dir(),
            ),
            backend_type: BackendType::SingBox,
            enabled,
            interval_secs: 3600,
            singbox_rule_set_tags: Vec::new(),
        }
    }

    #[cfg(feature = "workspace")]
    #[test]
    fn unchanged_refresh_config_does_not_notify() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        rt.block_on(async {
            let (toast_tx, _toast_rx) = tokio::sync::mpsc::unbounded_channel();
            let initial = refresh_config(false);
            let svc = GeodataRefreshService::spawn(initial.clone(), toast_tx);
            let rx = svc.config_tx.subscribe();

            svc.update(initial.clone());

            assert!(!rx.has_changed().expect("watch sender lives"));
            svc.shutdown().await;
        });
    }

    #[cfg(feature = "workspace")]
    #[test]
    fn changed_refresh_tags_notify() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        rt.block_on(async {
            let (toast_tx, _toast_rx) = tokio::sync::mpsc::unbounded_channel();
            let initial = refresh_config(false);
            let svc = GeodataRefreshService::spawn(initial, toast_tx);
            let mut rx = svc.config_tx.subscribe();

            let mut changed = refresh_config(false);
            changed.singbox_rule_set_tags = vec!["geosite-google".to_string()];
            svc.update(changed);

            assert!(rx.has_changed().expect("watch sender lives"));
            assert_eq!(
                rx.borrow_and_update().singbox_rule_set_tags,
                vec!["geosite-google".to_string()]
            );
            svc.shutdown().await;
        });
    }

    #[cfg(feature = "workspace")]
    #[test]
    fn disabled_refresh_service_shuts_down_without_network() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        rt.block_on(async {
            let (toast_tx, _toast_rx) = tokio::sync::mpsc::unbounded_channel();
            let svc = GeodataRefreshService::spawn(refresh_config(false), toast_tx);

            tokio::time::timeout(Duration::from_secs(5), svc.shutdown())
                .await
                .expect("disabled refresh loop stops");
        });
    }

    #[cfg(feature = "workspace")]
    #[test]
    fn geodata_failure_toasts_once_per_streak() {
        let mut streak = FailureStreak::new();
        assert_eq!(
            refresh_outcome_toast(&mut streak, &Err("boom".into())),
            Some("Geodata refresh failed: boom".to_string())
        );
        assert_eq!(
            refresh_outcome_toast(&mut streak, &Err("boom".into())),
            None
        );
        assert_eq!(
            refresh_outcome_toast(&mut streak, &Err("boom".into())),
            None
        );
        assert_eq!(refresh_outcome_toast(&mut streak, &Ok(())), None);
        assert_eq!(
            refresh_outcome_toast(&mut streak, &Err("boom".into())),
            Some("Geodata refresh failed: boom".to_string())
        );
    }

    #[test]
    fn disabled_subscription_and_non_canonical_tags_are_filtered() {
        let mut disabled = Subscription::new_from_url("Disabled", "https://example.com/sub");
        disabled.enabled = false;
        disabled.use_imported_profile = true;
        disabled.imported_profile = Some(ImportedProfile {
            rules: vec![geo_rule(
                RuleMatch::GeoSite {
                    category: "youtube".into(),
                },
                true,
            )],
            dns: None,
            skipped: vec![],
            imported_at: chrono::Utc::now(),
        });

        let mut rules = RoutingRuleSet::default();
        rules
            .add_at(
                0,
                geo_rule(
                    RuleMatch::GeoIp {
                        country_code: "US/../bad".into(),
                    },
                    true,
                ),
            )
            .unwrap_err();
        rules
            .add_validated(geo_rule(
                RuleMatch::GeoIp {
                    country_code: "US".into(),
                },
                true,
            ))
            .unwrap();
        rules.rules_mut()[0].match_condition = RuleMatch::GeoIp {
            country_code: "../bad".into(),
        };
        rules
            .add_validated(geo_rule(
                RuleMatch::GeoSite {
                    category: "google".into(),
                },
                true,
            ))
            .unwrap();
        rules.rules_mut()[1].match_condition = RuleMatch::GeoSite {
            category: "Google".into(),
        };

        let tags = singbox_rule_set_tags(&rules, &[disabled], &AppSettings::default());
        assert_eq!(tags, vec!["geosite-google".to_string()]);
    }

    #[test]
    fn resolve_backend_binary_rejects_broken_probes_and_invalid_custom_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let dir_path = tmp.path().join("bin-dir");
        std::fs::create_dir(&dir_path).unwrap();
        let non_exec = tmp.path().join("xray-nonexec");
        std::fs::write(&non_exec, b"#!/bin/sh\n").unwrap();
        let exec_file = tmp.path().join("xray-exec");
        std::fs::write(&exec_file, b"#!/bin/sh\n").unwrap();
        let mut perms = std::fs::metadata(&exec_file).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&exec_file, perms).unwrap();

        let broken_detected = || {
            vec![DetectedBackend {
                backend_type: BackendType::Xray,
                binary_path: exec_file.clone(),
                version: None,
                version_error: Some("probe failed".into()),
            }]
        };
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::Xray;
        settings.backend.binary_path = None;
        assert!(resolve_backend_binary_with(&settings, broken_detected).is_none());

        settings.backend.binary_path = Some(dir_path);
        assert!(resolve_backend_binary_with(&settings, broken_detected).is_none());

        settings.backend.binary_path = Some(non_exec);
        assert!(resolve_backend_binary_with(&settings, broken_detected).is_none());

        settings.backend.binary_path = Some(exec_file.clone());
        assert_eq!(
            resolve_backend_binary_with(&settings, Vec::new),
            Some(exec_file)
        );
    }

    #[cfg(feature = "workspace")]
    #[test]
    fn shutdown_returns_promptly_while_refresh_is_blocked() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        rt.block_on(async {
            let (started_tx, started_rx) = tokio::sync::oneshot::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
            let started_slot = std::sync::Arc::new(std::sync::Mutex::new(Some(started_tx)));
            let release_slot = std::sync::Arc::new(std::sync::Mutex::new(release_rx));
            let (toast_tx, _toast_rx) = tokio::sync::mpsc::unbounded_channel();

            let svc =
                GeodataRefreshService::spawn_with(refresh_config(true), toast_tx, move |_, _| {
                    if let Some(tx) = started_slot.lock().unwrap().take() {
                        let _ = tx.send(());
                    }
                    let _ = release_slot
                        .lock()
                        .unwrap()
                        .recv_timeout(Duration::from_secs(5));
                    Ok(())
                });

            started_rx.await.expect("refresh thread started");
            let start = std::time::Instant::now();
            svc.shutdown_with_timeout(Duration::from_millis(200)).await;
            assert!(
                start.elapsed() < Duration::from_secs(1),
                "shutdown waited on blocked refresh"
            );
            let _ = release_tx.send(());
        });
    }

    #[cfg(feature = "workspace")]
    #[test]
    fn config_change_sets_force_all_false_and_timer_sets_true() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("test runtime");
        rt.block_on(async {
            let (seen_tx, mut seen_rx) = tokio::sync::mpsc::unbounded_channel();
            let (toast_tx, _toast_rx) = tokio::sync::mpsc::unbounded_channel();
            let mut initial = refresh_config(true);
            initial.interval_secs = 3600;
            let svc = GeodataRefreshService::spawn_with(initial.clone(), toast_tx, move |_, f| {
                let _ = seen_tx.send(f);
                Ok(())
            });

            assert_eq!(seen_rx.recv().await, Some(false));

            let mut edited = initial;
            edited.singbox_rule_set_tags = vec!["geosite-google".into()];
            svc.update(edited.clone());
            assert_eq!(seen_rx.recv().await, Some(false));

            edited.interval_secs = 0;
            svc.update(edited);
            assert_eq!(seen_rx.recv().await, Some(false));
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(2), seen_rx.recv())
                    .await
                    .expect("timer pass fires"),
                Some(true)
            );
            svc.shutdown().await;
        });
    }
}
