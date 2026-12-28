use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
#[cfg(test)]
use std::time::Instant;

use ipnet::IpNet;
use tokio::io::{AsyncRead, BufReader};
use tokio::process::Command;
#[cfg(test)]
use tokio::time::sleep;

use crate::spawn::{MAX_HELPER_OUTPUT_LINES, MAX_LOG_LINE_BYTES, read_bounded_line};
use v2ray_rs_core::models::BackendType;

/// How long to wait for an xray TUN device to appear after spawn before giving up.
pub const DEVICE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a route helper invocation may run before it is killed.
pub const HELPER_TIMEOUT: Duration = Duration::from_secs(10);
const OUTPUT_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);

pub(crate) const HELPER_BIN: &str = "v2ray-rs-netctl";
const RUN_BIN: &str = "v2ray-rs-run";

/// Where the privileged grant installs helpers when the bundled copies sit on a
/// mount that ignores file capabilities, which is every AppImage. Root-owned and
/// off `$PATH`, so it can neither be tampered with by the invoking user nor
/// shadow a distribution package's `/usr/bin` copies.
pub const RELOCATE_DIR: &str = "/usr/local/lib/v2ray-rs";
/// Name of the dedicated unprivileged system user used for xray TUN bypass.
pub const BYPASS_USER: &str = "v2ray-rs-bypass";

#[derive(Debug, Clone)]
pub struct TunJournal {
    pub path: PathBuf,
    pub session_id: String,
}

/// Everything the process manager needs to drive TUN mode for a connection.
#[derive(Debug, Clone)]
pub struct TunRuntime {
    pub backend: BackendType,
    pub iface: String,
    pub addr_v4: String,
    pub addr_v6: Option<String>,
    pub helper_path: PathBuf,
    pub bypass_uid: Option<u32>,
    /// Steer port-53 traffic into the tunnel table. Without it a resolver on the
    /// local subnet is reached through the preserved LAN route, so the host
    /// resolves every name outside the tunnel.
    pub capture_dns: bool,
    /// Install the fail-closed fallback routes, so traffic has nowhere to go
    /// while the tunnel device is missing. xray only.
    pub strict: bool,
    /// Destinations routed through the main table instead of the tunnel. xray
    /// only; sing-box excludes them in its own config.
    pub exclude_routes: Vec<String>,
    /// Kernel ifindex captured when the device appeared. Passed to the helper
    /// so teardown refuses a link that reused the name after the backend died.
    pub device_ifindex: Option<u32>,
    pub journal: Option<TunJournal>,
}

impl TunRuntime {
    /// xray creates the TUN device but does not program routes on Linux, so it
    /// needs the privileged helper. sing-box self-routes via `auto_route`.
    pub fn needs_helper(&self) -> bool {
        self.backend == BackendType::Xray
    }
}

/// Resolves the route helper for execution.
pub fn helper_path() -> PathBuf {
    resolve_bin(HELPER_BIN)
}

/// Resolves the SUID run wrapper for execution.
pub fn run_path() -> PathBuf {
    resolve_bin(RUN_BIN)
}

pub(crate) fn resolve_bin(name: &str) -> PathBuf {
    let bundled = bundled_bin(name);
    let caps_ok = bundled
        .as_deref()
        .and_then(Path::parent)
        .is_none_or(crate::privilege::file_caps_supported);
    let relocated = relocated_bin(name);
    let path = std::env::var_os("PATH");
    resolve_bin_from(
        name,
        bundled.as_deref(),
        caps_ok,
        relocated.as_deref(),
        path.as_deref(),
    )
}

/// Selects an absolute path for `name` from the bundled, relocated, or
/// absolute `PATH` entries. When no copy exists it returns the standard
/// absolute system installation path `/usr/bin/<name>`: a bare name would make
/// the spawn perform its own PATH lookup, including relative and empty entries.
fn resolve_bin_from(
    name: &str,
    bundled: Option<&Path>,
    bundled_caps_ok: bool,
    relocated: Option<&Path>,
    path: Option<&std::ffi::OsStr>,
) -> PathBuf {
    let chosen = pick_bin(bundled, bundled_caps_ok, relocated, name);
    if chosen != Path::new(name) {
        return chosen;
    }
    path.and_then(|dirs| find_in_absolute_path(name, dirs))
        .unwrap_or_else(|| unresolved_bin(name))
}

fn unresolved_bin(name: &str) -> PathBuf {
    Path::new("/usr/bin").join(name)
}

/// Absolute directory entries of a `PATH` value. Relative and empty entries
/// are dropped: a caller-relative entry would resolve privileged programs
/// against the current directory.
pub(crate) fn absolute_path_entries(path: &std::ffi::OsStr) -> impl Iterator<Item = PathBuf> {
    std::env::split_paths(path).filter(|dir| !dir.as_os_str().is_empty() && dir.is_absolute())
}

/// Absolute path of an executable `name` found on `$PATH`, or `None`.
///
/// Only absolute PATH entries are consulted; relative entries are skipped so
/// the lookup can never depend on the current directory.
pub(crate) fn find_on_path(name: &str) -> Option<PathBuf> {
    let dirs = std::env::var_os("PATH")?;
    find_in_absolute_path(name, &dirs)
}

/// Absolute path of an executable `name` found among the absolute entries of
/// a `PATH` value, or `None`. Relative and empty entries are skipped.
pub(crate) fn find_in_absolute_path(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    absolute_path_entries(path)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable_file(candidate))
}

pub(crate) fn is_executable_file(path: &Path) -> bool {
    path.is_file() && nix::unistd::access(path, nix::unistd::AccessFlags::X_OK).is_ok()
}

pub(crate) fn flag_os(flag: &str, value: impl AsRef<std::ffi::OsStr>) -> std::ffi::OsString {
    let mut out = std::ffi::OsString::with_capacity(flag.len() + 1 + value.as_ref().len());
    out.push(flag);
    out.push("=");
    out.push(value.as_ref());
    out
}

/// Chooses which copy of `name` to run. Pure so the ordering can be tested
/// without a filesystem: `bundled`/`relocated` are the paths that exist, and
/// `bundled_caps_ok` is whether the bundled copy's mount honours file
/// capabilities.
///
/// A capable bundled copy always wins, so a leftover relocated copy can never
/// shadow a correctly installed distribution package. The bundled copy is still
/// preferred over `$PATH` when it cannot hold capabilities, so the failure is a
/// visible permission error rather than a silent jump to an unrelated binary.
fn pick_bin(
    bundled: Option<&Path>,
    bundled_caps_ok: bool,
    relocated: Option<&Path>,
    name: &str,
) -> PathBuf {
    match (bundled, relocated) {
        (Some(b), _) if bundled_caps_ok => b.to_path_buf(),
        (_, Some(r)) => r.to_path_buf(),
        (Some(b), None) => b.to_path_buf(),
        (None, None) => PathBuf::from(name),
    }
}

/// Absolute path to `name` beside the running executable, or `None`. Never falls
/// back to a bare filename, so the result is safe to hand to a root-elevated
/// `setcap`/`chown`/`chmod`, which resolve a relative argument against the
/// process CWD rather than `$PATH`.
pub(crate) fn bundled_bin(name: &str) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join(name);
    candidate.exists().then_some(candidate)
}

pub(crate) fn relocated_bin(name: &str) -> Option<PathBuf> {
    let candidate = Path::new(RELOCATE_DIR).join(name);
    candidate.exists().then_some(candidate)
}

/// Absolute path to the route helper beside the running executable, if present.
/// This is the source a privileged grant copies from, never an execution target.
pub fn bundled_helper_path() -> Option<PathBuf> {
    bundled_bin(HELPER_BIN)
}

/// Absolute path to the SUID run wrapper beside the running executable, if present.
pub fn bundled_run_path() -> Option<PathBuf> {
    bundled_bin(RUN_BIN)
}

/// Whether the bundled helpers must be copied elsewhere before they can hold
/// capabilities. True inside an AppImage, whose squashfs the kernel always
/// mounts `nosuid`, and equally on a `nosuid` `/home` or a USB stick — the mount
/// is the fact that matters, so no AppImage detection is involved.
pub fn relocation_required() -> bool {
    bundled_helper_path()
        .as_deref()
        .and_then(Path::parent)
        .is_some_and(|dir| !crate::privilege::file_caps_supported(dir))
}

/// Absolute path the grant installs the route helper to.
pub fn relocated_helper_path() -> PathBuf {
    Path::new(RELOCATE_DIR).join(HELPER_BIN)
}

/// Whether the relocated helper predates the bundled one it was copied from.
///
/// Pure filesystem metadata, deliberately: this is polled from the preferences
/// page on every settings change, and the previous version spawned
/// `netctl --version` there, on the GTK thread, with no timeout. It also
/// compares the wrong thing -- a rebuilt helper at the same version reads as
/// current. The destination's mtime is the time of the last grant, so a source
/// newer than that is exactly the "needs re-granting" condition.
pub fn helpers_stale(installed: &Path) -> bool {
    let Some(src) = bundled_helper_path() else {
        return false;
    };
    let (Ok(src_meta), Ok(dst_meta)) = (src.metadata(), installed.metadata()) else {
        return false;
    };
    stale_against(
        src_meta.len(),
        src_meta.modified().ok(),
        dst_meta.len(),
        dst_meta.modified().ok(),
    )
}

fn stale_against(
    src_len: u64,
    src_mtime: Option<std::time::SystemTime>,
    dst_len: u64,
    dst_mtime: Option<std::time::SystemTime>,
) -> bool {
    if src_len != dst_len {
        return true;
    }
    match (src_mtime, dst_mtime) {
        (Some(src), Some(dst)) => src > dst,
        // Unreadable timestamps are not evidence of staleness; a same-size
        // helper is far more likely current than not.
        _ => false,
    }
}

/// Why the route helper is or is not usable by the current process. Every
/// variant except `Ready` is terminal for startup; `NoExec` and
/// `ProbeFailed` are never repairable by re-granting or re-login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HelperAccess {
    Ready,
    Missing,
    EnrollmentRequired,
    ReloginRequired,
    Permissions,
    NoExec,
    ProbeFailed(String),
}

/// Classifies the helper at `path` for the calling account: executable now,
/// absent, wrong ownership/mode, on a noexec mount, missing enrollment, or a
/// session that predates enrollment. Blocking (NSS, `/proc/self/mounts`,
/// `access`); callers on an async runtime should use `spawn_blocking`.
pub fn helper_access(path: &Path) -> HelperAccess {
    use std::os::unix::fs::MetadataExt;

    // Only ever classify the exact stored path: a relative name would be
    // resolved by the kernel against the CWD, not by the launch path.
    if !path.is_absolute() {
        return HelperAccess::Missing;
    }
    let lmeta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return HelperAccess::Missing,
        Err(e) => {
            return HelperAccess::ProbeFailed(format!("helper metadata unreadable: {e}"));
        }
    };
    let file_type = lmeta.file_type();
    if file_type.is_symlink() || !file_type.is_file() {
        return HelperAccess::ProbeFailed("target is not a regular file".into());
    }
    let mode = lmeta.mode() & 0o7777;
    let owner = lmeta.uid();
    let file_gid = lmeta.gid();
    let canonical = match std::fs::canonicalize(path) {
        Ok(canonical) => canonical,
        Err(e) => {
            return HelperAccess::ProbeFailed(format!("helper path unresolvable: {e}"));
        }
    };
    let mount = mount_state(&canonical);
    let root = nix::unistd::getuid().is_root();
    let group = if root {
        Ok(None)
    } else {
        nix::unistd::Group::from_name(crate::privilege::HELPER_GROUP)
    };
    let permission = if root {
        // Root never consults the group: enrollment and re-login are
        // non-root concepts, and invalid root metadata is a probe failure.
        if owner == 0 && mode == 0o750 {
            PermissionVerdict::Correct
        } else {
            PermissionVerdict::Incorrect
        }
    } else {
        match &group {
            Err(_) => PermissionVerdict::GroupQueryFailed,
            Ok(None) if owner == 0 && mode == 0o750 => PermissionVerdict::Unenrolled,
            Ok(Some(group)) if owner == 0 && mode == 0o750 && file_gid == group.gid.as_raw() => {
                PermissionVerdict::Correct
            }
            Ok(_) => PermissionVerdict::Incorrect,
        }
    };
    let group_gid = group.as_ref().ok().and_then(|g| g.as_ref()).map(|g| g.gid);
    let live = if root {
        Query::No
    } else if let Some(gid) = group_gid {
        match nix::unistd::getgroups() {
            Ok(supplementary) => {
                Query::from(supplementary.contains(&gid) || nix::unistd::getgid() == gid)
            }
            Err(_) => Query::Failed,
        }
    } else {
        Query::No
    };
    let exec = match nix::unistd::access(path, nix::unistd::AccessFlags::X_OK) {
        Ok(()) => ExecState::Ok,
        Err(nix::errno::Errno::EACCES) => ExecState::Eacces,
        Err(nix::errno::Errno::ENOENT) => ExecState::Noent,
        Err(_) => ExecState::Other,
    };
    // Invariant: this condition mirrors the classifier's stale-session
    // branch, so the account NSS query only runs when its answer is used.
    let account = (!root
        && permission == PermissionVerdict::Correct
        && live == Query::No
        && exec == ExecState::Eacces)
        .then(|| account_membership(group_gid));
    let verdict = classify_helper_access(HelperFacts {
        root,
        mount,
        permission,
        live,
        account,
        exec,
    });
    if verdict == HelperAccess::Ready
        && crate::privilege::grant::require_protected_parents(&canonical).is_err()
    {
        return probe("helper parent directory is not protected");
    }
    verdict
}

/// Mount verdict for the canonical helper location.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MountState {
    Exec,
    NoExec,
    Unknown,
}

/// Ownership/mode verdict, already interpreted for the calling uid: `Correct`
/// means root-owned, mode 0750 and, for non-root callers, owned by the
/// dedicated group's GID.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PermissionVerdict {
    Correct,
    Incorrect,
    GroupQueryFailed,
    Unenrolled,
}

/// Outcome of a membership or execution query. Errors stay errors; they never
/// read as negative membership.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Query {
    Yes,
    No,
    Failed,
}

impl From<bool> for Query {
    fn from(member: bool) -> Self {
        if member { Query::Yes } else { Query::No }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExecState {
    Ok,
    Eacces,
    Noent,
    Other,
}

/// Everything the pure classifier needs; `account` stays `None` unless the
/// stale-session branch actually requires it.
struct HelperFacts {
    root: bool,
    mount: MountState,
    permission: PermissionVerdict,
    live: Query,
    account: Option<Query>,
    exec: ExecState,
}

const ROOT_EXEC_DENIED: &str =
    "root execution access denied. Check parent directories and security policy";
const ACTIVE_MEMBER_DENIED: &str = "execute permission denied despite active v2ray-rs group membership. Check parent directories and security policy";
const EXEC_WITHOUT_MEMBERSHIP: &str = "execution access does not match v2ray-rs group membership";

fn probe(detail: &str) -> HelperAccess {
    HelperAccess::ProbeFailed(detail.to_string())
}

fn classify_helper_access(facts: HelperFacts) -> HelperAccess {
    match facts.mount {
        MountState::NoExec => return HelperAccess::NoExec,
        MountState::Unknown => {
            return probe("could not read the mount options covering the helper");
        }
        MountState::Exec => {}
    }
    if facts.root {
        if facts.permission != PermissionVerdict::Correct {
            return probe("helper is not root-owned with mode 0750");
        }
        return match facts.exec {
            ExecState::Ok => HelperAccess::Ready,
            ExecState::Noent => HelperAccess::Missing,
            ExecState::Eacces => probe(ROOT_EXEC_DENIED),
            ExecState::Other => probe("execution check failed"),
        };
    }
    if facts.permission == PermissionVerdict::GroupQueryFailed {
        return probe("v2ray-rs group lookup failed");
    }
    if facts.permission == PermissionVerdict::Incorrect {
        return HelperAccess::Permissions;
    }
    if facts.permission == PermissionVerdict::Unenrolled {
        return HelperAccess::EnrollmentRequired;
    }
    if facts.exec == ExecState::Noent {
        return HelperAccess::Missing;
    }
    match (facts.live, facts.exec) {
        (Query::Yes, ExecState::Ok) => HelperAccess::Ready,
        (Query::Yes, ExecState::Eacces) => probe(ACTIVE_MEMBER_DENIED),
        (Query::No, ExecState::Ok) => probe(EXEC_WITHOUT_MEMBERSHIP),
        (Query::No, ExecState::Eacces) => match facts.account {
            None => probe("account membership unavailable"),
            Some(Query::Failed) => probe("account group lookup failed"),
            Some(Query::No) => HelperAccess::EnrollmentRequired,
            Some(Query::Yes) => HelperAccess::ReloginRequired,
        },
        (Query::Failed, _) => probe("live group query failed"),
        (Query::Yes | Query::No, ExecState::Noent) => HelperAccess::Missing,
        (_, ExecState::Other) => probe("execution check failed"),
    }
}

fn mount_state(canonical: &Path) -> MountState {
    let Ok(mounts) = std::fs::read_to_string("/proc/self/mounts") else {
        return MountState::Unknown;
    };
    match crate::privilege::mount_for_path(&mounts, canonical) {
        None => MountState::Unknown,
        Some(options) if options.split(',').any(|option| option == "noexec") => MountState::NoExec,
        Some(_) => MountState::Exec,
    }
}

fn account_membership(group_gid: Option<nix::unistd::Gid>) -> Query {
    let Some(group_gid) = group_gid else {
        return Query::Failed;
    };
    let account = match nix::unistd::User::from_uid(nix::unistd::getuid()) {
        Ok(Some(account)) => account,
        // An unresolvable account name is a failed lookup, not an answer.
        Ok(None) | Err(_) => return Query::Failed,
    };
    let name = match std::ffi::CString::new(account.name.as_str()) {
        Ok(name) => name,
        Err(_) => return Query::Failed,
    };
    match nix::unistd::getgrouplist(&name, account.gid) {
        Ok(gids) => Query::from(gids.contains(&group_gid)),
        Err(_) => Query::Failed,
    }
}

/// Prefixes of every attached network the tunnel must not swallow.
///
/// One snapshot per connection: Docker bridges, LANs and other attached
/// interfaces are excluded from `auto_route` capture so replies can return
/// through the interface they arrived on. Refreshed on the next connect, not
/// on interface changes mid-session.
pub fn connected_subnets(tun_iface: &str) -> std::io::Result<Vec<IpNet>> {
    let addresses = nix::ifaddrs::getifaddrs()?;
    connected_subnets_from(addresses, tun_iface)
}

fn connected_subnets_from(
    addresses: impl IntoIterator<Item = nix::ifaddrs::InterfaceAddress>,
    tun_iface: &str,
) -> std::io::Result<Vec<IpNet>> {
    use nix::net::if_::InterfaceFlags;
    use std::net::IpAddr;

    let mut nets: Vec<IpNet> = Vec::new();
    for ifaddr in addresses {
        let Some(address) = ifaddr.address else {
            continue;
        };
        if !ifaddr.flags.contains(InterfaceFlags::IFF_UP)
            || ifaddr
                .flags
                .intersects(InterfaceFlags::IFF_LOOPBACK | InterfaceFlags::IFF_POINTOPOINT)
            || ifaddr.interface_name == tun_iface
        {
            continue;
        }
        let (addr, family_v4) = match address.as_sockaddr_in() {
            Some(v4) => (IpAddr::V4(v4.ip()), true),
            None => match address.as_sockaddr_in6() {
                Some(v6) => (IpAddr::V6(v6.ip()), false),
                None => continue,
            },
        };
        let mask = ifaddr.netmask.as_ref().and_then(|mask| {
            if family_v4 {
                mask.as_sockaddr_in().map(|m| IpAddr::V4(m.ip()))
            } else {
                mask.as_sockaddr_in6().map(|m| IpAddr::V6(m.ip()))
            }
        });
        let Some(mask) = mask else {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "interface {} reported no {} netmask",
                    ifaddr.interface_name,
                    family_str(addr),
                ),
            ));
        };
        let net = IpNet::with_netmask(addr, mask)
            .map_err(|e| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    format!("interface {}: {e}", ifaddr.interface_name),
                )
            })?
            .trunc();
        // Host routes and whole address spaces are useless as exclusions.
        let exhaustive = match net {
            IpNet::V4(n) => n.prefix_len() == 0 || n.prefix_len() == 32,
            IpNet::V6(n) => n.prefix_len() == 0 || n.prefix_len() == 128,
        };
        if exhaustive {
            continue;
        }
        nets.push(net);
    }
    nets.sort();
    nets.dedup();
    Ok(nets)
}

fn family_str(addr: std::net::IpAddr) -> &'static str {
    match addr {
        std::net::IpAddr::V4(_) => "IPv4",
        std::net::IpAddr::V6(_) => "IPv6",
    }
}

/// Polls `/sys/class/net/<iface>/ifindex` until a valid kernel ifindex is
/// observed or the timeout elapses, retrying transient misses.
#[cfg(test)]
pub async fn wait_for_device(iface: &str, timeout: Duration) -> Option<u32> {
    wait_for_device_with(iface, timeout, read_device_ifindex).await
}

#[cfg(test)]
pub(crate) async fn wait_for_device_with(
    iface: &str,
    timeout: Duration,
    mut read_ifindex: impl FnMut(&str) -> Option<u32>,
) -> Option<u32> {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(ifindex) = read_ifindex(iface) {
            return Some(ifindex);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return None;
        }
        sleep(Duration::from_millis(100).min(remaining)).await;
    }
}

/// Best-effort read of `/sys/class/net/<iface>/ifindex`.
pub fn read_device_ifindex(iface: &str) -> Option<u32> {
    std::fs::read_to_string(format!("/sys/class/net/{iface}/ifindex"))
        .ok()
        .and_then(|raw| raw.trim().parse().ok())
}

/// `/proc/sys/net/ipv6` is absent when the kernel boots with `ipv6.disable=1`,
/// and is per network namespace.
pub fn host_has_ipv6() -> bool {
    Path::new("/proc/sys/net/ipv6").exists()
}

/// Verifies absence without changing another application's routes or devices.
pub async fn verify_singbox_stopped(iface: &str) -> Result<(), String> {
    use futures::TryStreamExt;
    use rtnetlink::packet_route::route::RouteAttribute;
    use rtnetlink::packet_route::rule::RuleAttribute;
    const TABLE: u32 = v2ray_rs_core::persistence::SINGBOX_ROUTE_TABLE;
    let (connection, handle, _) = rtnetlink::new_connection().map_err(|e| e.to_string())?;
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(connection);
    let result = async {
        let mut links = handle.link().get().match_name(iface.to_owned()).execute();
        match links.try_next().await {
            Ok(Some(_)) => {
                return Err(
                    "sing-box TUN device remains. Explicit operator recovery is required".into(),
                );
            }
            Ok(None) => {}
            Err(rtnetlink::Error::NetlinkError(error))
                if error.code.is_some_and(|c| c.get() == -19) => {}
            Err(error) => return Err(format!("verify TUN device absence: {error}")),
        }
        for family in [rtnetlink::IpVersion::V4, rtnetlink::IpVersion::V6] {
            if family == rtnetlink::IpVersion::V6 && !host_has_ipv6() {
                continue;
            }
            let mut rules = handle.rule().get(family).execute();
            while let Some(rule) = rules.try_next().await.map_err(|e| e.to_string())? {
                let table = rule
                    .attributes
                    .iter()
                    .find_map(|a| match a {
                        RuleAttribute::Table(t) => Some(*t),
                        _ => None,
                    })
                    .unwrap_or(rule.header.table as u32);
                if table == TABLE {
                    return Err(
                        "sing-box routing rules remain. Explicit operator recovery is required"
                            .into(),
                    );
                }
            }
        }
        let queries = [
            rtnetlink::RouteMessageBuilder::<std::net::Ipv4Addr>::new().build(),
            rtnetlink::RouteMessageBuilder::<std::net::Ipv6Addr>::new().build(),
        ];
        for query in queries {
            if query.header.address_family == rtnetlink::packet_route::AddressFamily::Inet6
                && !host_has_ipv6()
            {
                continue;
            }
            let mut routes = handle.route().get(query).execute();
            while let Some(route) = routes.try_next().await.map_err(|e| e.to_string())? {
                let table = route
                    .attributes
                    .iter()
                    .find_map(|a| match a {
                        RouteAttribute::Table(t) => Some(*t),
                        _ => None,
                    })
                    .unwrap_or(route.header.table as u32);
                if table == TABLE {
                    return Err(
                        "sing-box routes remain. Explicit operator recovery is required".into(),
                    );
                }
            }
        }
        Ok(())
    }
    .await;
    tasks.abort_all();
    while tasks.join_next().await.is_some() {}
    result
}

/// Captured output and outcome of one route helper invocation.
pub struct HelperRun {
    pub output: Vec<String>,
    pub result: Result<(), String>,
    pub timed_out: bool,
    /// The exit code the child actually reported, from `ExitStatus::code()`.
    /// `None` for a signal death, a wait failure, a spawn failure, or a
    /// timeout kill: absence is not a zero and must never read as one.
    pub exit_code: Option<i32>,
}

/// Runs `netctl xray-up` to assign the address and policy routes.
pub(crate) async fn xray_up(rt: &TunRuntime) -> HelperRun {
    run_helper(&rt.helper_path, &xray_up_args(rt), HELPER_TIMEOUT).await
}

pub(crate) fn xray_up_args(rt: &TunRuntime) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "xray-up".into(),
        "--iface".into(),
        rt.iface.clone().into(),
        "--addr".into(),
        rt.addr_v4.clone().into(),
    ];
    if let Some(idx) = rt.device_ifindex {
        args.extend(["--ifindex".into(), idx.to_string().into()]);
    }
    if let Some(v6) = &rt.addr_v6 {
        args.extend(["--addr6".into(), v6.clone().into()]);
    }
    if let Some(uid) = rt.bypass_uid {
        args.extend(["--bypass-uid".into(), uid.to_string().into()]);
    }
    if rt.capture_dns {
        args.push("--capture-dns".into());
    }
    if rt.strict {
        args.push("--strict".into());
    }
    for cidr in &rt.exclude_routes {
        args.extend(["--exclude".into(), cidr.clone().into()]);
    }
    if let Some(journal) = &rt.journal {
        args.extend([
            flag_os("--journal", &journal.path),
            "--session-id".into(),
            journal.session_id.clone().into(),
        ]);
    }
    args
}

/// Runs `netctl xray-down` to remove the device (idempotent). The captured
/// ifindex pins the teardown to the device this session created.
pub(crate) async fn xray_down(rt: &TunRuntime) -> HelperRun {
    run_helper(&rt.helper_path, &xray_down_args(rt), HELPER_TIMEOUT).await
}

pub(crate) fn xray_down_args(rt: &TunRuntime) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = vec![
        "xray-down".into(),
        "--iface".into(),
        rt.iface.clone().into(),
    ];
    if let Some(idx) = rt.device_ifindex {
        args.extend(["--ifindex".into(), idx.to_string().into()]);
    }
    if let Some(journal) = &rt.journal {
        args.extend([
            flag_os("--journal", &journal.path),
            "--session-id".into(),
            journal.session_id.clone().into(),
        ]);
    }
    args
}

/// Arguments for the explicit `netctl recover --force-legacy` escape hatch:
/// it clears the TUN device, its policy rules, and the fail-closed routes by
/// name, without ownership verification. Only for a confirmed operator action.
pub fn operator_recover_args(iface: &str, backend: BackendType) -> Vec<String> {
    let flag = if backend == BackendType::SingBox {
        "--singbox"
    } else {
        "--xray"
    };
    vec![
        "recover".to_string(),
        "--iface".to_string(),
        iface.to_string(),
        flag.to_string(),
        "--force-legacy".to_string(),
    ]
}

/// Explicit operator recovery of leftover TUN state. Runs the route helper
/// elevated (pkexec) with --force-legacy, bypassing ownership verification.
/// Caller must confirm. The helper path is validated against the privilege
/// module's target checks first: path resolution is not authorization, and
/// an untrusted target is refused before any elevation is offered.
pub async fn operator_recover(helper: &Path, iface: &str, backend: BackendType) -> HelperRun {
    operator_recover_with(helper, iface, backend, run_elevated_helper).await
}

/// Validate-then-elevate body with an injectable runner, so tests can prove
/// an untrusted target never reaches elevation.
async fn operator_recover_with(
    helper: &Path,
    iface: &str,
    backend: BackendType,
    run: impl AsyncFn(&Path, &[String], Duration) -> HelperRun,
) -> HelperRun {
    run_validated(
        helper,
        iface,
        backend,
        run,
        crate::privilege::validate_recovery_target,
    )
    .await
}

/// Validation-to-execution seam, injectable for tests: whatever the validator
/// accepts is canonicalized by the validator, and exactly that path reaches
/// the elevated run — never the raw caller-supplied name.
async fn run_validated(
    helper: &Path,
    iface: &str,
    backend: BackendType,
    run: impl AsyncFn(&Path, &[String], Duration) -> HelperRun,
    validate: impl Fn(&Path) -> Result<PathBuf, crate::privilege::PrivilegeError>,
) -> HelperRun {
    let helper = match validate(helper) {
        Ok(validated) => validated,
        Err(err) => {
            return HelperRun {
                output: Vec::new(),
                result: Err(err.to_string()),
                timed_out: false,
                exit_code: None,
            };
        }
    };
    let args = operator_recover_args(iface, backend);
    run(&helper, &args, OPERATOR_RECOVERY_POLKIT_TIMEOUT).await
}

/// Operator recovery waits behind an interactive polkit authentication
/// prompt, so its budget must cover a human typing a password, not just the
/// helper run itself.
const OPERATOR_RECOVERY_POLKIT_TIMEOUT: Duration = Duration::from_secs(120);

/// Runs `helper` through `pkexec`, satisfying helpers that require euid 0.
async fn run_elevated_helper(helper: &Path, args: &[String], timeout: Duration) -> HelperRun {
    let verb = args.first().map_or("helper", String::as_str);
    let Some(pkexec) = find_on_path("pkexec") else {
        return HelperRun {
            output: Vec::new(),
            result: Err("pkexec not found on an absolute PATH entry".into()),
            timed_out: false,
            exit_code: None,
        };
    };
    run_command(
        || {
            let mut cmd = Command::new(&pkexec);
            cmd.arg(helper)
                .args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            cmd
        },
        verb,
        timeout,
    )
    .await
}

/// Runs the route helper with its output captured and its lifetime bounded.
/// `kill_on_drop` covers a caller that abandons the future mid-run; the
/// timeout covers a helper wedged in a netlink call.
pub async fn run_helper<S: AsRef<std::ffi::OsStr>>(
    helper: &Path,
    args: &[S],
    timeout: Duration,
) -> HelperRun {
    let verb = args
        .first()
        .map(|arg| arg.as_ref().to_string_lossy())
        .unwrap_or(std::borrow::Cow::Borrowed("helper"));
    run_command(
        || {
            let mut cmd = Command::new(helper);
            cmd.args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true);
            cmd
        },
        &verb,
        timeout,
    )
    .await
}

struct ReaderGuard {
    pending: std::vec::IntoIter<tokio::task::JoinHandle<()>>,
    current: Option<tokio::task::JoinHandle<()>>,
}

impl ReaderGuard {
    fn new(handles: Vec<tokio::task::JoinHandle<()>>) -> Self {
        Self {
            pending: handles.into_iter(),
            current: None,
        }
    }

    async fn drain(mut self) {
        for handle in self.pending.by_ref() {
            self.current = Some(handle);
            let current = self.current.as_mut().expect("current set");
            if tokio::time::timeout(OUTPUT_DRAIN_TIMEOUT, current)
                .await
                .is_err()
                && let Some(handle) = self.current.take()
            {
                handle.abort();
            } else {
                self.current = None;
            }
        }
    }
}

impl Drop for ReaderGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.current.take() {
            handle.abort();
        }
        for handle in self.pending.by_ref() {
            handle.abort();
        }
    }
}

/// Shared spawn/reader/timeout body for every helper run. `build` is invoked
/// once per spawn attempt, so ETXTBSY retries construct a fresh `Command`.
async fn run_command(build: impl FnMut() -> Command, verb: &str, timeout: Duration) -> HelperRun {
    let spawned = crate::spawn::spawn_with_etxtbsy_retry(build).await;
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            return HelperRun {
                output: Vec::new(),
                result: Err(format!("{verb}: {e}")),
                timed_out: false,
                exit_code: None,
            };
        }
    };

    // Readers own the buffer outside the timed wait, so lines printed before a
    // timeout survive it, and ReaderGuard aborts them if this future cancels.
    let output = Arc::new(Mutex::new(Vec::new()));
    let readers = ReaderGuard::new(
        [
            child
                .stdout
                .take()
                .map(|s| spawn_reader(s, Arc::clone(&output))),
            child
                .stderr
                .take()
                .map(|s| spawn_reader(s, Arc::clone(&output))),
        ]
        .into_iter()
        .flatten()
        .collect(),
    );

    let (mut result, timed_out, exit_code) = match tokio::time::timeout(timeout, child.wait()).await
    {
        Ok(Ok(status)) if status.success() => (Ok(()), false, status.code()),
        Ok(Ok(status)) => (
            Err(format!("{verb} exited with {status}")),
            false,
            status.code(),
        ),
        Ok(Err(e)) => (Err(format!("{verb}: {e}")), false, None),
        Err(_) => {
            let _ = child.kill().await;
            (
                Err(format!("{verb} timed out after {timeout:?}")),
                true,
                None,
            )
        }
    };

    readers.drain().await;
    let output = std::mem::take(&mut *output.lock().unwrap_or_else(|e| e.into_inner()));
    if let Err(message) = &mut result
        && let Some(line) = output.iter().rev().find(|line| !line.trim().is_empty())
    {
        message.push_str(": ");
        message.push_str(line.trim());
    }
    HelperRun {
        output,
        result,
        timed_out,
        exit_code,
    }
}

fn spawn_reader<R>(stream: R, sink: Arc<Mutex<Vec<String>>>) -> tokio::task::JoinHandle<()>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        while let Ok(Some(line)) =
            read_bounded_line(&mut reader, &mut buf, MAX_LOG_LINE_BYTES).await
        {
            let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
            if guard.len() < MAX_HELPER_OUTPUT_LINES {
                guard.push(line);
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn operator_recover_refuses_untrusted_target_without_elevation() {
        let dir = tempfile::TempDir::new().unwrap();
        let planted = dir.path().join("v2ray-rs-netctl");
        std::fs::write(&planted, b"helper").unwrap();
        let elevations = std::sync::atomic::AtomicUsize::new(0);
        let run = async |_helper: &Path, _args: &[String], _timeout: Duration| {
            elevations.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            HelperRun {
                output: Vec::new(),
                result: Ok(()),
                timed_out: false,
                exit_code: Some(0),
            }
        };
        let outcome = operator_recover_with(&planted, "tun9", BackendType::Xray, run).await;
        // A PATH-only copy is refused on location, and the injected runner
        // proves refusal happens before any elevation is offered.
        assert!(
            outcome
                .result
                .err()
                .is_some_and(|e| e.contains("neither the packaged nor the relocated"))
        );
        assert_eq!(elevations.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn run_validated_executes_the_validated_canonical_path() {
        let dir = tempfile::TempDir::new().unwrap();
        let real_dir = dir.path().join("real");
        std::fs::create_dir(&real_dir).unwrap();
        let canonical = real_dir.join("v2ray-rs-netctl");
        std::fs::write(&canonical, b"helper").unwrap();
        // The caller names the helper through a symlinked parent directory:
        // the executed argument must be the canonical path, not the alias.
        let link_dir = dir.path().join("link");
        std::os::unix::fs::symlink(&real_dir, &link_dir).unwrap();
        let caller_path = link_dir.join("v2ray-rs-netctl");

        let executed: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);
        let run = async |helper: &Path, _args: &[String], _timeout: Duration| {
            *executed.lock().unwrap() = Some(helper.to_path_buf());
            HelperRun {
                output: Vec::new(),
                result: Ok(()),
                timed_out: false,
                exit_code: Some(0),
            }
        };
        // Stub validator standing in for the real target checks (which need
        // root-owned parents); it returns the canonical path like the real
        // validator does on success.
        let validate = |_p: &Path| Ok(canonical.clone());

        run_validated(&caller_path, "tun9", BackendType::Xray, run, validate).await;

        assert_eq!(
            executed.lock().unwrap().as_deref(),
            Some(canonical.as_path()),
            "the elevated run must receive the canonical path, not the caller's alias"
        );
    }

    #[test]
    fn operator_recover_args_matches_backend_flag() {
        assert_eq!(
            operator_recover_args("tun9", BackendType::Xray),
            ["recover", "--iface", "tun9", "--xray", "--force-legacy"]
                .map(String::from)
                .to_vec()
        );
        assert_eq!(
            operator_recover_args("tun9", BackendType::SingBox),
            ["recover", "--iface", "tun9", "--singbox", "--force-legacy"]
                .map(String::from)
                .to_vec()
        );
    }

    #[tokio::test]
    async fn wait_for_existing_device_returns_immediately() {
        // `lo` always exists on Linux.
        assert!(
            wait_for_device("lo", Duration::from_secs(1))
                .await
                .is_some()
        );
    }

    #[tokio::test]
    async fn wait_for_missing_device_times_out() {
        assert!(
            wait_for_device("nonexistent-tun-xyz", Duration::from_millis(250))
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn wait_for_device_retries_transient_ifindex_miss() {
        let mut calls = 0;
        let idx = wait_for_device_with("tun0", Duration::from_secs(1), |_| {
            calls += 1;
            if calls < 3 { None } else { Some(42) }
        })
        .await;
        assert_eq!(idx, Some(42));
        assert_eq!(calls, 3);
    }

    #[tokio::test]
    async fn reader_guard_aborts_pending_readers_on_drop() {
        let handle = tokio::spawn(async {
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let abort_check = handle.is_finished();
        assert!(!abort_check);
        let guard = ReaderGuard::new(vec![handle]);
        drop(guard);
        tokio::task::yield_now().await;
    }

    mod connected_subnets {
        use super::super::*;
        use nix::ifaddrs::InterfaceAddress;
        use nix::net::if_::InterfaceFlags;
        use nix::sys::socket::SockaddrStorage;
        use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4};

        fn storage_v4(ip: Ipv4Addr) -> SockaddrStorage {
            SockaddrStorage::from(SocketAddr::V4(SocketAddrV4::new(ip, 0)))
        }

        fn storage_v6(ip: Ipv6Addr) -> SockaddrStorage {
            SockaddrStorage::from(SocketAddr::V6(std::net::SocketAddrV6::new(ip, 0, 0, 0)))
        }

        fn record(
            name: &str,
            flags: InterfaceFlags,
            address: SockaddrStorage,
            netmask: Option<SockaddrStorage>,
        ) -> InterfaceAddress {
            InterfaceAddress {
                interface_name: name.to_string(),
                flags,
                address: Some(address),
                netmask,
                broadcast: None,
                destination: None,
            }
        }

        fn v4(name: &str, flags: InterfaceFlags, ip: Ipv4Addr, mask: Ipv4Addr) -> InterfaceAddress {
            record(name, flags, storage_v4(ip), Some(storage_v4(mask)))
        }

        fn v6(name: &str, flags: InterfaceFlags, ip: Ipv6Addr, mask: Ipv6Addr) -> InterfaceAddress {
            record(name, flags, storage_v6(ip), Some(storage_v6(mask)))
        }

        fn collect(records: Vec<InterfaceAddress>) -> std::io::Result<Vec<IpNet>> {
            connected_subnets_from(records, "tun0")
        }

        const UP: InterfaceFlags = InterfaceFlags::IFF_UP;

        #[test]
        fn collects_sorted_deduplicated_prefixes_of_both_families() {
            let nets = collect(vec![
                v4(
                    "docker0",
                    UP,
                    Ipv4Addr::new(172, 17, 0, 1),
                    Ipv4Addr::new(255, 255, 0, 0),
                ),
                v4(
                    "lan0",
                    UP,
                    Ipv4Addr::new(192, 168, 1, 10),
                    Ipv4Addr::new(255, 255, 255, 0),
                ),
                v6(
                    "lan0",
                    UP,
                    Ipv6Addr::new(0xfd00, 0, 0, 0, 0, 0, 0, 1),
                    Ipv6Addr::new(0xffff, 0xffff, 0, 0, 0, 0, 0, 0),
                ),
                v4(
                    "docker0",
                    UP,
                    Ipv4Addr::new(172, 17, 0, 2),
                    Ipv4Addr::new(255, 255, 0, 0),
                ),
            ])
            .unwrap();
            let expect: Vec<IpNet> = [
                "172.17.0.0/16".parse().unwrap(),
                "192.168.1.0/24".parse().unwrap(),
                "fd00::/32".parse::<IpNet>().unwrap(),
            ]
            .to_vec();
            assert_eq!(nets, expect);
        }

        #[test]
        fn skips_records_without_an_address() {
            let nets = collect(vec![InterfaceAddress {
                interface_name: "eth0".to_string(),
                flags: UP,
                address: None,
                netmask: None,
                broadcast: None,
                destination: None,
            }])
            .unwrap();
            assert!(nets.is_empty());
        }

        #[test]
        fn skips_down_loopback_point_to_point_and_tun_iface() {
            let nets = collect(vec![
                v4(
                    "down0",
                    InterfaceFlags::empty(),
                    Ipv4Addr::new(10, 0, 0, 1),
                    Ipv4Addr::new(255, 0, 0, 0),
                ),
                v4(
                    "lo",
                    UP | InterfaceFlags::IFF_LOOPBACK,
                    Ipv4Addr::new(127, 0, 0, 1),
                    Ipv4Addr::new(255, 0, 0, 0),
                ),
                v4(
                    "ppp0",
                    UP | InterfaceFlags::IFF_POINTOPOINT,
                    Ipv4Addr::new(10, 1, 0, 1),
                    Ipv4Addr::new(255, 255, 255, 252),
                ),
                v4(
                    "tun0",
                    UP,
                    Ipv4Addr::new(172, 19, 0, 1),
                    Ipv4Addr::new(255, 255, 255, 252),
                ),
            ])
            .unwrap();
            assert!(nets.is_empty());
        }

        #[test]
        fn skips_zero_host_and_exhaustive_prefixes() {
            let nets = collect(vec![
                v4("a", UP, Ipv4Addr::new(10, 0, 0, 1), Ipv4Addr::UNSPECIFIED),
                v4(
                    "b",
                    UP,
                    Ipv4Addr::new(10, 0, 0, 2),
                    Ipv4Addr::new(255, 255, 255, 255),
                ),
                v6("c", UP, Ipv6Addr::LOCALHOST, Ipv6Addr::UNSPECIFIED),
                v6(
                    "d",
                    UP,
                    Ipv6Addr::LOCALHOST,
                    Ipv6Addr::new(
                        0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff, 0xffff,
                    ),
                ),
            ])
            .unwrap();
            assert!(nets.is_empty());
        }

        #[test]
        fn retains_bridge_whose_prefix_contains_the_tun_subnet() {
            let nets = collect(vec![v4(
                "tunbr",
                UP,
                Ipv4Addr::new(172, 19, 0, 1),
                Ipv4Addr::new(255, 255, 0, 0),
            )])
            .unwrap();
            assert_eq!(nets, vec!["172.19.0.0/16".parse::<IpNet>().unwrap()]);
        }

        #[test]
        fn missing_netmask_is_invalid_data() {
            let err = collect(vec![record(
                "eth0",
                UP,
                storage_v4(Ipv4Addr::new(10, 0, 0, 1)),
                None,
            )])
            .unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
            assert!(err.to_string().contains("eth0"), "{err}");
        }

        #[test]
        fn non_contiguous_mask_is_invalid_data() {
            let err = collect(vec![v4(
                "eth0",
                UP,
                Ipv4Addr::new(10, 0, 0, 1),
                Ipv4Addr::new(255, 0, 255, 0),
            )])
            .unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
            assert!(err.to_string().contains("eth0"), "{err}");
        }

        #[test]
        fn cross_family_mask_is_invalid_data() {
            let err = collect(vec![record(
                "eth0",
                UP,
                storage_v4(Ipv4Addr::new(10, 0, 0, 1)),
                Some(storage_v6(Ipv6Addr::new(0xffff, 0, 0, 0, 0, 0, 0, 0))),
            )])
            .unwrap_err();
            assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
            assert!(err.to_string().contains("eth0"), "{err}");
        }
    }

    fn t(secs: u64) -> std::time::SystemTime {
        std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs)
    }

    #[test]
    fn a_source_newer_than_the_last_grant_is_stale() {
        // The destination's mtime is when the grant ran.
        assert!(stale_against(100, Some(t(200)), 100, Some(t(100))));
        assert!(!stale_against(100, Some(t(100)), 100, Some(t(200))));
    }

    #[test]
    fn a_differently_sized_helper_is_stale_whatever_the_timestamps() {
        assert!(stale_against(101, Some(t(100)), 100, Some(t(200))));
    }

    #[test]
    fn unreadable_timestamps_do_not_imply_staleness() {
        assert!(!stale_against(100, None, 100, Some(t(200))));
        assert!(!stale_against(100, Some(t(200)), 100, None));
    }

    #[test]
    fn picks_the_bundled_copy_when_it_can_hold_capabilities() {
        // Development builds and distribution packages both land here.
        let bundled = Path::new("/usr/bin/v2ray-rs-netctl");
        assert_eq!(
            pick_bin(Some(bundled), true, None, HELPER_BIN),
            PathBuf::from("/usr/bin/v2ray-rs-netctl")
        );
    }

    #[test]
    fn a_relocated_copy_never_shadows_a_capable_bundled_one() {
        let bundled = Path::new("/usr/bin/v2ray-rs-netctl");
        let relocated = Path::new("/usr/local/lib/v2ray-rs/v2ray-rs-netctl");
        assert_eq!(
            pick_bin(Some(bundled), true, Some(relocated), HELPER_BIN),
            PathBuf::from("/usr/bin/v2ray-rs-netctl")
        );
    }

    #[test]
    fn picks_the_relocated_copy_once_a_grant_has_installed_it() {
        let bundled = Path::new("/tmp/.mount_abc/usr/bin/v2ray-rs-netctl");
        let relocated = Path::new("/usr/local/lib/v2ray-rs/v2ray-rs-netctl");
        assert_eq!(
            pick_bin(Some(bundled), false, Some(relocated), HELPER_BIN),
            PathBuf::from("/usr/local/lib/v2ray-rs/v2ray-rs-netctl")
        );
    }

    #[test]
    fn falls_back_to_the_capless_bundled_copy_before_a_grant() {
        // Running it fails with a permission error the interface can explain,
        // which beats silently reaching an unrelated binary on $PATH.
        let bundled = Path::new("/tmp/.mount_abc/usr/bin/v2ray-rs-netctl");
        assert_eq!(
            pick_bin(Some(bundled), false, None, HELPER_BIN),
            PathBuf::from("/tmp/.mount_abc/usr/bin/v2ray-rs-netctl")
        );
    }

    #[test]
    fn falls_back_to_path_when_nothing_is_installed() {
        assert_eq!(
            pick_bin(None, true, None, HELPER_BIN),
            PathBuf::from(HELPER_BIN)
        );
    }

    fn relative_path(from: &Path, to: &Path) -> PathBuf {
        let from: Vec<_> = from.components().collect();
        let to: Vec<_> = to.components().collect();
        let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
        let mut rel = PathBuf::new();
        for _ in common..from.len() {
            rel.push("..");
        }
        for component in &to[common..] {
            rel.push(component);
        }
        rel
    }

    #[test]
    fn resolve_bin_never_returns_a_bare_name() {
        let relative = resolve_bin_from(
            HELPER_BIN,
            None,
            true,
            None,
            Some(std::ffi::OsStr::new("bin")),
        );
        assert!(relative.is_absolute(), "{relative:?}");
        assert_eq!(relative, PathBuf::from("/usr/bin").join(HELPER_BIN));
        assert_eq!(
            resolve_bin_from(HELPER_BIN, None, true, None, None),
            PathBuf::from("/usr/bin").join(HELPER_BIN)
        );
    }

    #[test]
    fn resolve_bin_ignores_relative_path_entries_and_uses_absolute_entries() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let helper = bin.join(HELPER_BIN);
        std::fs::write(&helper, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        let cwd = std::env::current_dir().unwrap();
        let relative = relative_path(&cwd, &bin);
        let relative_only = relative.display().to_string();
        assert_eq!(
            resolve_bin_from(
                HELPER_BIN,
                None,
                true,
                None,
                Some(std::ffi::OsStr::new(&relative_only))
            ),
            PathBuf::from("/usr/bin").join(HELPER_BIN)
        );
        let mixed = format!("{}:{}", relative.display(), bin.display());
        assert_eq!(
            resolve_bin_from(
                HELPER_BIN,
                None,
                true,
                None,
                Some(std::ffi::OsStr::new(&mixed))
            ),
            helper
        );
    }

    #[test]
    fn resolve_bin_preserves_bundled_and_relocated_choices() {
        let bundled = Path::new("/opt/appimage/usr/bin/v2ray-rs-netctl");
        let relocated = Path::new("/usr/local/lib/v2ray-rs/v2ray-rs-netctl");
        let path = std::ffi::OsStr::new("/usr/bin");
        assert_eq!(
            resolve_bin_from(HELPER_BIN, Some(bundled), true, Some(relocated), Some(path)),
            bundled
        );
        assert_eq!(
            resolve_bin_from(
                HELPER_BIN,
                Some(bundled),
                false,
                Some(relocated),
                Some(path)
            ),
            relocated
        );
    }

    #[test]
    fn xray_needs_helper_singbox_does_not() {
        let mk = |backend| TunRuntime {
            backend,
            iface: "tun0".into(),
            addr_v4: "172.19.0.1/30".into(),
            addr_v6: None,
            helper_path: PathBuf::from("v2ray-rs-netctl"),
            bypass_uid: None,
            capture_dns: false,
            strict: false,
            exclude_routes: Vec::new(),
            device_ifindex: None,
            journal: None,
        };
        assert!(mk(BackendType::Xray).needs_helper());
        assert!(!mk(BackendType::SingBox).needs_helper());
    }

    fn xray_rt(strict: bool) -> TunRuntime {
        TunRuntime {
            backend: BackendType::Xray,
            iface: "tun0".into(),
            addr_v4: "172.19.0.1/30".into(),
            addr_v6: Some("fdfe:dcba:9876::1/126".into()),
            helper_path: PathBuf::from("/nonexistent/v2ray-rs-netctl"),
            bypass_uid: Some(967),
            capture_dns: true,
            strict,
            exclude_routes: vec!["10.15.12.100/32".into()],
            device_ifindex: None,
            journal: None,
        }
    }

    #[test]
    fn xray_up_args_include_strict_when_set() {
        assert_eq!(
            xray_up_args(&xray_rt(true)),
            [
                "xray-up",
                "--iface",
                "tun0",
                "--addr",
                "172.19.0.1/30",
                "--addr6",
                "fdfe:dcba:9876::1/126",
                "--bypass-uid",
                "967",
                "--capture-dns",
                "--strict",
                "--exclude",
                "10.15.12.100/32",
            ]
        );
    }

    #[test]
    fn helper_args_pass_captured_ifindex() {
        let rt = TunRuntime {
            addr_v6: None,
            bypass_uid: None,
            capture_dns: false,
            exclude_routes: Vec::new(),
            device_ifindex: Some(31),
            journal: None,
            ..xray_rt(false)
        };
        assert_eq!(
            xray_up_args(&rt),
            [
                "xray-up",
                "--iface",
                "tun0",
                "--addr",
                "172.19.0.1/30",
                "--ifindex",
                "31",
            ]
        );
        assert_eq!(
            xray_down_args(&rt),
            ["xray-down", "--iface", "tun0", "--ifindex", "31"]
        );
    }

    #[test]
    fn helper_args_omit_ifindex_when_unknown() {
        assert!(!xray_up_args(&xray_rt(false)).contains(&std::ffi::OsString::from("--ifindex")));
        assert_eq!(
            xray_down_args(&xray_rt(false)),
            ["xray-down", "--iface", "tun0"]
        );
    }

    #[test]
    fn helper_args_join_journal_with_equals_and_preserve_non_utf8() {
        use std::os::unix::ffi::OsStrExt;
        let mut rt = xray_rt(false);
        rt.journal = Some(TunJournal {
            path: PathBuf::from(std::ffi::OsStr::from_bytes(b"-journal-\xff.json")),
            session_id: "sess-1".into(),
        });
        let expected =
            std::ffi::OsString::from(std::ffi::OsStr::from_bytes(b"--journal=-journal-\xff.json"));
        assert!(xray_up_args(&rt).contains(&expected));
        assert!(xray_down_args(&rt).contains(&expected));
    }

    #[test]
    fn xray_up_args_omit_strict_when_off() {
        let rt = TunRuntime {
            addr_v6: None,
            bypass_uid: None,
            capture_dns: false,
            exclude_routes: Vec::new(),
            ..xray_rt(false)
        };
        assert_eq!(
            xray_up_args(&rt),
            ["xray-up", "--iface", "tun0", "--addr", "172.19.0.1/30"]
        );
    }

    #[test]
    fn xray_up_args_pass_exclusions_in_order() {
        let rt = TunRuntime {
            addr_v6: None,
            bypass_uid: None,
            capture_dns: false,
            exclude_routes: vec!["10.15.12.100/32".into(), "91.230.107.224/32".into()],
            ..xray_rt(false)
        };
        assert_eq!(
            xray_up_args(&rt),
            [
                "xray-up",
                "--iface",
                "tun0",
                "--addr",
                "172.19.0.1/30",
                "--exclude",
                "10.15.12.100/32",
                "--exclude",
                "91.230.107.224/32",
            ]
        );
    }

    fn write_helper(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("netctl");
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[tokio::test]
    async fn helper_killed_after_timeout() {
        let dir = tempfile::TempDir::new().unwrap();
        let pid_file = dir.path().join("pid");
        let helper = write_helper(
            dir.path(),
            &format!("echo $$ > {}\nexec sleep 30\n", pid_file.display()),
        );

        let started = Instant::now();
        let run = run_helper(
            &helper,
            &["xray-up".to_string()],
            Duration::from_millis(200),
        )
        .await;
        let err = run.result.expect_err("a hung helper must fail");
        assert!(err.contains("timed out"), "{err}");
        assert!(run.timed_out);
        assert!(started.elapsed() < Duration::from_secs(2));

        let pid: i32 = std::fs::read_to_string(&pid_file)
            .unwrap()
            .trim()
            .parse()
            .unwrap();
        assert_eq!(
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None),
            Err(nix::errno::Errno::ESRCH)
        );
    }

    #[tokio::test]
    async fn helper_output_is_captured() {
        let dir = tempfile::TempDir::new().unwrap();
        let helper = write_helper(dir.path(), "echo up-ok\necho 'netctl: boom' >&2\nexit 1\n");

        let run = run_helper(&helper, &["xray-up".to_string()], HELPER_TIMEOUT).await;
        assert!(run.output.iter().any(|l| l == "up-ok"), "{:?}", run.output);
        assert!(
            run.output.iter().any(|l| l == "netctl: boom"),
            "{:?}",
            run.output
        );
        let err = run.result.expect_err("a non-zero exit must fail");
        assert!(err.contains("exit status"), "{err}");
        assert!(err.contains("netctl: boom"), "{err}");
        assert!(!run.timed_out);
    }

    mod helper_access {
        use super::super::*;
        use nix::unistd::Gid;

        const ROOT_DENIED: &str =
            "root execution access denied. Check parent directories and security policy";
        const ACTIVE_DENIED: &str = "execute permission denied despite active v2ray-rs group membership. Check parent directories and security policy";
        const MISMATCH: &str = "execution access does not match v2ray-rs group membership";

        fn facts(
            root: bool,
            permission: PermissionVerdict,
            live: Query,
            account: Option<Query>,
            exec: ExecState,
        ) -> HelperFacts {
            HelperFacts {
                root,
                mount: MountState::Exec,
                permission,
                live,
                account,
                exec,
            }
        }

        fn grants(gid: u32) -> Vec<Gid> {
            vec![Gid::from_raw(gid)]
        }

        fn gid() -> Gid {
            Gid::from_raw(4242)
        }

        #[test]
        fn active_member_with_successful_execution_is_ready() {
            let f = facts(
                false,
                PermissionVerdict::Correct,
                Query::Yes,
                None,
                ExecState::Ok,
            );
            assert_eq!(classify_helper_access(f), HelperAccess::Ready);
        }

        #[test]
        fn active_member_denied_is_probe_failure() {
            let f = facts(
                false,
                PermissionVerdict::Correct,
                Query::Yes,
                None,
                ExecState::Eacces,
            );
            assert_eq!(
                classify_helper_access(f),
                HelperAccess::ProbeFailed(ACTIVE_DENIED.into())
            );
        }

        #[test]
        fn execution_without_live_membership_is_probe_failure() {
            let f = facts(
                false,
                PermissionVerdict::Correct,
                Query::No,
                None,
                ExecState::Ok,
            );
            assert_eq!(
                classify_helper_access(f),
                HelperAccess::ProbeFailed(MISMATCH.into())
            );
        }

        #[test]
        fn unenrolled_account_is_enrollment_required() {
            let f = facts(
                false,
                PermissionVerdict::Correct,
                Query::No,
                Some(Query::No),
                ExecState::Eacces,
            );
            assert_eq!(classify_helper_access(f), HelperAccess::EnrollmentRequired);
        }

        #[test]
        fn stale_session_with_account_membership_is_relogin_required() {
            let f = facts(
                false,
                PermissionVerdict::Correct,
                Query::No,
                Some(Query::Yes),
                ExecState::Eacces,
            );
            assert_eq!(classify_helper_access(f), HelperAccess::ReloginRequired);
        }

        #[test]
        fn failed_account_lookup_is_probe_failure() {
            let f = facts(
                false,
                PermissionVerdict::Correct,
                Query::No,
                Some(Query::Failed),
                ExecState::Eacces,
            );
            assert!(matches!(
                classify_helper_access(f),
                HelperAccess::ProbeFailed(_)
            ));
        }

        #[test]
        fn noexec_overrides_logout_and_permission_verdicts() {
            for (permission, live) in [
                (PermissionVerdict::Correct, Query::Yes),
                (PermissionVerdict::Incorrect, Query::No),
                (PermissionVerdict::Unenrolled, Query::No),
            ] {
                let mut f = facts(false, permission, live, None, ExecState::Eacces);
                f.mount = MountState::NoExec;
                assert_eq!(classify_helper_access(f), HelperAccess::NoExec);
            }
        }

        #[test]
        fn failed_live_group_query_is_probe_failure() {
            let f = facts(
                false,
                PermissionVerdict::Correct,
                Query::Failed,
                None,
                ExecState::Ok,
            );
            assert!(matches!(
                classify_helper_access(f),
                HelperAccess::ProbeFailed(_)
            ));
        }

        #[test]
        fn wrong_ownership_or_mode_is_permissions() {
            let f = facts(
                false,
                PermissionVerdict::Incorrect,
                Query::Yes,
                None,
                ExecState::Ok,
            );
            assert_eq!(classify_helper_access(f), HelperAccess::Permissions);
        }

        #[test]
        fn absent_group_on_correct_helper_is_enrollment_required() {
            let f = facts(
                false,
                PermissionVerdict::Unenrolled,
                Query::No,
                None,
                ExecState::Ok,
            );
            assert_eq!(classify_helper_access(f), HelperAccess::EnrollmentRequired);
        }

        #[test]
        fn root_with_correct_helper_and_execution_is_ready() {
            let f = facts(
                true,
                PermissionVerdict::Correct,
                Query::No,
                None,
                ExecState::Ok,
            );
            assert_eq!(classify_helper_access(f), HelperAccess::Ready);
        }

        #[test]
        fn root_execution_denied_is_probe_failure_without_account_lookup() {
            let f = facts(
                true,
                PermissionVerdict::Correct,
                Query::No,
                Some(Query::Yes),
                ExecState::Eacces,
            );
            assert_eq!(
                classify_helper_access(f),
                HelperAccess::ProbeFailed(ROOT_DENIED.into())
            );
        }

        #[test]
        fn invalid_root_metadata_is_probe_failure() {
            let f = facts(
                true,
                PermissionVerdict::Incorrect,
                Query::No,
                None,
                ExecState::Ok,
            );
            assert!(matches!(
                classify_helper_access(f),
                HelperAccess::ProbeFailed(_)
            ));
        }

        #[test]
        fn failed_group_lookup_is_probe_failure() {
            let f = facts(
                false,
                PermissionVerdict::GroupQueryFailed,
                Query::No,
                None,
                ExecState::Ok,
            );
            assert!(matches!(
                classify_helper_access(f),
                HelperAccess::ProbeFailed(_)
            ));
        }

        #[test]
        fn concurrent_disappearance_is_missing() {
            let f = facts(
                false,
                PermissionVerdict::Correct,
                Query::Yes,
                None,
                ExecState::Noent,
            );
            assert_eq!(classify_helper_access(f), HelperAccess::Missing);
            let root = facts(
                true,
                PermissionVerdict::Correct,
                Query::No,
                None,
                ExecState::Noent,
            );
            assert_eq!(classify_helper_access(root), HelperAccess::Missing);
        }

        // Supplementary-group shape: membership comes from getgroups(), not
        // only the primary GID.
        #[test]
        fn supplementary_membership_shapes_the_query() {
            assert!(Query::from(grants(gid().as_raw()).contains(&gid())) == Query::Yes);
            assert!(Query::from(grants(1).contains(&gid())) == Query::No);
        }
    }

    /// Marker selecting the re-executed child role. The parent spawns this
    /// test binary with a child-local `PATH` and CWD; no test ever mutates
    /// its own process-global environment.
    const FIND_ON_PATH_CHILD_ENV: &str = "V2RAY_RS_FIND_ON_PATH_CHILD";
    const FIND_ON_PATH_CHILD_NAME: &str = "V2RAY_RS_FIND_ON_PATH_NAME";
    const FIND_ON_PATH_FIXTURE: &str = "v2ray-rs-findpath-fixture";

    fn find_on_path_child_duty() {
        let name = std::env::var(FIND_ON_PATH_CHILD_NAME).expect("child fixture name");
        match find_on_path(&name) {
            Some(found) => println!("FOUND:{}", found.display()),
            None => println!("FOUND:"),
        }
    }

    fn run_find_on_path_child(test_name: &str, path_env: &str, cwd: &Path) -> String {
        run_find_on_path_child_as(test_name, path_env, cwd, None)
    }

    fn run_find_on_path_child_as(
        test_name: &str,
        path_env: &str,
        cwd: &Path,
        creds: Option<(u32, u32)>,
    ) -> String {
        let exe = std::env::current_exe().unwrap();
        let mut command = std::process::Command::new(&exe);
        // Substring filter, not `--exact`: the harness matches against
        // the full `tun::tests::` path, which a bare function name never
        // equals. The name is unique enough that exactly one test runs.
        command
            .args([test_name, "--nocapture"])
            .env(FIND_ON_PATH_CHILD_ENV, "1")
            .env(FIND_ON_PATH_CHILD_NAME, FIND_ON_PATH_FIXTURE)
            .env("PATH", path_env)
            .current_dir(cwd);
        if let Some((uid, gid)) = creds {
            use std::os::unix::process::CommandExt;
            command.gid(gid).uid(uid);
        }
        let output = command.output().expect("re-executing the test binary");
        assert!(
            output.status.success(),
            "child harness failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    fn find_on_path_fixture_dir() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::TempDir::new().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let helper = bin.join(FIND_ON_PATH_FIXTURE);
        std::fs::write(&helper, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o755)).unwrap();
        dir
    }

    #[test]
    fn path_lookup_uses_absolute_entries_only() {
        let entries: Vec<PathBuf> =
            absolute_path_entries(std::ffi::OsStr::new("bin:/usr/bin:")).collect();
        assert_eq!(entries, vec![PathBuf::from("/usr/bin")]);
    }

    #[test]
    fn find_on_path_ignores_a_relative_entry_even_when_the_file_exists() {
        if std::env::var_os(FIND_ON_PATH_CHILD_ENV).is_some() {
            find_on_path_child_duty();
            return;
        }
        let dir = find_on_path_fixture_dir();
        let stdout = run_find_on_path_child(
            "find_on_path_ignores_a_relative_entry_even_when_the_file_exists",
            "bin",
            dir.path(),
        );
        let found = stdout
            .lines()
            .find_map(|line| line.strip_prefix("FOUND:"))
            .expect("child printed a find_on_path result");
        assert_eq!(found, "");
    }

    #[test]
    fn find_on_path_resolves_an_absolute_entry() {
        if std::env::var_os(FIND_ON_PATH_CHILD_ENV).is_some() {
            find_on_path_child_duty();
            return;
        }
        let dir = find_on_path_fixture_dir();
        let path_env = format!(":bin:{}", dir.path().join("bin").display());
        let stdout = run_find_on_path_child(
            "find_on_path_resolves_an_absolute_entry",
            &path_env,
            dir.path(),
        );
        let found = stdout
            .lines()
            .find_map(|line| line.strip_prefix("FOUND:"))
            .expect("child printed a find_on_path result");
        assert_eq!(
            Path::new(found),
            dir.path().join("bin").join(FIND_ON_PATH_FIXTURE)
        );
    }

    #[test]
    fn find_on_path_reports_none_for_a_relative_entry_without_the_file() {
        if std::env::var_os(FIND_ON_PATH_CHILD_ENV).is_some() {
            find_on_path_child_duty();
            return;
        }
        let dir = tempfile::TempDir::new().unwrap();
        let stdout = run_find_on_path_child(
            "find_on_path_reports_none_for_a_relative_entry_without_the_file",
            "no-such-dir",
            dir.path(),
        );
        let found = stdout
            .lines()
            .find_map(|line| line.strip_prefix("FOUND:"))
            .expect("child printed a find_on_path result");
        assert_eq!(found, "");
    }

    #[test]
    fn find_in_absolute_path_skips_an_inaccessible_first_candidate() {
        use std::os::unix::fs::PermissionsExt;
        if std::env::var_os(FIND_ON_PATH_CHILD_ENV).is_some() {
            find_on_path_child_duty();
            return;
        }
        let dir = tempfile::TempDir::new().unwrap();
        let blocked = dir.path().join("blocked");
        let usable = dir.path().join("usable");
        std::fs::create_dir(&blocked).unwrap();
        std::fs::create_dir(&usable).unwrap();
        let shadow = blocked.join(FIND_ON_PATH_FIXTURE);
        std::fs::write(&shadow, b"#!/bin/sh\nexit 0\n").unwrap();
        // Owner execute is off while group execute is on, so a mode-bit test
        // accepts the file but the owner class denies the caller access.
        std::fs::set_permissions(&shadow, std::fs::Permissions::from_mode(0o010)).unwrap();
        let target = usable.join(FIND_ON_PATH_FIXTURE);
        std::fs::write(&target, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path_env = format!("{}:{}", blocked.display(), usable.display());
        let found = if nix::unistd::getuid().is_root() {
            for entry in [dir.path(), blocked.as_path(), usable.as_path()] {
                std::fs::set_permissions(entry, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            nix::unistd::chown(
                &shadow,
                Some(nix::unistd::Uid::from_raw(65534)),
                Some(nix::unistd::Gid::from_raw(65534)),
            )
            .unwrap();
            let stdout = run_find_on_path_child_as(
                "find_in_absolute_path_skips_an_inaccessible_first_candidate",
                &path_env,
                dir.path(),
                Some((65534, 65534)),
            );
            let found = stdout
                .lines()
                .find_map(|line| line.strip_prefix("FOUND:"))
                .expect("child printed a find_on_path result");
            (!found.is_empty()).then(|| PathBuf::from(found))
        } else {
            find_in_absolute_path(FIND_ON_PATH_FIXTURE, std::ffi::OsStr::new(&path_env))
        };
        assert_eq!(found, Some(target));
    }

    #[tokio::test]
    async fn spawn_reader_caps_total_lines_and_line_length() {
        let mut payload = Vec::new();
        for i in 0..(MAX_HELPER_OUTPUT_LINES + 50) {
            payload.extend_from_slice(format!("line-{i}\n").as_bytes());
        }
        let sink = Arc::new(Mutex::new(Vec::new()));
        let handle = spawn_reader(std::io::Cursor::new(payload), Arc::clone(&sink));
        handle.await.unwrap();
        assert_eq!(sink.lock().unwrap().len(), MAX_HELPER_OUTPUT_LINES);
    }
}
