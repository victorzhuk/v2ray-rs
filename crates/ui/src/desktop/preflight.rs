use v2ray_rs_core::geodata::GeodataManager;
use v2ray_rs_core::models::{
    AppSettings, BackendType, ConnectionNodeRef, DnsConfig, DnsRuleMatch, RoutingRule,
    RoutingRuleSet, RuleMatch, Subscription,
};
use v2ray_rs_core::persistence::AppPaths;
use v2ray_rs_core::resolve::ConnectionCandidate;

use super::tun_ipv6_unavailable;

pub(crate) const TUN_IPV6_DISABLED: &str = "TUN IPv6 address is set but the kernel has IPv6 disabled (ipv6.disable=1); clear the IPv6 address in TUN settings";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PreflightFailure {
    BackendMissing,
    TunIpv6Unavailable,
    GeodataMissing,
}

pub(crate) struct ConnectPreflight<'a> {
    pub(crate) settings: &'a AppSettings,
    pub(crate) rules: &'a RoutingRuleSet,
    pub(crate) subscriptions: &'a [Subscription],
    pub(crate) candidates: &'a [ConnectionCandidate],
    pub(crate) host_has_ipv6: bool,
    pub(crate) paths: &'a AppPaths,
}

/// v2ray and xray read `geoip:`/`geosite:` references from local .dat files and
/// refuse to start without them; sing-box rule-sets are fetched per tag elsewhere.
pub(crate) fn missing_geodata(
    backend: BackendType,
    rules: &[RoutingRule],
    subscriptions: &[Subscription],
    dns: &DnsConfig,
    geoip_exists: bool,
    geosite_exists: bool,
) -> bool {
    if backend == BackendType::SingBox || (geoip_exists && geosite_exists) {
        return false;
    }
    let geo_rule = |r: &RoutingRule| {
        r.enabled
            && matches!(
                r.match_condition,
                RuleMatch::GeoIp { .. } | RuleMatch::GeoSite { .. }
            )
    };
    let geo_dns = |d: &DnsConfig| {
        d.enabled
            && d.use_custom_rules
            && d.rules
                .iter()
                .any(|r| matches!(r.match_condition, DnsRuleMatch::GeoSite { .. }))
    };
    rules.iter().any(geo_rule)
        || geo_dns(dns)
        || subscriptions
            .iter()
            .filter(|s| s.enabled)
            .filter(|s| s.use_imported_profile)
            .filter_map(|s| s.imported_profile.as_ref())
            .any(|p| p.rules.iter().any(geo_rule) || p.dns.as_ref().is_some_and(geo_dns))
}

pub(crate) fn check_connect_prerequisites(
    input: &ConnectPreflight<'_>,
) -> Result<(), PreflightFailure> {
    if !crate::geodata_service::backend_available(input.settings) {
        return Err(PreflightFailure::BackendMissing);
    }
    if tun_ipv6_unavailable(
        &input.settings.tun,
        input.settings.backend.backend_type,
        input.host_has_ipv6,
    ) {
        return Err(PreflightFailure::TunIpv6Unavailable);
    }
    let geodata = GeodataManager::new(input.paths);
    let enabled_rules: Vec<RoutingRule> = input.rules.enabled_rules().cloned().collect();
    let candidate_subscriptions: Vec<Subscription> = input
        .subscriptions
        .iter()
        .filter(|s| {
            input.candidates.iter().any(|c| match c.node_ref {
                ConnectionNodeRef::Subscription {
                    subscription_id, ..
                } => subscription_id == s.id,
                ConnectionNodeRef::Manual { .. } => false,
            })
        })
        .cloned()
        .collect();
    if missing_geodata(
        input.settings.backend.backend_type,
        &enabled_rules,
        &candidate_subscriptions,
        &input.settings.dns,
        geodata.geoip_path().exists(),
        geodata.geosite_path().exists(),
    ) {
        return Err(PreflightFailure::GeodataMissing);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use v2ray_rs_core::models::TunConfig;
    use v2ray_rs_core::profile::AppProfile;

    #[test]
    fn host_without_ipv6_rejects_a_tun_ipv6_session() {
        let mut settings = AppSettings::default();
        settings.backend.backend_type = BackendType::Xray;
        settings.backend.binary_path = Some(std::env::current_exe().unwrap());
        settings.tun = TunConfig {
            enabled: true,
            address_v6: Some("fd00::1/126".into()),
            ..TunConfig::default()
        };
        let paths = AppPaths::for_profile_in(AppProfile::Test, &std::env::temp_dir());
        let rules = RoutingRuleSet::default();
        let input = ConnectPreflight {
            settings: &settings,
            rules: &rules,
            subscriptions: &[],
            candidates: &[],
            host_has_ipv6: false,
            paths: &paths,
        };
        assert_eq!(
            check_connect_prerequisites(&input),
            Err(PreflightFailure::TunIpv6Unavailable)
        );
    }
}
