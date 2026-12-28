use std::path::{Path, PathBuf};

use crate::i18n::tr;

/// One blocking snapshot of the route-helper and anti-DPI-helper facts.
/// Everything here hits the filesystem or NSS, so it must be collected off
/// the UI thread.
#[derive(Clone)]
pub(crate) struct HelperProbe {
    pub(crate) helper: PathBuf,
    pub(crate) access: v2ray_rs_process::HelperAccess,
    pub(crate) capability: Option<Result<bool, String>>,
    pub(crate) stale: bool,
    pub(crate) missing_installable: bool,
    pub(crate) antidpi: AntiDpiProbe,
}

/// One blocking snapshot of the resolved anti-DPI helper facts.
#[derive(Clone)]
pub(crate) struct AntiDpiProbe {
    pub(crate) path: PathBuf,
    pub(crate) access: v2ray_rs_process::HelperAccess,
    pub(crate) capability: Option<Result<bool, String>>,
    pub(crate) stale: bool,
    pub(crate) grant_eligible: bool,
}

/// One blocking snapshot of the `v2ray-rs-run` wrapper and bypass system user.
#[cfg(feature = "gpui-ui")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BypassProbe {
    pub(crate) wrapper_on_disk: bool,
    pub(crate) bypass_user_exists: bool,
}

#[cfg(feature = "gpui-ui")]
pub(crate) fn probe_bypass_wrapper() -> BypassProbe {
    let run_bin = v2ray_rs_process::run_path();
    let wrapper_on_disk = run_bin.is_file()
        || std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
            .any(|dir| dir.join(&run_bin).is_file());
    let bypass_user_exists = wrapper_on_disk
        && nix::unistd::User::from_name(v2ray_rs_process::BYPASS_USER)
            .ok()
            .flatten()
            .is_some();
    BypassProbe {
        wrapper_on_disk,
        bypass_user_exists,
    }
}

pub(crate) fn probe_helper() -> HelperProbe {
    let helper = v2ray_rs_process::helper_path();
    let access = v2ray_rs_process::helper_access(&helper);
    let ready = access == v2ray_rs_process::HelperAccess::Ready;
    let capability =
        ready.then(|| v2ray_rs_process::has_net_admin(&helper).map_err(|err| err.to_string()));
    let stale = ready && v2ray_rs_process::helpers_stale(&helper);
    let missing_installable = v2ray_rs_process::relocation_required();
    HelperProbe {
        helper,
        access,
        capability,
        stale,
        missing_installable,
        antidpi: probe_antidpi(),
    }
}

pub(crate) fn probe_antidpi() -> AntiDpiProbe {
    let path = v2ray_rs_process::antidpi_path();
    let access = v2ray_rs_process::helper_access(&path);
    let ready = access == v2ray_rs_process::HelperAccess::Ready;
    let capability =
        ready.then(|| v2ray_rs_process::has_antidpi_caps(&path).map_err(|err| err.to_string()));
    let stale = ready && antidpi_stale(&path);
    let grant_eligible = v2ray_rs_process::antidpi_grant_eligible(Some(&path));
    AntiDpiProbe {
        path,
        access,
        capability,
        stale,
        grant_eligible,
    }
}

fn antidpi_stale(installed: &Path) -> bool {
    let Some(src) = v2ray_rs_process::bundled_antidpi_path() else {
        return false;
    };
    let (Ok(src_meta), Ok(dst_meta)) = (src.metadata(), installed.metadata()) else {
        return false;
    };
    if src_meta.len() != dst_meta.len() {
        return true;
    }
    match (src_meta.modified().ok(), dst_meta.modified().ok()) {
        (Some(src), Some(dst)) => src > dst,
        _ => false,
    }
}

/// Maps the probed helper facts to `(message, grant_visible)`, or `None` when
/// the helper is fully ready.
pub(crate) fn helper_install_reason(probe: &HelperProbe) -> Option<(String, bool)> {
    let message = |access: &v2ray_rs_process::HelperAccess| {
        v2ray_rs_process::ProcessError::from_helper_access(&probe.helper, access.clone())
            .expect("non-Ready access always maps to an error")
            .to_string()
    };
    match &probe.access {
        v2ray_rs_process::HelperAccess::Ready => {
            if probe.stale {
                return Some((
                    "Installed route helper is out of date; grant again".to_string(),
                    true,
                ));
            }
            match &probe.capability {
                Some(Ok(true)) | None => None,
                Some(Ok(false)) => Some(("Route helper lacks CAP_NET_ADMIN".to_string(), true)),
                Some(Err(err)) => Some((format!("Cannot read capabilities: {err}"), false)),
            }
        }
        v2ray_rs_process::HelperAccess::Missing => {
            if probe.missing_installable {
                Some((
                    "Route helper needs installing before TUN can start".to_string(),
                    true,
                ))
            } else {
                Some((
                    "Route helper is not installed; install the v2ray-rs distribution package"
                        .to_string(),
                    false,
                ))
            }
        }
        access @ (v2ray_rs_process::HelperAccess::EnrollmentRequired
        | v2ray_rs_process::HelperAccess::Permissions) => Some((message(access), true)),
        access @ (v2ray_rs_process::HelperAccess::ReloginRequired
        | v2ray_rs_process::HelperAccess::NoExec
        | v2ray_rs_process::HelperAccess::ProbeFailed(_)) => Some((message(access), false)),
    }
}

/// How the capability row treats the optional anti-DPI helper.
pub(crate) enum AntidpiVerdict {
    Ready,
    Fixable(String),
    Terminal(String),
    PackageRepair(String),
}

fn package_repair_message() -> String {
    tr("Anti-DPI helper is not managed by v2ray-rs; install the distribution package")
}

pub(crate) fn antidpi_install_reason(probe: &AntiDpiProbe) -> AntidpiVerdict {
    let message = |access: &v2ray_rs_process::HelperAccess| {
        v2ray_rs_process::ProcessError::from_antidpi_access(&probe.path, access.clone())
            .expect("non-Ready access always maps to an error")
            .to_string()
    };
    let classify = |fixable: bool, message: String| {
        if !probe.grant_eligible {
            return AntidpiVerdict::PackageRepair(package_repair_message());
        }
        if fixable {
            AntidpiVerdict::Fixable(message)
        } else {
            AntidpiVerdict::Terminal(message)
        }
    };
    match &probe.access {
        v2ray_rs_process::HelperAccess::Ready => {
            if probe.stale {
                return classify(
                    true,
                    tr("Installed anti-DPI helper is out of date; grant again"),
                );
            }
            match &probe.capability {
                Some(Ok(true)) | None => AntidpiVerdict::Ready,
                Some(Ok(false)) => classify(
                    true,
                    tr("Anti-DPI helper lacks cap_net_admin or cap_net_raw; grant again"),
                ),
                Some(Err(err)) => classify(
                    false,
                    format!("{}: {err}", tr("Cannot read anti-DPI capabilities")),
                ),
            }
        }
        v2ray_rs_process::HelperAccess::Missing => {
            if probe.grant_eligible {
                AntidpiVerdict::Fixable(tr(
                    "Anti-DPI helper needs installing before the anti-DPI engine can start",
                ))
            } else {
                AntidpiVerdict::PackageRepair(message(&probe.access))
            }
        }
        access @ (v2ray_rs_process::HelperAccess::EnrollmentRequired
        | v2ray_rs_process::HelperAccess::Permissions) => classify(true, message(access)),
        access @ (v2ray_rs_process::HelperAccess::ReloginRequired
        | v2ray_rs_process::HelperAccess::NoExec
        | v2ray_rs_process::HelperAccess::ProbeFailed(_)) => classify(false, message(access)),
    }
}

/// Chooses the capability row's message and Grant visibility from the probed
/// backend, route-helper, and anti-DPI-helper facts.
pub(crate) fn capability_status(
    backend_caps: Option<&Result<bool, String>>,
    helper_needed: bool,
    probe: &HelperProbe,
) -> (String, bool) {
    let helper_status = helper_needed
        .then(|| helper_install_reason(probe))
        .flatten();
    if let Some((message, false)) = helper_status {
        return (message, false);
    }
    let antidpi_status = antidpi_install_reason(&probe.antidpi);
    if let AntidpiVerdict::Terminal(message) = &antidpi_status {
        return (message.clone(), false);
    }
    let antidpi_repair = match &antidpi_status {
        AntidpiVerdict::Fixable(message) => Some(message.clone()),
        AntidpiVerdict::PackageRepair(message) => Some(message.clone()),
        _ => None,
    };
    match backend_caps {
        None => ("Configure a backend binary first".to_string(), false),
        Some(Ok(true)) => match helper_status {
            Some((message, grant)) => match &antidpi_status {
                AntidpiVerdict::PackageRepair(extra) => (format!("{message}; {extra}"), grant),
                _ => (message, grant),
            },
            None => match antidpi_repair {
                Some(message) => {
                    let grant = matches!(antidpi_status, AntidpiVerdict::Fixable(_));
                    (message, grant)
                }
                None => ("CAP_NET_ADMIN granted".to_string(), false),
            },
        },
        Some(Ok(false)) => match antidpi_repair {
            Some(message) => (
                format!("{}; {}", "Backend lacks CAP_NET_ADMIN", message),
                true,
            ),
            None => ("Backend lacks CAP_NET_ADMIN".to_string(), true),
        },
        Some(Err(err)) => (format!("Cannot read capabilities: {err}"), false),
    }
}

/// Whether a fresh post-grant probe verifies the destinations reported by the
/// elevation receipt.
pub(crate) fn grant_confirmed(
    backend_caps: Option<&Result<bool, String>>,
    helper_needed: bool,
    targets: &v2ray_rs_process::GrantedTargets,
    probe: &HelperProbe,
) -> bool {
    if !matches!(backend_caps, Some(Ok(true))) {
        return false;
    }
    if probe.helper != targets.helper {
        return false;
    }
    if helper_needed
        .then(|| helper_install_reason(probe))
        .flatten()
        .is_some()
    {
        return false;
    }
    let antidpi = antidpi_install_reason(&probe.antidpi);
    match &targets.antidpi {
        Some(target) => probe.antidpi.path == *target && matches!(antidpi, AntidpiVerdict::Ready),
        None => !matches!(antidpi, AntidpiVerdict::Terminal(_)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(
        access: v2ray_rs_process::HelperAccess,
        capability: Option<Result<bool, String>>,
        stale: bool,
        missing_installable: bool,
    ) -> HelperProbe {
        HelperProbe {
            helper: PathBuf::from("/usr/local/bin/v2ray-rs-netctl"),
            access,
            capability,
            stale,
            missing_installable,
            antidpi: antidpi_probe(
                v2ray_rs_process::HelperAccess::Ready,
                Some(Ok(true)),
                false,
                true,
            ),
        }
    }

    fn antidpi_probe(
        access: v2ray_rs_process::HelperAccess,
        capability: Option<Result<bool, String>>,
        stale: bool,
        grant_eligible: bool,
    ) -> AntiDpiProbe {
        AntiDpiProbe {
            path: PathBuf::from("/usr/local/bin/v2ray-rs-antidpi"),
            access,
            capability,
            stale,
            grant_eligible,
        }
    }

    #[test]
    fn ready_helper_with_capability_is_silent() {
        assert!(
            helper_install_reason(&probe(
                v2ray_rs_process::HelperAccess::Ready,
                Some(Ok(true)),
                false,
                false,
            ))
            .is_none()
        );
    }

    #[test]
    fn stale_relocated_helper_offers_grant() {
        let (message, grant) = helper_install_reason(&probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            true,
            false,
        ))
        .expect("stale helper has a reason");
        assert!(message.contains("out of date"));
        assert!(grant);
    }

    #[test]
    fn missing_helper_capability_offers_grant() {
        let (message, grant) = helper_install_reason(&probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(false)),
            false,
            false,
        ))
        .expect("missing capability has a reason");
        assert!(message.contains("lacks CAP_NET_ADMIN"));
        assert!(grant);
    }

    #[test]
    fn failed_capability_probe_shows_error_without_grant() {
        let (message, grant) = helper_install_reason(&probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Err("getcap crashed".to_string())),
            false,
            false,
        ))
        .expect("probe error has a reason");
        assert!(message.contains("Cannot read capabilities"));
        assert!(message.contains("getcap crashed"));
        assert!(!grant);
    }

    #[test]
    fn enrollment_and_permissions_offer_grant() {
        for access in [
            v2ray_rs_process::HelperAccess::EnrollmentRequired,
            v2ray_rs_process::HelperAccess::Permissions,
        ] {
            let (message, grant) = helper_install_reason(&probe(access, None, false, false))
                .expect("repairable access has a reason");
            assert!(grant, "{message}");
        }
    }

    #[test]
    fn relogin_noexec_and_probe_failure_show_error_without_grant() {
        for access in [
            v2ray_rs_process::HelperAccess::ReloginRequired,
            v2ray_rs_process::HelperAccess::NoExec,
            v2ray_rs_process::HelperAccess::ProbeFailed("mount unreadable".to_string()),
        ] {
            let (message, grant) = helper_install_reason(&probe(access, None, false, false))
                .expect("nonrepairable access has a reason");
            assert!(!grant, "{message}");
        }
    }

    #[test]
    fn missing_helper_grant_tracks_relocation_source() {
        let (message, grant) = helper_install_reason(&probe(
            v2ray_rs_process::HelperAccess::Missing,
            None,
            false,
            true,
        ))
        .expect("missing helper has a reason");
        assert!(message.contains("needs installing"));
        assert!(grant);

        let (message, grant) = helper_install_reason(&probe(
            v2ray_rs_process::HelperAccess::Missing,
            None,
            false,
            false,
        ))
        .expect("missing helper has a reason");
        assert!(message.contains("distribution package"));
        assert!(!grant);
    }

    #[test]
    fn nonrepairable_helper_blocker_wins_over_backend_grant() {
        let helper = probe(
            v2ray_rs_process::HelperAccess::ReloginRequired,
            None,
            false,
            false,
        );
        let backend_missing = Ok::<bool, String>(false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &helper);
        assert!(message.contains("log out and back in"));
        assert!(!grant);
    }

    #[test]
    fn helper_skipped_when_backend_does_not_need_it() {
        let helper = probe(
            v2ray_rs_process::HelperAccess::ReloginRequired,
            None,
            false,
            false,
        );
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), false, &helper);
        assert_eq!(message, "CAP_NET_ADMIN granted");
        assert!(!grant);
    }

    #[test]
    fn backend_decisions_unchanged_by_ready_helper() {
        let helper = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        let backend_missing = Ok::<bool, String>(false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &helper);
        assert_eq!(message, "Backend lacks CAP_NET_ADMIN");
        assert!(grant);

        let (message, grant) = capability_status(None, true, &helper);
        assert_eq!(message, "Configure a backend binary first");
        assert!(!grant);

        let backend_probe = Err::<bool, String>("getcap not installed".to_string());
        let (message, grant) = capability_status(Some(&backend_probe), true, &helper);
        assert!(message.contains("Cannot read capabilities"));
        assert!(!grant);
    }

    #[test]
    fn antidpi_caps_missing_offers_grant_when_backend_and_helper_are_healthy() {
        let mut full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        full.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(false)),
            false,
            true,
        );
        let backend_ready = Ok::<bool, String>(true);

        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert_eq!(
            message,
            tr("Anti-DPI helper lacks cap_net_admin or cap_net_raw; grant again")
        );
        assert!(grant);

        let (message, grant) = capability_status(Some(&backend_ready), false, &full);
        assert_eq!(
            message,
            tr("Anti-DPI helper lacks cap_net_admin or cap_net_raw; grant again")
        );
        assert!(grant);
    }

    #[test]
    fn unreadable_antidpi_probe_reports_without_grant() {
        let mut full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        full.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Err("getcap crashed".to_string())),
            false,
            true,
        );
        let backend_missing = Ok::<bool, String>(false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &full);
        let prefix = tr("Cannot read anti-DPI capabilities");
        assert!(message.starts_with(&prefix), "{message}");
        assert!(message.contains("getcap crashed"), "{message}");
        assert!(!grant);

        full.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::ProbeFailed("metadata unreadable".to_string()),
            None,
            false,
            false,
        );
        let (message, grant) = capability_status(Some(&backend_missing), true, &full);
        assert!(message.contains("Backend lacks CAP_NET_ADMIN"), "{message}");
        assert!(
            message.contains("install the distribution package"),
            "{message}"
        );
        assert!(grant);
    }

    #[test]
    fn ready_antidpi_changes_no_backend_or_helper_message() {
        let helper = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &helper);
        assert_eq!(message, "CAP_NET_ADMIN granted");
        assert!(!grant);

        let backend_missing = Ok::<bool, String>(false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &helper);
        assert_eq!(message, "Backend lacks CAP_NET_ADMIN");
        assert!(grant);
    }

    #[test]
    fn stale_antidpi_helper_offers_grant() {
        let mut full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        full.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            true,
            true,
        );
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert_eq!(
            message,
            tr("Installed anti-DPI helper is out of date; grant again")
        );
        assert!(grant);
    }

    #[test]
    fn antidpi_missing_helper_grant_tracks_the_install_source() {
        let mut full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        let backend_ready = Ok::<bool, String>(true);

        full.antidpi = antidpi_probe(v2ray_rs_process::HelperAccess::Missing, None, false, true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert_eq!(
            message,
            tr("Anti-DPI helper needs installing before the anti-DPI engine can start")
        );
        assert!(grant);

        full.antidpi = antidpi_probe(v2ray_rs_process::HelperAccess::Missing, None, false, false);
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert!(message.contains("not found"), "{message}");
        assert!(!grant);
    }

    #[test]
    fn antidpi_enrollment_and_permissions_offer_grant_terminal_ones_do_not() {
        let backend_ready = Ok::<bool, String>(true);
        for (access, expect_grant) in [
            (v2ray_rs_process::HelperAccess::EnrollmentRequired, true),
            (v2ray_rs_process::HelperAccess::Permissions, true),
            (v2ray_rs_process::HelperAccess::ReloginRequired, false),
            (v2ray_rs_process::HelperAccess::NoExec, false),
        ] {
            let mut full = probe(
                v2ray_rs_process::HelperAccess::Ready,
                Some(Ok(true)),
                false,
                false,
            );
            full.antidpi = antidpi_probe(access, None, false, true);
            let (message, grant) = capability_status(Some(&backend_ready), true, &full);
            assert!(message.contains("anti-DPI"), "{message}");
            assert_eq!(grant, expect_grant, "{message}");
        }
    }

    #[test]
    fn tun_only_missing_backend_caps_with_broken_managed_helper() {
        let mut full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        full.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(false)),
            false,
            true,
        );
        let backend_missing = Ok::<bool, String>(false);
        let (message, grant) = capability_status(Some(&backend_missing), false, &full);
        assert!(message.contains("Backend lacks CAP_NET_ADMIN"), "{message}");
        assert!(
            message.contains("lacks cap_net_admin or cap_net_raw"),
            "{message}"
        );
        assert!(grant);
    }

    #[test]
    fn path_only_unmanaged_helper_shows_package_guidance() {
        let mut full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        let guidance =
            tr("Anti-DPI helper is not managed by v2ray-rs; install the distribution package");

        full.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(false)),
            false,
            false,
        );
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert_eq!(message, guidance);
        assert!(!grant);

        let backend_missing = Ok::<bool, String>(false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &full);
        assert!(message.contains("Backend lacks CAP_NET_ADMIN"), "{message}");
        assert!(
            message.contains("install the distribution package"),
            "{message}"
        );
        assert!(grant);

        full.antidpi = antidpi_probe(v2ray_rs_process::HelperAccess::Missing, None, false, false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &full);
        assert!(message.contains("not found"), "{message}");
        assert!(message.contains("Backend lacks CAP_NET_ADMIN"), "{message}");
        assert!(grant);
    }

    #[test]
    fn grant_eligible_stale_helper_offers_grant() {
        let mut full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        full.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            true,
            true,
        );
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert_eq!(
            message,
            tr("Installed anti-DPI helper is out of date; grant again")
        );
        assert!(grant);

        let backend_missing = Ok::<bool, String>(false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &full);
        assert!(message.contains("Backend lacks CAP_NET_ADMIN"), "{message}");
        assert!(message.contains("out of date"), "{message}");
        assert!(grant);

        full.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            true,
            false,
        );
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert_eq!(
            message,
            tr("Anti-DPI helper is not managed by v2ray-rs; install the distribution package")
        );
        assert!(!grant);
    }

    #[test]
    fn grant_confirmation_requires_verified_targets() {
        let backend_ready = Some(&Ok::<bool, String>(true));
        let full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        let targets = v2ray_rs_process::GrantedTargets {
            backend: PathBuf::from("/usr/bin/xray"),
            helper: full.helper.clone(),
            antidpi: None,
        };
        assert!(grant_confirmed(backend_ready, true, &targets, &full));

        let mut capsless = full.clone();
        capsless.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(false)),
            false,
            true,
        );
        let targeted = v2ray_rs_process::GrantedTargets {
            antidpi: Some(full.antidpi.path.clone()),
            ..targets.clone()
        };
        assert!(!grant_confirmed(backend_ready, true, &targeted, &capsless));
        assert!(grant_confirmed(backend_ready, true, &targets, &capsless));

        let mut unmanaged = full.clone();
        unmanaged.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(false)),
            false,
            false,
        );
        assert!(grant_confirmed(backend_ready, true, &targets, &unmanaged));

        let mut relocated = full.clone();
        relocated.antidpi.path = PathBuf::from("/home/user/.local/bin/v2ray-rs-antidpi");
        assert!(!grant_confirmed(backend_ready, true, &targeted, &relocated));
        let mut moved_helper = full.clone();
        moved_helper.helper = PathBuf::from("/run/user/1000/bin/v2ray-rs-netctl");
        assert!(!grant_confirmed(
            backend_ready,
            true,
            &targets,
            &moved_helper
        ));

        let unreadable = Err::<bool, String>("getcap missing".to_string());
        assert!(!grant_confirmed(Some(&unreadable), true, &targets, &full));
    }

    #[test]
    fn receipt_does_not_confirm_a_relogin_blocked_helper() {
        let backend_ready = Some(&Ok::<bool, String>(true));
        let full = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        let targets = v2ray_rs_process::GrantedTargets {
            backend: PathBuf::from("/usr/bin/xray"),
            helper: full.helper.clone(),
            antidpi: Some(full.antidpi.path.clone()),
        };

        let mut route_blocked = probe(
            v2ray_rs_process::HelperAccess::ReloginRequired,
            None,
            false,
            false,
        );
        route_blocked.antidpi = full.antidpi.clone();
        assert!(!grant_confirmed(
            backend_ready,
            true,
            &targets,
            &route_blocked
        ));

        let mut antidpi_blocked = full.clone();
        antidpi_blocked.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::ReloginRequired,
            None,
            false,
            true,
        );
        assert!(!grant_confirmed(
            backend_ready,
            true,
            &targets,
            &antidpi_blocked
        ));
    }

    #[test]
    fn relocating_grant_confirmation_uses_receipt_destinations() {
        let backend_ready = Some(&Ok::<bool, String>(true));
        let bundled_helper = PathBuf::from("/tmp/appimg/bin/v2ray-rs-netctl");
        let bundled_antidpi = PathBuf::from("/tmp/appimg/bin/v2ray-rs-antidpi");
        let relocated_helper = PathBuf::from("/usr/local/lib/v2ray-rs/v2ray-rs-netctl");
        let relocated_antidpi = PathBuf::from("/usr/local/lib/v2ray-rs/v2ray-rs-antidpi");

        let targets = v2ray_rs_process::GrantedTargets {
            backend: PathBuf::from("/usr/bin/xray"),
            helper: relocated_helper.clone(),
            antidpi: Some(relocated_antidpi.clone()),
        };

        let mut relocated = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        relocated.helper = relocated_helper.clone();
        relocated.antidpi.path = relocated_antidpi.clone();
        assert!(grant_confirmed(backend_ready, true, &targets, &relocated));
        assert!(grant_confirmed(backend_ready, false, &targets, &relocated));

        let mut still_bundled = relocated.clone();
        still_bundled.helper = bundled_helper.clone();
        assert!(!grant_confirmed(
            backend_ready,
            false,
            &targets,
            &still_bundled
        ));
        let mut stale_antidpi = relocated.clone();
        stale_antidpi.antidpi.path = bundled_antidpi.clone();
        assert!(!grant_confirmed(
            backend_ready,
            false,
            &targets,
            &stale_antidpi
        ));

        let inplace = v2ray_rs_process::GrantedTargets {
            backend: PathBuf::from("/usr/bin/xray"),
            helper: bundled_helper.clone(),
            antidpi: Some(bundled_antidpi.clone()),
        };
        let mut inplace_probe = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        inplace_probe.helper = bundled_helper.clone();
        inplace_probe.antidpi.path = bundled_antidpi.clone();
        assert!(grant_confirmed(
            backend_ready,
            true,
            &inplace,
            &inplace_probe
        ));

        let helper_only = v2ray_rs_process::GrantedTargets {
            antidpi: None,
            ..inplace
        };
        let mut fixable = inplace_probe.clone();
        fixable.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(false)),
            false,
            true,
        );
        assert!(grant_confirmed(
            backend_ready,
            false,
            &helper_only,
            &fixable
        ));

        let mut terminal = fixable.clone();
        terminal.antidpi = antidpi_probe(v2ray_rs_process::HelperAccess::NoExec, None, false, true);
        assert!(!grant_confirmed(
            backend_ready,
            false,
            &helper_only,
            &terminal
        ));
    }

    #[test]
    fn healthy_helper_elsewhere_does_not_confirm_the_receipt() {
        let backend_ready = Some(&Ok::<bool, String>(true));
        let targets = v2ray_rs_process::GrantedTargets {
            backend: PathBuf::from("/usr/bin/xray"),
            helper: PathBuf::from("/usr/local/lib/v2ray-rs/v2ray-rs-netctl"),
            antidpi: Some(PathBuf::from("/usr/local/lib/v2ray-rs/v2ray-rs-antidpi")),
        };

        let mut wrong_helper = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(true)),
            false,
            false,
        );
        wrong_helper.helper = PathBuf::from("/usr/local/bin/v2ray-rs-netctl");
        assert!(!grant_confirmed(
            backend_ready,
            true,
            &targets,
            &wrong_helper
        ));
        assert!(!grant_confirmed(
            backend_ready,
            false,
            &targets,
            &wrong_helper
        ));

        let mut wrong_antidpi = wrong_helper.clone();
        wrong_antidpi.helper = targets.helper.clone();
        wrong_antidpi.antidpi.path = PathBuf::from("/usr/local/bin/v2ray-rs-antidpi");
        assert!(!grant_confirmed(
            backend_ready,
            true,
            &targets,
            &wrong_antidpi
        ));

        let mut unresolved = wrong_antidpi.clone();
        unresolved.antidpi.path = PathBuf::from("v2ray-rs-antidpi");
        assert!(!grant_confirmed(backend_ready, true, &targets, &unresolved));

        let untargeted = v2ray_rs_process::GrantedTargets {
            antidpi: None,
            ..targets
        };
        assert!(grant_confirmed(
            backend_ready,
            false,
            &untargeted,
            &wrong_antidpi
        ));
    }

    #[test]
    fn route_helper_repair_keeps_unmanaged_antidpi_guidance_visible() {
        let mut helper = probe(
            v2ray_rs_process::HelperAccess::Ready,
            Some(Ok(false)),
            false,
            false,
        );
        helper.antidpi = antidpi_probe(
            v2ray_rs_process::HelperAccess::ProbeFailed("metadata unreadable".to_string()),
            None,
            false,
            false,
        );
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &helper);
        assert!(message.contains("lacks CAP_NET_ADMIN"), "{message}");
        assert!(
            message.contains("install the distribution package"),
            "{message}"
        );
        assert!(grant);
    }

    #[test]
    fn first_time_relocating_grant_stays_offered_when_helpers_are_absent() {
        let mut helper = probe(v2ray_rs_process::HelperAccess::Missing, None, false, true);
        helper.antidpi = antidpi_probe(v2ray_rs_process::HelperAccess::Missing, None, false, true);
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &helper);
        assert!(message.contains("needs installing"), "{message}");
        assert!(grant);
    }
}
