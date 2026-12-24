use std::path::PathBuf;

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

fn rule_needs_geodata(rule: &RoutingRule) -> bool {
    rule.enabled
        && matches!(
            rule.match_condition,
            RuleMatch::GeoIp { .. } | RuleMatch::GeoSite { .. }
        )
}

fn dns_needs_geodata(dns: &DnsConfig) -> bool {
    dns.enabled
        && dns.use_custom_rules
        && dns
            .rules
            .iter()
            .any(|r| matches!(r.match_condition, DnsRuleMatch::GeoSite { .. }))
}

fn subscription_needs_geodata(subscription: &Subscription) -> bool {
    subscription.enabled
        && subscription.use_imported_profile
        && subscription
            .imported_profile
            .as_ref()
            .is_some_and(|profile| {
                profile.rules.iter().any(rule_needs_geodata)
                    || profile.dns.as_ref().is_some_and(dns_needs_geodata)
            })
}

fn geodata_needed<'a>(
    mut rules: impl Iterator<Item = &'a RoutingRule>,
    mut subscriptions: impl Iterator<Item = &'a Subscription>,
    dns: &DnsConfig,
) -> bool {
    rules.any(rule_needs_geodata)
        || dns_needs_geodata(dns)
        || subscriptions.any(subscription_needs_geodata)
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
    geodata_needed(rules.iter(), subscriptions.iter(), dns)
}

pub(crate) fn check_connect_prerequisites(
    input: &ConnectPreflight<'_>,
) -> Result<PathBuf, PreflightFailure> {
    let Some(binary_path) = crate::geodata_service::resolve_backend_binary(input.settings) else {
        return Err(PreflightFailure::BackendMissing);
    };
    if tun_ipv6_unavailable(
        &input.settings.tun,
        input.settings.backend.backend_type,
        input.host_has_ipv6,
    ) {
        return Err(PreflightFailure::TunIpv6Unavailable);
    }
    let geodata = GeodataManager::new(input.paths);
    let geoip_exists = geodata.geoip_path().exists();
    let geosite_exists = geodata.geosite_path().exists();
    let candidate_subscriptions = input.subscriptions.iter().filter(|s| {
        input.candidates.iter().any(|c| match c.node_ref {
            ConnectionNodeRef::Subscription {
                subscription_id, ..
            } => subscription_id == s.id,
            ConnectionNodeRef::Manual { .. } => false,
        })
    });
    if input.settings.backend.backend_type != BackendType::SingBox
        && !(geoip_exists && geosite_exists)
        && geodata_needed(
            input.rules.enabled_rules(),
            candidate_subscriptions,
            &input.settings.dns,
        )
    {
        return Err(PreflightFailure::GeodataMissing);
    }
    Ok(binary_path)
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
