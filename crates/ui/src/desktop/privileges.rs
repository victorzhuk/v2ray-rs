use std::path::{Path, PathBuf};

use v2ray_rs_protocol::{HelperAccess, PrivilegesReport, RuntimeMode};

use crate::i18n::tr;

pub(crate) const BACKEND_CAPS: &str = "cap_net_admin,cap_net_bind_service,cap_net_raw+ep";
pub(crate) const HELPER_CAPS: &str = "cap_net_admin+ep";
pub(crate) const ANTIDPI_CAPS: &str = "cap_net_admin,cap_net_raw+ep";
pub(crate) const HELPER_GROUP: &str = "v2ray-rs";
#[cfg(feature = "gpui-ui")]
pub(crate) const BYPASS_USER: &str = "v2ray-rs-bypass";

/// Manual `setcap` command shown to the user when an automatic grant is not
/// possible.
pub(crate) fn manual_command(path: &Path, caps: &str) -> String {
    format!(
        "sudo setcap {} {}",
        shell_quote(caps),
        shell_quote(&path.display().to_string())
    )
}

fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// Projection of the route-helper and anti-DPI-helper facts from a daemon
/// `PrivilegesReport`. Collected by the daemon, never probed in the UI.
#[derive(Clone)]
pub(crate) struct HelperProbe {
    pub(crate) helper: PathBuf,
    pub(crate) access: HelperAccess,
    pub(crate) capability: Option<Result<bool, String>>,
    pub(crate) stale: bool,
    pub(crate) missing_installable: bool,
    pub(crate) antidpi: AntiDpiProbe,
}

/// Projection of the resolved anti-DPI helper facts from a daemon
/// `PrivilegesReport`.
#[derive(Clone)]
pub(crate) struct AntiDpiProbe {
    pub(crate) path: PathBuf,
    pub(crate) access: HelperAccess,
    pub(crate) capability: Option<Result<bool, String>>,
    pub(crate) stale: bool,
    pub(crate) grant_eligible: bool,
}

/// Projection of the `v2ray-rs-run` wrapper and bypass system user facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct BypassProbe {
    pub(crate) wrapper_on_disk: bool,
    pub(crate) bypass_user_exists: bool,
}

impl HelperProbe {
    pub(crate) fn from_report(report: &PrivilegesReport) -> Self {
        let access = report.helper.clone();
        let ready = access == HelperAccess::Ready;
        let capability = ready.then(|| match &report.net_admin_error {
            Some(err) => Err(err.clone()),
            None => Ok(report.net_admin),
        });
        let stale = ready && report.helper_stale;
        Self {
            helper: report.helper_path.clone(),
            access,
            capability,
            stale,
            missing_installable: report.relocation_required,
            antidpi: AntiDpiProbe::from_report(report),
        }
    }
}

impl AntiDpiProbe {
    pub(crate) fn from_report(report: &PrivilegesReport) -> Self {
        let access = report.antidpi_access.clone();
        let ready = access == HelperAccess::Ready;
        let capability = ready.then(|| match &report.antidpi_caps_error {
            Some(err) => Err(err.clone()),
            None => Ok(report.antidpi_caps),
        });
        let stale = ready && report.antidpi_stale;
        Self {
            path: report.antidpi_path.clone(),
            access,
            capability,
            stale,
            grant_eligible: report.grant_eligible,
        }
    }
}

impl BypassProbe {
    pub(crate) fn from_report(report: &PrivilegesReport) -> Self {
        Self {
            wrapper_on_disk: report.bypass_wrapper_on_disk,
            bypass_user_exists: report.bypass_user_exists,
        }
    }
}

/// Shared projection of one daemon privilege report and the runtime mode the
/// frontends must apply to the grant action.
#[derive(Clone)]
pub(crate) struct Privileges {
    helper: HelperProbe,
    bypass: BypassProbe,
    runtime_mode: RuntimeMode,
    backend_net_admin: Result<bool, String>,
}

/// What both frontends render for the TUN capability row and the grant flow.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CapabilityStatus {
    pub(crate) message: String,
    pub(crate) grant_visible: bool,
    pub(crate) tun_ready: bool,
    pub(crate) antidpi_ready: bool,
    pub(crate) admin_commands: Vec<String>,
}

impl Privileges {
    pub(crate) fn from_report(report: &PrivilegesReport, runtime_mode: RuntimeMode) -> Self {
        let backend_net_admin = match &report.backend_net_admin_error {
            Some(err) => Err(err.clone()),
            None => Ok(report.backend_net_admin),
        };
        Self {
            helper: HelperProbe::from_report(report),
            bypass: BypassProbe::from_report(report),
            runtime_mode,
            backend_net_admin,
        }
    }

    #[cfg(test)]
    pub(crate) fn helper(&self) -> &HelperProbe {
        &self.helper
    }

    pub(crate) fn bypass(&self) -> BypassProbe {
        self.bypass
    }

    #[cfg(test)]
    pub(crate) fn runtime_mode(&self) -> RuntimeMode {
        self.runtime_mode
    }

    #[cfg(any(test, feature = "gpui-ui"))]
    pub(crate) fn grant_available(&self) -> bool {
        self.runtime_mode == RuntimeMode::User
    }

    /// Chooses the capability row's state for the selected backend and helper
    /// requirement. User mode keeps the grant action for fixable states; system
    /// mode never offers a grant and shows package guidance with the exact
    /// admin commands instead.
    pub(crate) fn status(&self, helper_needed: bool, backend: Option<&Path>) -> CapabilityStatus {
        let backend_caps = backend.map(|_| self.backend_net_admin.clone());
        let (message, mut grant_visible) =
            capability_status(backend_caps.as_ref(), helper_needed, &self.helper);
        let tun_ready = matches!(backend_caps.as_ref(), Some(Ok(true)))
            && (!helper_needed || helper_install_reason(&self.helper).is_none());
        let antidpi_ready = matches!(
            antidpi_install_reason(&self.helper.antidpi),
            AntidpiVerdict::Ready
        );
        if self.runtime_mode == RuntimeMode::System
            && backend.is_some()
            && (!tun_ready || !antidpi_ready)
        {
            grant_visible = false;
            let commands =
                system_admin_commands(&self.helper, backend_caps.as_ref(), backend, helper_needed);
            let message = system_guidance(&message, &commands);
            return CapabilityStatus {
                message,
                grant_visible,
                tun_ready,
                antidpi_ready,
                admin_commands: commands,
            };
        }
        CapabilityStatus {
            message,
            grant_visible,
            tun_ready,
            antidpi_ready,
            admin_commands: Vec::new(),
        }
    }

    /// Whether a completed daemon grant verifies the destinations it reports.
    /// The daemon returns a fresh report after elevation, so the report paths
    /// are the targets that must be healthy.
    #[cfg(any(test, feature = "gtk-ui"))]
    pub(crate) fn grant_confirmed(&self, helper_needed: bool, backend: Option<&Path>) -> bool {
        let status = self.status(helper_needed, backend);
        if !status.tun_ready {
            return false;
        }
        let antidpi = antidpi_install_reason(&self.helper.antidpi);
        if self.helper.antidpi.grant_eligible {
            matches!(antidpi, AntidpiVerdict::Ready)
        } else {
            !matches!(antidpi, AntidpiVerdict::Terminal(_))
        }
    }
}

fn helper_access_error(path: &Path, access: &HelperAccess) -> Option<String> {
    Some(match access {
        HelperAccess::Ready => return None,
        HelperAccess::Missing => "route helper v2ray-rs-netctl not found".to_string(),
        HelperAccess::EnrollmentRequired => {
            "TUN access requires membership in the v2ray-rs group. Grant TUN privileges to enroll this account".to_string()
        }
        HelperAccess::ReloginRequired => "log out and back in to finish enabling TUN".to_string(),
        HelperAccess::Permissions => format!(
            "route helper {} must be owned by root:v2ray-rs with mode 0750. Grant TUN privileges to repair it",
            path.display()
        ),
        HelperAccess::NoExec => format!(
            "route helper {} is on a noexec filesystem. Move or reinstall it on an executable filesystem",
            path.display()
        ),
        HelperAccess::ProbeFailed { detail } => {
            format!("could not verify route helper {}: {detail}", path.display())
        }
    })
}

fn antidpi_access_error(path: &Path, access: &HelperAccess) -> Option<String> {
    Some(match access {
        HelperAccess::Ready => return None,
        HelperAccess::Missing => {
            "anti-DPI helper v2ray-rs-antidpi not found; install the v2ray-rs distribution package"
                .to_string()
        }
        HelperAccess::EnrollmentRequired => {
            "anti-DPI access requires membership in the v2ray-rs group. Grant anti-DPI privileges to enroll this account".to_string()
        }
        HelperAccess::ReloginRequired => {
            "log out and back in to finish enabling the anti-DPI engine".to_string()
        }
        HelperAccess::Permissions => format!(
            "anti-DPI helper {} must be owned by root:v2ray-rs with mode 0750. Grant anti-DPI privileges to repair it",
            path.display()
        ),
        HelperAccess::NoExec => format!(
            "anti-DPI helper {} is on a noexec filesystem. Move or reinstall it on an executable filesystem",
            path.display()
        ),
        HelperAccess::ProbeFailed { detail } => {
            format!("could not verify anti-DPI helper {}: {detail}", path.display())
        }
    })
}

/// Maps the probed helper facts to `(message, grant_visible)`, or `None` when
/// the helper is fully ready.
pub(crate) fn helper_install_reason(probe: &HelperProbe) -> Option<(String, bool)> {
    match &probe.access {
        HelperAccess::Ready => {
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
        HelperAccess::Missing => {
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
        access @ (HelperAccess::EnrollmentRequired | HelperAccess::Permissions) => Some((
            helper_access_error(&probe.helper, access)
                .expect("non-Ready access always maps to an error"),
            true,
        )),
        access @ (HelperAccess::ReloginRequired
        | HelperAccess::NoExec
        | HelperAccess::ProbeFailed { .. }) => Some((
            helper_access_error(&probe.helper, access)
                .expect("non-Ready access always maps to an error"),
            false,
        )),
    }
}

/// How the capability row treats the optional anti-DPI helper.
#[derive(Debug, Clone, PartialEq, Eq)]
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
        HelperAccess::Ready => {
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
        HelperAccess::Missing => {
            if probe.grant_eligible {
                AntidpiVerdict::Fixable(tr(
                    "Anti-DPI helper needs installing before the anti-DPI engine can start",
                ))
            } else {
                AntidpiVerdict::PackageRepair(
                    antidpi_access_error(&probe.path, &probe.access)
                        .expect("non-Ready access always maps to an error"),
                )
            }
        }
        access @ (HelperAccess::EnrollmentRequired | HelperAccess::Permissions) => classify(
            true,
            antidpi_access_error(&probe.path, access)
                .expect("non-Ready access always maps to an error"),
        ),
        access @ (HelperAccess::ReloginRequired
        | HelperAccess::NoExec
        | HelperAccess::ProbeFailed { .. }) => classify(
            false,
            antidpi_access_error(&probe.path, access)
                .expect("non-Ready access always maps to an error"),
        ),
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

fn system_admin_commands(
    probe: &HelperProbe,
    backend_caps: Option<&Result<bool, String>>,
    backend: Option<&Path>,
    helper_needed: bool,
) -> Vec<String> {
    let mut commands = Vec::new();
    let mut enrolled = false;
    if helper_needed && helper_install_reason(probe).is_some() {
        add_access_commands(
            &mut commands,
            &mut enrolled,
            &probe.helper,
            &probe.access,
            HELPER_CAPS,
        );
    }
    if matches!(
        antidpi_install_reason(&probe.antidpi),
        AntidpiVerdict::Fixable(_)
    ) {
        add_access_commands(
            &mut commands,
            &mut enrolled,
            &probe.antidpi.path,
            &probe.antidpi.access,
            ANTIDPI_CAPS,
        );
    }
    if matches!(backend_caps, Some(Ok(false)))
        && let Some(path) = backend
    {
        push_unique(&mut commands, manual_command(path, BACKEND_CAPS));
    }
    if enrolled {
        push_unique(
            &mut commands,
            format!("sudo usermod -aG {} $USER", HELPER_GROUP),
        );
    }
    commands
}

fn add_access_commands(
    commands: &mut Vec<String>,
    enrolled: &mut bool,
    path: &Path,
    access: &HelperAccess,
    caps: &str,
) {
    match access {
        HelperAccess::Ready => push_unique(commands, manual_command(path, caps)),
        HelperAccess::EnrollmentRequired | HelperAccess::ReloginRequired => *enrolled = true,
        HelperAccess::Permissions => {
            push_unique(
                commands,
                format!(
                    "sudo chown 'root:{}' {}",
                    HELPER_GROUP,
                    shell_quote(&path.display().to_string())
                ),
            );
            push_unique(
                commands,
                format!(
                    "sudo chmod 0750 {}",
                    shell_quote(&path.display().to_string())
                ),
            );
            push_unique(commands, manual_command(path, caps));
        }
        HelperAccess::Missing | HelperAccess::NoExec | HelperAccess::ProbeFailed { .. } => {}
    }
}

fn push_unique(commands: &mut Vec<String>, command: String) {
    if !commands.contains(&command) {
        commands.push(command);
    }
}

fn system_guidance(base: &str, commands: &[String]) -> String {
    let guidance = tr(
        "privilege grant is unavailable from the system daemon; install the v2ray-rs distribution package or ask an administrator",
    );
    if commands.is_empty() {
        format!("{base}; {guidance}")
    } else {
        format!("{base}; {guidance}: {}", commands.join("; "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn probe(
        access: HelperAccess,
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
            antidpi: antidpi_probe(HelperAccess::Ready, Some(Ok(true)), false, true),
        }
    }

    fn antidpi_probe(
        access: HelperAccess,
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

    fn sample_report(
        helper: HelperAccess,
        net_admin: Result<bool, String>,
        antidpi_access: HelperAccess,
        antidpi_caps: Result<bool, String>,
        grant_eligible: bool,
    ) -> PrivilegesReport {
        let (net_admin, net_admin_error) = match net_admin {
            Ok(value) => (value, None),
            Err(err) => (false, Some(err)),
        };
        let (antidpi_caps, antidpi_caps_error) = match antidpi_caps {
            Ok(value) => (value, None),
            Err(err) => (false, Some(err)),
        };
        let backend_net_admin = net_admin;
        let backend_net_admin_error = net_admin_error.clone();
        PrivilegesReport {
            helper,
            helper_path: PathBuf::from("/usr/local/bin/v2ray-rs-netctl"),
            antidpi_path: PathBuf::from("/usr/local/bin/v2ray-rs-antidpi"),
            antidpi_access,
            antidpi_caps,
            antidpi_caps_error,
            net_admin,
            net_admin_error,
            backend_net_admin,
            backend_net_admin_error,
            grant_eligible,
            host_ipv6: false,
            helper_stale: false,
            antidpi_stale: false,
            relocation_required: false,
            bypass_wrapper_on_disk: true,
            bypass_user_exists: true,
        }
    }

    fn set_backend_capability(report: &mut PrivilegesReport, caps: Result<bool, String>) {
        let (value, error) = match caps {
            Ok(value) => (value, None),
            Err(err) => (false, Some(err)),
        };
        report.backend_net_admin = value;
        report.backend_net_admin_error = error;
    }

    #[test]
    fn report_projection_maps_helper_antidpi_and_bypass() {
        let mut report = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Missing,
            Ok(false),
            false,
        );
        report.helper_stale = true;
        report.antidpi_stale = true;
        report.relocation_required = true;
        report.bypass_wrapper_on_disk = false;
        report.bypass_user_exists = false;
        let privileges = Privileges::from_report(&report, RuntimeMode::System);
        let helper = privileges.helper();
        assert_eq!(helper.helper, report.helper_path);
        assert_eq!(helper.access, HelperAccess::Ready);
        assert_eq!(helper.capability, Some(Ok(true)));
        assert!(helper.stale);
        assert!(helper.missing_installable);
        assert_eq!(helper.antidpi.path, report.antidpi_path);
        assert_eq!(helper.antidpi.access, HelperAccess::Missing);
        assert_eq!(helper.antidpi.capability, None);
        assert!(!helper.antidpi.stale);
        assert!(!helper.antidpi.grant_eligible);
        assert_eq!(
            privileges.bypass(),
            BypassProbe {
                wrapper_on_disk: false,
                bypass_user_exists: false,
            }
        );
        assert_eq!(privileges.runtime_mode(), RuntimeMode::System);
        assert!(!privileges.grant_available());
    }

    #[test]
    fn helper_and_backend_capabilities_are_projected_independently() {
        let backend = Path::new("/usr/bin/xray");

        let mut helper_missing = sample_report(
            HelperAccess::Ready,
            Ok(false),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        set_backend_capability(&mut helper_missing, Ok(true));
        let privileges = Privileges::from_report(&helper_missing, RuntimeMode::User);
        assert_eq!(
            privileges.helper().capability,
            Some(Ok(false)),
            "helper probe must come from net_admin"
        );
        let status = privileges.status(true, Some(backend));
        assert_eq!(status.message, "Route helper lacks CAP_NET_ADMIN");
        assert!(status.grant_visible);
        assert!(!status.tun_ready);

        let mut backend_missing = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        set_backend_capability(&mut backend_missing, Ok(false));
        let privileges = Privileges::from_report(&backend_missing, RuntimeMode::User);
        assert_eq!(privileges.helper().capability, Some(Ok(true)));
        let status = privileges.status(true, Some(backend));
        assert_eq!(status.message, "Backend lacks CAP_NET_ADMIN");
        assert!(status.grant_visible);
        assert!(!status.tun_ready);

        let system = Privileges::from_report(&backend_missing, RuntimeMode::System);
        let status = system.status(true, Some(backend));
        assert_eq!(
            status.admin_commands,
            vec![
                "sudo setcap 'cap_net_admin,cap_net_bind_service,cap_net_raw+ep' '/usr/bin/xray'"
                    .to_string(),
            ],
            "only the lacking backend needs a manual command"
        );
    }

    #[test]
    fn differing_helper_and_backend_probe_errors_stay_separate() {
        let backend = Path::new("/usr/bin/xray");

        let mut backend_error = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        set_backend_capability(&mut backend_error, Err("backend getcap failed".to_string()));
        let privileges = Privileges::from_report(&backend_error, RuntimeMode::User);
        assert_eq!(privileges.helper().capability, Some(Ok(true)));
        let status = privileges.status(true, Some(backend));
        assert_eq!(
            status.message,
            "Cannot read capabilities: backend getcap failed"
        );
        assert!(!status.grant_visible);
        assert!(!status.tun_ready);

        let helper_error = sample_report(
            HelperAccess::Ready,
            Err("helper getcap failed".to_string()),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let mut helper_error = helper_error;
        set_backend_capability(&mut helper_error, Ok(true));
        let privileges = Privileges::from_report(&helper_error, RuntimeMode::User);
        let status = privileges.status(true, Some(backend));
        assert_eq!(
            status.message,
            "Cannot read capabilities: helper getcap failed"
        );
        assert!(!status.grant_visible);
        assert!(!status.tun_ready);
    }

    #[test]
    fn report_projection_keeps_capability_errors() {
        let report = sample_report(
            HelperAccess::Ready,
            Err("getcap crashed".to_string()),
            HelperAccess::Ready,
            Err("getcap crashed".to_string()),
            true,
        );
        let privileges = Privileges::from_report(&report, RuntimeMode::User);
        let helper = privileges.helper();
        assert_eq!(helper.capability, Some(Err("getcap crashed".to_string())));
        assert_eq!(
            helper.antidpi.capability,
            Some(Err("getcap crashed".to_string()))
        );
    }

    #[test]
    fn manual_command_quotes_caps_and_path() {
        assert_eq!(
            manual_command(Path::new("/usr/bin/xray"), BACKEND_CAPS),
            "sudo setcap 'cap_net_admin,cap_net_bind_service,cap_net_raw+ep' '/usr/bin/xray'"
        );
        assert_eq!(
            manual_command(Path::new("/opt/it's/xray"), BACKEND_CAPS),
            "sudo setcap 'cap_net_admin,cap_net_bind_service,cap_net_raw+ep' '/opt/it'\\''s/xray'"
        );
    }

    #[test]
    fn system_mode_replaces_grant_with_package_guidance_and_admin_commands() {
        let report = sample_report(
            HelperAccess::Ready,
            Ok(false),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let backend = Path::new("/usr/bin/xray");
        let system = Privileges::from_report(&report, RuntimeMode::System);
        let status = system.status(true, Some(backend));
        assert!(!status.grant_visible);
        assert!(!status.tun_ready);
        assert!(status.antidpi_ready);
        assert!(
            status.message.contains("system daemon"),
            "{}",
            status.message
        );
        assert!(
            status
                .message
                .contains("install the v2ray-rs distribution package"),
            "{}",
            status.message
        );
        assert_eq!(
            status.admin_commands,
            vec![
                "sudo setcap 'cap_net_admin+ep' '/usr/local/bin/v2ray-rs-netctl'".to_string(),
                "sudo setcap 'cap_net_admin,cap_net_bind_service,cap_net_raw+ep' '/usr/bin/xray'"
                    .to_string(),
            ]
        );
        for command in &status.admin_commands {
            assert!(status.message.contains(command), "{}", status.message);
        }

        let user = Privileges::from_report(&report, RuntimeMode::User);
        let status = user.status(true, Some(backend));
        assert!(status.grant_visible);
        assert_eq!(status.message, "Backend lacks CAP_NET_ADMIN");
        assert!(status.admin_commands.is_empty());
    }

    #[test]
    fn system_mode_ready_row_stays_silent() {
        let report = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let system = Privileges::from_report(&report, RuntimeMode::System);
        let status = system.status(true, Some(Path::new("/usr/bin/xray")));
        assert_eq!(status.message, "CAP_NET_ADMIN granted");
        assert!(!status.grant_visible);
        assert!(status.tun_ready);
        assert!(status.antidpi_ready);
        assert!(status.admin_commands.is_empty());
    }

    #[test]
    fn system_mode_enrollment_uses_exact_usermod_command() {
        let report = sample_report(
            HelperAccess::EnrollmentRequired,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let system = Privileges::from_report(&report, RuntimeMode::System);
        let status = system.status(true, Some(Path::new("/usr/bin/xray")));
        assert!(!status.grant_visible);
        assert_eq!(
            status.admin_commands,
            vec!["sudo usermod -aG v2ray-rs $USER".to_string()]
        );
        assert!(
            status.message.contains("TUN access requires membership"),
            "{}",
            status.message
        );
        assert!(
            status.message.contains("sudo usermod -aG v2ray-rs $USER"),
            "{}",
            status.message
        );
    }

    #[test]
    fn system_mode_missing_backend_keeps_configuration_message() {
        let report = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let system = Privileges::from_report(&report, RuntimeMode::System);
        let status = system.status(true, None);
        assert_eq!(status.message, "Configure a backend binary first");
        assert!(!status.grant_visible);
        assert!(status.admin_commands.is_empty());
    }

    #[test]
    fn system_mode_missing_helper_keeps_package_guidance_without_grant() {
        let report = sample_report(
            HelperAccess::Missing,
            Ok(false),
            HelperAccess::Missing,
            Ok(false),
            false,
        );
        let system = Privileges::from_report(&report, RuntimeMode::System);
        let status = system.status(true, Some(Path::new("/usr/bin/xray")));
        assert!(!status.grant_visible);
        assert!(
            status
                .message
                .contains("install the v2ray-rs distribution package"),
            "{}",
            status.message
        );
        assert!(
            status.message.contains("system daemon"),
            "{}",
            status.message
        );
        assert_eq!(
            status.admin_commands,
            vec![
                "sudo setcap 'cap_net_admin,cap_net_bind_service,cap_net_raw+ep' '/usr/bin/xray'"
                    .to_string(),
            ]
        );
    }

    #[test]
    fn ready_helper_with_capability_is_silent() {
        assert!(
            helper_install_reason(&probe(HelperAccess::Ready, Some(Ok(true)), false, false))
                .is_none()
        );
    }

    #[test]
    fn stale_relocated_helper_offers_grant() {
        let (message, grant) =
            helper_install_reason(&probe(HelperAccess::Ready, Some(Ok(true)), true, false))
                .expect("stale helper has a reason");
        assert!(message.contains("out of date"));
        assert!(grant);
    }

    #[test]
    fn missing_helper_capability_offers_grant() {
        let (message, grant) =
            helper_install_reason(&probe(HelperAccess::Ready, Some(Ok(false)), false, false))
                .expect("missing capability has a reason");
        assert!(message.contains("lacks CAP_NET_ADMIN"));
        assert!(grant);
    }

    #[test]
    fn failed_capability_probe_shows_error_without_grant() {
        let (message, grant) = helper_install_reason(&probe(
            HelperAccess::Ready,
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
        for access in [HelperAccess::EnrollmentRequired, HelperAccess::Permissions] {
            let (message, grant) = helper_install_reason(&probe(access, None, false, false))
                .expect("repairable access has a reason");
            assert!(grant, "{message}");
        }
    }

    #[test]
    fn relogin_noexec_and_probe_failure_show_error_without_grant() {
        for access in [
            HelperAccess::ReloginRequired,
            HelperAccess::NoExec,
            HelperAccess::ProbeFailed {
                detail: "mount unreadable".to_string(),
            },
        ] {
            let (message, grant) = helper_install_reason(&probe(access, None, false, false))
                .expect("nonrepairable access has a reason");
            assert!(!grant, "{message}");
        }
    }

    #[test]
    fn missing_helper_grant_tracks_relocation_source() {
        let (message, grant) =
            helper_install_reason(&probe(HelperAccess::Missing, None, false, true))
                .expect("missing helper has a reason");
        assert!(message.contains("needs installing"));
        assert!(grant);

        let (message, grant) =
            helper_install_reason(&probe(HelperAccess::Missing, None, false, false))
                .expect("missing helper has a reason");
        assert!(message.contains("distribution package"));
        assert!(!grant);
    }

    #[test]
    fn nonrepairable_helper_blocker_wins_over_backend_grant() {
        let helper = probe(HelperAccess::ReloginRequired, None, false, false);
        let backend_missing = Ok::<bool, String>(false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &helper);
        assert!(message.contains("log out and back in"));
        assert!(!grant);
    }

    #[test]
    fn helper_skipped_when_backend_does_not_need_it() {
        let helper = probe(HelperAccess::ReloginRequired, None, false, false);
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), false, &helper);
        assert_eq!(message, "CAP_NET_ADMIN granted");
        assert!(!grant);
    }

    #[test]
    fn backend_decisions_unchanged_by_ready_helper() {
        let helper = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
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
        let mut full = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
        full.antidpi = antidpi_probe(HelperAccess::Ready, Some(Ok(false)), false, true);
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
        let mut full = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
        full.antidpi = antidpi_probe(
            HelperAccess::Ready,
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
            HelperAccess::ProbeFailed {
                detail: "metadata unreadable".to_string(),
            },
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
        let helper = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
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
        let mut full = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
        full.antidpi = antidpi_probe(HelperAccess::Ready, Some(Ok(true)), true, true);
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
        let mut full = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
        let backend_ready = Ok::<bool, String>(true);

        full.antidpi = antidpi_probe(HelperAccess::Missing, None, false, true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert_eq!(
            message,
            tr("Anti-DPI helper needs installing before the anti-DPI engine can start")
        );
        assert!(grant);

        full.antidpi = antidpi_probe(HelperAccess::Missing, None, false, false);
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert!(message.contains("not found"), "{message}");
        assert!(!grant);
    }

    #[test]
    fn antidpi_enrollment_and_permissions_offer_grant_terminal_ones_do_not() {
        let backend_ready = Ok::<bool, String>(true);
        for (access, expect_grant) in [
            (HelperAccess::EnrollmentRequired, true),
            (HelperAccess::Permissions, true),
            (HelperAccess::ReloginRequired, false),
            (HelperAccess::NoExec, false),
        ] {
            let mut full = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
            full.antidpi = antidpi_probe(access, None, false, true);
            let (message, grant) = capability_status(Some(&backend_ready), true, &full);
            assert!(message.contains("anti-DPI"), "{message}");
            assert_eq!(grant, expect_grant, "{message}");
        }
    }

    #[test]
    fn tun_only_missing_backend_caps_with_broken_managed_helper() {
        let mut full = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
        full.antidpi = antidpi_probe(HelperAccess::Ready, Some(Ok(false)), false, true);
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
        let mut full = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
        let guidance =
            tr("Anti-DPI helper is not managed by v2ray-rs; install the distribution package");

        full.antidpi = antidpi_probe(HelperAccess::Ready, Some(Ok(false)), false, false);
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

        full.antidpi = antidpi_probe(HelperAccess::Missing, None, false, false);
        let (message, grant) = capability_status(Some(&backend_missing), true, &full);
        assert!(message.contains("not found"), "{message}");
        assert!(message.contains("Backend lacks CAP_NET_ADMIN"), "{message}");
        assert!(grant);
    }

    #[test]
    fn grant_eligible_stale_helper_offers_grant() {
        let mut full = probe(HelperAccess::Ready, Some(Ok(true)), false, false);
        full.antidpi = antidpi_probe(HelperAccess::Ready, Some(Ok(true)), true, true);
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

        full.antidpi = antidpi_probe(HelperAccess::Ready, Some(Ok(true)), true, false);
        let (message, grant) = capability_status(Some(&backend_ready), true, &full);
        assert_eq!(
            message,
            tr("Anti-DPI helper is not managed by v2ray-rs; install the distribution package")
        );
        assert!(!grant);
    }

    #[test]
    fn grant_confirmation_requires_verified_targets() {
        let backend = Path::new("/usr/bin/xray");
        let report = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let privileges = Privileges::from_report(&report, RuntimeMode::User);
        assert!(privileges.grant_confirmed(true, Some(backend)));

        let capsless = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(false),
            true,
        );
        let capsless = Privileges::from_report(&capsless, RuntimeMode::User);
        assert!(!capsless.grant_confirmed(true, Some(backend)));

        let unmanaged = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(false),
            false,
        );
        let unmanaged = Privileges::from_report(&unmanaged, RuntimeMode::User);
        assert!(unmanaged.grant_confirmed(true, Some(backend)));

        let unreadable = sample_report(
            HelperAccess::Ready,
            Err("getcap missing".to_string()),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let unreadable = Privileges::from_report(&unreadable, RuntimeMode::User);
        assert!(!unreadable.grant_confirmed(true, Some(backend)));
        assert!(!privileges.grant_confirmed(true, None));
    }

    #[test]
    fn receipt_does_not_confirm_a_relogin_blocked_helper() {
        let backend = Path::new("/usr/bin/xray");
        let route_blocked = sample_report(
            HelperAccess::ReloginRequired,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let route_blocked = Privileges::from_report(&route_blocked, RuntimeMode::User);
        assert!(!route_blocked.grant_confirmed(true, Some(backend)));

        let antidpi_blocked = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::ReloginRequired,
            Ok(true),
            true,
        );
        let antidpi_blocked = Privileges::from_report(&antidpi_blocked, RuntimeMode::User);
        assert!(!antidpi_blocked.grant_confirmed(true, Some(backend)));
    }

    #[test]
    fn relocating_grant_confirmation_uses_report_paths() {
        let backend = Path::new("/usr/bin/xray");
        let mut report = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        report.helper_path = PathBuf::from("/usr/local/lib/v2ray-rs/v2ray-rs-netctl");
        report.antidpi_path = PathBuf::from("/usr/local/lib/v2ray-rs/v2ray-rs-antidpi");
        let relocated = Privileges::from_report(&report, RuntimeMode::User);
        assert!(relocated.grant_confirmed(true, Some(backend)));
        assert!(relocated.grant_confirmed(false, Some(backend)));

        let mut fixable = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(false),
            true,
        );
        fixable.helper_path = report.helper_path.clone();
        fixable.antidpi_path = report.antidpi_path.clone();
        let fixable = Privileges::from_report(&fixable, RuntimeMode::User);
        assert!(!fixable.grant_confirmed(false, Some(backend)));

        let mut untargeted = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Ready,
            Ok(false),
            false,
        );
        untargeted.helper_path = report.helper_path.clone();
        let untargeted = Privileges::from_report(&untargeted, RuntimeMode::User);
        assert!(untargeted.grant_confirmed(false, Some(backend)));

        let terminal = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::NoExec,
            Ok(true),
            true,
        );
        let terminal = Privileges::from_report(&terminal, RuntimeMode::User);
        assert!(!terminal.grant_confirmed(false, Some(backend)));
    }

    #[test]
    fn missing_backend_or_unresolved_package_does_not_confirm() {
        let backend = Path::new("/usr/bin/xray");
        let report = sample_report(
            HelperAccess::Ready,
            Ok(true),
            HelperAccess::Missing,
            Ok(false),
            false,
        );
        let privileges = Privileges::from_report(&report, RuntimeMode::User);
        assert!(!privileges.grant_confirmed(true, None));
        assert!(privileges.grant_confirmed(false, Some(backend)));

        let missing_helper = sample_report(
            HelperAccess::Missing,
            Ok(true),
            HelperAccess::Ready,
            Ok(true),
            true,
        );
        let missing_helper = Privileges::from_report(&missing_helper, RuntimeMode::User);
        assert!(!missing_helper.grant_confirmed(true, Some(backend)));
    }

    #[test]
    fn route_helper_repair_keeps_unmanaged_antidpi_guidance_visible() {
        let mut helper = probe(HelperAccess::Ready, Some(Ok(false)), false, false);
        helper.antidpi = antidpi_probe(
            HelperAccess::ProbeFailed {
                detail: "metadata unreadable".to_string(),
            },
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
        let mut helper = probe(HelperAccess::Missing, None, false, true);
        helper.antidpi = antidpi_probe(HelperAccess::Missing, None, false, true);
        let backend_ready = Ok::<bool, String>(true);
        let (message, grant) = capability_status(Some(&backend_ready), true, &helper);
        assert!(message.contains("needs installing"), "{message}");
        assert!(grant);
    }
}
