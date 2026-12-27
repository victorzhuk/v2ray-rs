use std::ffi::CString;
use std::fs::{DirBuilder, File, OpenOptions};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use futures::TryStreamExt;
use rtnetlink::packet_core::{Emitable, Nla, Parseable};
use rtnetlink::packet_route::link::{
    InfoData, InfoKind, InfoTun, LinkAttribute, LinkInfo, LinkMessage,
};
use rtnetlink::packet_route::route::{
    RouteAttribute, RouteFlags, RouteMessage, RouteMessageBuffer,
};
use rtnetlink::packet_route::rule::{RuleAttribute, RuleMessage, RuleMessageBuffer};
use rtnetlink::{Handle, IpVersion, LinkDummy, LinkUnspec, RouteMessageBuilder};
use v2ray_rs_tun_session::{
    ALIAS_PREFIX, Ownership, Phase, ProcessIdentity, RESERVATION_NAME, Resource, Session,
};

use crate::net;

const IFLA_TUN_TYPE: u16 = 3;
const IFF_TUN_TYPE: u8 = 1;

fn open_verified_runtime_dir(dir: &Path, euid: u32) -> Result<File, String> {
    let opened = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(dir)
        .map_err(|e| format!("open route helper lock dir {}: {e}", dir.display()))?;
    let meta = opened
        .metadata()
        .map_err(|e| format!("stat route helper lock dir {}: {e}", dir.display()))?;
    if !meta.is_dir() || meta.uid() != euid || meta.mode() & 0o777 != 0o700 {
        return Err(format!(
            "route helper lock dir {} must be an owner-only 0700 directory",
            dir.display()
        ));
    }
    Ok(opened)
}

pub(crate) fn mutation_lock_in(dir: &Path, euid: u32, netns_inode: u64) -> Result<File, String> {
    let dir_file = open_verified_runtime_dir(dir, euid)?;
    let name = format!("v2ray-rs-netctl-{netns_inode}.lock");
    let name_c = CString::new(name.as_str()).map_err(|_| "invalid lock file name".to_string())?;
    // SAFETY: dir_file is an open directory fd and name_c is NUL-terminated.
    let fd = unsafe {
        libc::openat(
            dir_file.as_raw_fd(),
            name_c.as_ptr(),
            libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            0o600,
        )
    };
    if fd < 0 {
        let error = std::io::Error::last_os_error();
        return Err(format!(
            "open route helper lock {}/{name}: {error}",
            dir.display()
        ));
    }
    // SAFETY: openat returned a fresh owned descriptor.
    let file = unsafe { File::from_raw_fd(fd) };
    let meta = file
        .metadata()
        .map_err(|e| format!("stat route helper lock {}/{name}: {e}", dir.display()))?;
    if !meta.is_file() || meta.uid() != euid || meta.nlink() != 1 || meta.mode() & 0o777 != 0o600 {
        return Err(format!(
            "route helper lock {}/{name} must be an owner-only 0600 regular file",
            dir.display()
        ));
    }
    // SAFETY: `file` is a valid open descriptor; flock reports every failure
    // through its return value and errno.
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        let error = std::io::Error::last_os_error();
        return Err(format!(
            "another route helper operation holds the lock on {}/{name}: {error}",
            dir.display()
        ));
    }
    Ok(file)
}

/// Serializes route helper mutations per effective UID and per network
/// namespace under a verified owner-only `0700` runtime directory. Fails
/// closed on symlinks, hardlinks, wrong owners, and permissive modes without
/// modifying the existing file.
pub fn mutation_lock() -> Result<File, String> {
    // SAFETY: geteuid has no preconditions and leaves credentials unchanged.
    let euid = unsafe { libc::geteuid() };
    let netns_inode = std::fs::metadata("/proc/self/ns/net")
        .map_err(|e| format!("read network namespace inode: {e}"))?
        .ino();
    let dir = if euid == 0 {
        let path = PathBuf::from("/run/v2ray-rs-netctl");
        if let Err(e) = DirBuilder::new().mode(0o700).create(&path)
            && e.kind() != std::io::ErrorKind::AlreadyExists
        {
            return Err(format!(
                "create route helper lock dir {}: {e}",
                path.display()
            ));
        }
        path
    } else {
        PathBuf::from(format!("/run/user/{euid}"))
    };
    mutation_lock_in(&dir, euid, netns_inode)
}

pub struct Owner {
    path: PathBuf,
    session: Session<String>,
    owner_uid: u32,
}

impl Owner {
    pub fn open(path: &Path, iface: &str, expected_session: &str) -> Result<Self, String> {
        if iface == RESERVATION_NAME {
            return Err("TUN interface name is reserved for ownership tracking".into());
        }
        let (session, owner_uid): (Session<String>, u32) =
            v2ray_rs_tun_session::read_with_owner(path)
                .map_err(|e| format!("read TUN ownership journal: {e}"))?;
        if session.backend != "xray" || session.iface != iface {
            return Err(
                "journal backend or interface does not match the requested operation".into(),
            );
        }
        let ownership = session
            .ownership
            .as_ref()
            .ok_or("legacy TUN state requires explicit operator recovery")?;
        if ownership.session_id.to_string() != expected_session {
            return Err("TUN journal session identity changed".into());
        }
        ownership.verify_epoch().map_err(|e| e.to_string())?;
        Ok(Self {
            path: path.to_owned(),
            session,
            owner_uid,
        })
    }

    fn alias(&self) -> String {
        format!(
            "{ALIAS_PREFIX}{}:{}",
            self.owner_uid,
            self.state().session_id
        )
    }

    fn state(&self) -> &Ownership {
        self.session
            .ownership
            .as_ref()
            .expect("validated ownership")
    }

    fn state_mut(&mut self) -> &mut Ownership {
        self.session
            .ownership
            .as_mut()
            .expect("validated ownership")
    }

    fn save(&self) -> Result<(), String> {
        v2ray_rs_tun_session::write(&self.path, &self.session)
            .map_err(|e| format!("write TUN ownership journal: {e}"))
    }

    pub async fn reserve(&mut self, handle: &Handle) -> Result<(), String> {
        check_reserve_phase(self.state().phase)?;
        if let Some(link) = link(handle, RESERVATION_NAME).await? {
            self.verify_marker(&link)?;
            let live = self.verify_resources(handle).await?;
            self.verify_device(handle, true).await?;
            self.state_mut().resources = live;
            self.state_mut().pending = None;
        } else {
            let iface = &self.session.iface;
            let flag = if self.session.backend == "sing-box" {
                "--singbox"
            } else {
                "--xray"
            };
            if self.state().phase != Phase::Prepared
                || !self.state().resources.is_empty()
                || self.state().pending.is_some()
            {
                return Err(format!(
                    "TUN kernel reservation is missing; explicit operator recovery is required; \
                     run `v2ray-rs-netctl recover --iface {iface} {flag} --force-legacy` as root, \
                     or use Recover TUN routes in the app"
                ));
            }
            if !snapshot(handle).await?.is_empty() {
                return Err(format!(
                    "xray routing table or rule priorities are already in use; run operator \
                     recovery (Recover TUN routes in the app, or `v2ray-rs-netctl recover \
                     --iface {iface} {flag} --force-legacy` as root)"
                ));
            }
            if link(handle, &self.session.iface).await?.is_some() {
                return Err(format!(
                    "TUN interface name is already in use; run operator recovery (Recover TUN \
                     routes in the app, or `v2ray-rs-netctl recover --iface {iface} {flag} \
                     --force-legacy` as root)"
                ));
            }
            handle
                .link()
                .add(
                    LinkDummy::new(RESERVATION_NAME)
                        .append_extra_attribute(LinkAttribute::IfAlias(self.alias()))
                        .build(),
                )
                .execute()
                .await
                .map_err(|e| format!("reserve xray routing state: {e}"))?;
            let marker = link(handle, RESERVATION_NAME)
                .await?
                .ok_or("TUN reservation disappeared")?;
            check_new_marker(&marker, &self.alias())?;
            self.state_mut().reservation_ifindex = Some(marker.header.index);
            self.save()?;
            handle
                .link()
                .set(
                    LinkUnspec::new_with_index(marker.header.index)
                        .append_extra_attribute(LinkAttribute::IfAlias(self.alias()))
                        .build(),
                )
                .execute()
                .await
                .map_err(|e| format!("mark routing reservation ownership: {e}"))?;
            let marker = link(handle, RESERVATION_NAME)
                .await?
                .ok_or("TUN reservation disappeared")?;
            self.verify_marker(&marker)?;
        }
        self.state_mut().phase = Phase::Reserved;
        self.save()
    }

    fn verify_marker(&mut self, marker: &LinkMessage) -> Result<(), String> {
        let alias = self.alias();
        let dummy = marker.attributes.iter().any(|a| {
            matches!(a, LinkAttribute::LinkInfo(info)
            if info.contains(&LinkInfo::Kind(InfoKind::Dummy)))
        });
        if !dummy {
            return Err("routing reservation is not a dummy link".into());
        }
        if !marker.attributes.contains(&LinkAttribute::IfAlias(alias)) {
            return Err("routing reservation alias belongs to another session".into());
        }
        if self
            .state()
            .reservation_ifindex
            .is_some_and(|i| i != marker.header.index)
        {
            return Err("routing reservation interface index changed".into());
        }
        self.state_mut().reservation_ifindex = Some(marker.header.index);
        Ok(())
    }

    async fn verify_resources(&self, handle: &Handle) -> Result<Vec<Resource>, String> {
        let live = snapshot(handle).await?;
        verify_inventory(&self.state().resources, &live)?;
        Ok(live)
    }

    async fn verify_device(&self, handle: &Handle, absent_ok: bool) -> Result<Option<u32>, String> {
        let Some(device) = link(handle, &self.session.iface).await? else {
            return if absent_ok {
                Ok(None)
            } else {
                Err("TUN device is absent".into())
            };
        };
        device_identity_error(
            &self.session.iface,
            self.state().device_ifindex,
            device.header.index,
            device
                .attributes
                .contains(&LinkAttribute::IfAlias(self.alias())),
            is_kernel_tun_link(&device),
        )?;
        Ok(Some(device.header.index))
    }

    pub async fn attach(&mut self, handle: &Handle, expected: u32) -> Result<(), String> {
        let reservation =
            attach_reservation_index(self.state().phase, self.state().reservation_ifindex)?;
        let marker = link(handle, RESERVATION_NAME)
            .await?
            .ok_or("TUN reservation is missing")?;
        self.verify_marker(&marker)?;
        self.verify_resources(handle).await?;
        let device = link(handle, &self.session.iface)
            .await?
            .ok_or("TUN device is absent")?;
        crate::validate::check_ifindex(&self.session.iface, expected, device.header.index)?;
        if !is_kernel_tun_link(&device) {
            return Err(format!(
                "refusing xray-up on {}: not a TUN device",
                self.session.iface
            ));
        }
        if device.attributes.iter().any(|a| {
            matches!(a, LinkAttribute::IfAlias(alias)
            if !alias.is_empty() && alias != &self.alias())
        }) {
            return Err("TUN device carries another owner's identity".into());
        }
        device_created_after_reservation(
            &self.session.iface,
            device.header.index,
            Some(reservation),
        )?;
        self.state_mut().device_ifindex = Some(expected);
        self.state_mut().phase = Phase::Applying;
        self.save()?;
        handle
            .link()
            .set(
                LinkUnspec::new_with_index(expected)
                    .append_extra_attribute(LinkAttribute::IfAlias(self.alias()))
                    .build(),
            )
            .execute()
            .await
            .map_err(|e| format!("mark TUN device ownership: {e}"))?;
        self.verify_device(handle, false).await?;
        Ok(())
    }

    pub async fn begin(&mut self, handle: &Handle, intent: Resource) -> Result<bool, String> {
        let live = self.verify_resources(handle).await?;
        let matching = live
            .iter()
            .filter(|resource| matches_intent(&intent, resource))
            .count();
        if matching > 1 {
            return Err("duplicate routing resources make ownership ambiguous".into());
        }
        if matching == 1 {
            return Ok(false);
        }
        self.state_mut().pending = Some(intent);
        self.save()?;
        Ok(true)
    }

    pub async fn finish(&mut self, handle: &Handle) -> Result<(), String> {
        let live = snapshot(handle).await?;
        let intent = self
            .state()
            .pending
            .as_ref()
            .ok_or("missing mutation intent")?;
        let matches: Vec<_> = live
            .iter()
            .filter(|resource| matches_intent(intent, resource))
            .collect();
        if matches.len() != 1 {
            return Err("routing mutation outcome is ambiguous; journal retained".into());
        }
        let observed = matches[0].clone();
        let mut owned = self.state().resources.clone();
        if !owned
            .iter()
            .any(|existing| resource_semantically_eq(existing, &observed))
        {
            owned.push(observed);
        }
        verify_inventory(&owned, &live)?;
        self.state_mut().resources = owned;
        self.state_mut().pending = None;
        self.save()
    }

    pub fn active(&mut self) -> Result<(), String> {
        check_active_phase(self.state().phase)?;
        self.state_mut().phase = Phase::Active;
        self.save()
    }

    pub async fn remove_exclusions(&mut self, handle: &Handle) -> Result<(), String> {
        self.remove_rules_at_priority(handle, net::RULE_PREF_EXCLUDE, None)
            .await
    }

    /// Removes owned rules at `priority` from the kernel and the journal,
    /// keeping only rules whose UID range is exactly `keep_uid` when one is
    /// given. Journal entries at `priority` whose rule is already absent from
    /// the kernel are pruned too, so an absent-flag rerun leaves neither a
    /// kernel rule nor a stale ownership record. Idempotent: an absent rule
    /// leaves the deletion satisfied, and a kept rule stays journaled.
    pub async fn remove_rules_at_priority(
        &mut self,
        handle: &Handle,
        priority: u32,
        keep_uid: Option<u32>,
    ) -> Result<(), String> {
        let live = self.verify_resources(handle).await?;
        for resource in live {
            if let Resource::Rule(bytes) = &resource {
                let rule = decode_rule(bytes)?;
                if rule_matches_removal(&rule, priority, keep_uid) {
                    remove(handle, &resource).await?;
                    self.state_mut()
                        .resources
                        .retain(|owned| !resource_semantically_eq(owned, &resource));
                    self.save()?;
                }
            }
        }
        // The loop above removed every live rule matching the removal
        // predicate, so a journal entry still matching it claims kernel state
        // that no longer exists; dropping those keeps reruns converged instead
        // of accumulating unreachable ownership records.
        let mut stale = Vec::new();
        for owned in &self.state().resources {
            let Resource::Rule(bytes) = owned else {
                continue;
            };
            if rule_matches_removal(&decode_rule(bytes)?, priority, keep_uid) {
                stale.push(owned.clone());
            }
        }
        if !stale.is_empty() {
            self.state_mut()
                .resources
                .retain(|owned| !stale.iter().any(|s| resource_semantically_eq(s, owned)));
            self.save()?;
        }
        Ok(())
    }

    pub async fn cleanup(
        &mut self,
        handle: &Handle,
        caller: &ProcessIdentity,
    ) -> Result<(), String> {
        if self.state().phase == Phase::Complete {
            return Ok(());
        }
        if self
            .state()
            .controller_is_foreign_and_alive(caller)
            .map_err(|e| format!("check TUN session controller: {e}"))?
        {
            return Err(format!(
                "TUN session controller (PID {}) is alive; automatic cleanup refused",
                self.state().controller.pid
            ));
        }
        let Some(marker) = link(handle, RESERVATION_NAME).await? else {
            if self.state().phase == Phase::Prepared
                && self.state().resources.is_empty()
                && self.state().pending.is_none()
                && self.state().device_ifindex.is_none()
            {
                if !snapshot(handle).await?.is_empty()
                    || link(handle, &self.session.iface).await?.is_some()
                {
                    return Err(
                        "unowned TUN routing state is present; explicit operator recovery is required"
                            .into(),
                    );
                }
                self.state_mut().phase = Phase::Complete;
                return self.save();
            }
            return Err("TUN reservation is missing; automatic cleanup is unsafe".into());
        };
        self.verify_marker(&marker)?;
        let live = self.verify_resources(handle).await?;
        let device = self.verify_device(handle, true).await?;
        self.state_mut().phase = Phase::Cleaning;
        self.save()?;
        let mut failures = Vec::new();
        for resource in &live {
            match remove(handle, resource).await {
                Err(error) => failures.push(error),
                Ok(()) => {
                    self.state_mut()
                        .resources
                        .retain(|owned| !resource_semantically_eq(owned, resource));
                    self.save()?;
                }
            }
        }
        if !failures.is_empty() {
            return Err(failures.join("; "));
        }
        if !snapshot(handle).await?.is_empty() {
            return Err("routing state remains after cleanup".into());
        }
        if device.is_some()
            && let Some(index) = self.verify_device(handle, true).await?
        {
            match handle.link().del(index).execute().await {
                Ok(()) => {}
                Err(e) if net::is_no_such_device(&e) => {}
                Err(e) => return Err(format!("delete owned TUN device: {e}")),
            }
        }
        if link(handle, &self.session.iface).await?.is_some() {
            return Err("TUN device remains after cleanup".into());
        }
        let marker = link(handle, RESERVATION_NAME)
            .await?
            .ok_or("TUN reservation disappeared during cleanup")?;
        self.verify_marker(&marker)?;
        // The journal stays Cleaning if this acknowledgement is lost. Recovery
        // then refuses to assume a missing reservation proves successful cleanup.
        handle
            .link()
            .del(marker.header.index)
            .execute()
            .await
            .map_err(|e| format!("release TUN reservation: {e}"))?;
        self.state_mut().phase = Phase::Complete;
        self.state_mut().resources.clear();
        self.state_mut().pending = None;
        self.save()
    }
}

/// Splits the TUN device identity refusal so a recreated ifindex names both
/// indexes: the operator must be able to tell an orphaned session's device
/// from a hijacked alias before reaching for recovery. Pure so tests cover
/// the decision without a netlink handle.
fn device_identity_error(
    iface: &str,
    recorded: Option<u32>,
    live: u32,
    alias_ok: bool,
    tun_ok: bool,
) -> Result<(), String> {
    if !alias_ok || !tun_ok {
        return Err("TUN device identity changed; refusing to touch networking".into());
    }
    if recorded != Some(live) {
        let recorded = recorded.map_or("none".to_string(), |index| index.to_string());
        return Err(format!(
            "TUN device {iface} was recreated (ifindex {live} != recorded {recorded}); \
             the previous session's device is gone - operator recovery required"
        ));
    }
    Ok(())
}

fn check_new_marker(marker: &LinkMessage, expected_alias: &str) -> Result<(), String> {
    let dummy = marker.attributes.iter().any(|a| {
        matches!(a, LinkAttribute::LinkInfo(info)
        if info.contains(&LinkInfo::Kind(InfoKind::Dummy)))
    });
    if !dummy {
        return Err("routing reservation is not a dummy link".into());
    }
    let alias_ok = marker
        .attributes
        .iter()
        .find_map(|a| match a {
            LinkAttribute::IfAlias(alias) => Some(alias.as_str()),
            _ => None,
        })
        .is_none_or(|alias| alias.is_empty() || alias == expected_alias);
    if !alias_ok {
        return Err("routing reservation alias belongs to another session".into());
    }
    Ok(())
}

/// Whether a link reports the kernel TUN kind with `IFLA_TUN_TYPE == IFF_TUN`
/// (rejecting TAP devices and links lacking `InfoData::Tun`).
pub(crate) fn is_kernel_tun_link(link: &LinkMessage) -> bool {
    link.attributes.iter().any(|attribute| {
        let LinkAttribute::LinkInfo(info) = attribute else {
            return false;
        };
        let is_tun_kind = info.contains(&LinkInfo::Kind(InfoKind::Tun));
        let is_iff_tun = info.iter().any(|item| match item {
            LinkInfo::Data(InfoData::Tun(attrs)) => attrs.iter().any(|attr| {
                let InfoTun::Other(nla) = attr else {
                    return false;
                };
                if nla.kind() == IFLA_TUN_TYPE && nla.value_len() == 1 {
                    let mut val = [0u8; 1];
                    nla.emit_value(&mut val);
                    val == [IFF_TUN_TYPE]
                } else {
                    false
                }
            }),
            _ => false,
        });
        is_tun_kind && is_iff_tun
    })
}

/// A TUN device must have been created after the session's reservation dummy:
/// an older ifindex belongs to a device that predates the session. Pure so the
/// decision is testable without netlink.
fn device_created_after_reservation(
    iface: &str,
    device: u32,
    reservation: Option<u32>,
) -> Result<(), String> {
    if reservation.is_none_or(|reservation| device <= reservation) {
        let reservation = reservation.map_or_else(|| "none".to_string(), |r| r.to_string());
        Err(format!(
            "TUN device {iface} (ifindex {device}) existed before this session's routing reservation (ifindex {reservation}); refusing to adopt it"
        ))
    } else {
        Ok(())
    }
}

/// Attach resumes a journal whose reservation is already persisted. A
/// `Prepared` journal never reserved, and a missing reservation index must not
/// be backfilled from the live marker because that would authorize adopting an
/// unrelated device. Pure so tests cover the decision without netlink.
fn attach_reservation_index(phase: Phase, reservation_ifindex: Option<u32>) -> Result<u32, String> {
    if phase == Phase::Prepared {
        return Err(
            "TUN routing reservation has not been recorded; explicit operator recovery is required"
                .into(),
        );
    }
    check_reserve_phase(phase)?;
    reservation_ifindex.ok_or_else(|| {
        "TUN routing reservation ifindex is missing from the journal; explicit operator recovery is required"
            .into()
    })
}

/// A crash respawn may resume from any pre-cleanup phase, but a journal left
/// in `Cleaning` by a failed teardown is not resumable.
fn check_reserve_phase(phase: Phase) -> Result<(), String> {
    match phase {
        Phase::Cleaning => Err(
            "interrupted cleanup is not resumable; explicit operator recovery is required".into(),
        ),
        Phase::Complete => Err("completed TUN journal cannot start another session".into()),
        Phase::Prepared | Phase::Reserved | Phase::Applying | Phase::Active => Ok(()),
    }
}

fn check_active_phase(phase: Phase) -> Result<(), String> {
    if phase == Phase::Applying {
        Ok(())
    } else {
        Err(format!(
            "TUN session phase is {phase:?}; only an applying session can be marked active"
        ))
    }
}

pub fn encode(message: &impl Emitable) -> Vec<u8> {
    let mut bytes = vec![0; message.buffer_len()];
    message.emit(&mut bytes);
    bytes
}

fn decode_rule(bytes: &[u8]) -> Result<RuleMessage, String> {
    RuleMessage::parse(&RuleMessageBuffer::new_checked(&bytes).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

/// Whether a rule at `priority` is due for deletion: it matches the priority
/// and, when `keep_uid` is set, carries a different (or wider) UID range.
fn rule_matches_removal(rule: &RuleMessage, priority: u32, keep_uid: Option<u32>) -> bool {
    net::rule_priority(rule) == Some(priority)
        && keep_uid.is_none_or(|uid| net::rule_uid(rule) != Some(uid))
}

fn decode_route(bytes: &[u8]) -> Result<RouteMessage, String> {
    RouteMessage::parse(&RouteMessageBuffer::new_checked(&bytes).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())
}

fn matches_intent(intent: &Resource, live: &Resource) -> bool {
    match (intent, live) {
        (Resource::Rule(a), Resource::Rule(b)) => {
            let (Ok(a), Ok(b)) = (decode_rule(a), decode_rule(b)) else {
                return false;
            };
            a.header.family == b.header.family
                && a.header.action == b.header.action
                && a.header.src_len == b.header.src_len
                && a.header.dst_len == b.header.dst_len
                && net::rule_table(&a) == net::rule_table(&b)
                && a.attributes
                    .iter()
                    .filter(|a| !matches!(a, RuleAttribute::Table(_)))
                    .all(|attribute| {
                        b.attributes.contains(attribute)
                            // Linux can omit a zero mark while still reporting its mask.
                            || (*attribute == RuleAttribute::FwMark(0)
                                && a.attributes.iter().any(
                                    |attr| matches!(attr, RuleAttribute::FwMask(mask) if *mask != 0),
                                )
                                && !b.attributes.iter().any(
                                    |attr| matches!(attr, RuleAttribute::FwMark(_)),
                                ))
                    })
        }
        (Resource::Route(a), Resource::Route(b)) => {
            let (Ok(a), Ok(b)) = (decode_route(a), decode_route(b)) else {
                return false;
            };
            a.header.address_family == b.header.address_family
                && a.header.destination_prefix_length == b.header.destination_prefix_length
                && a.header.kind == b.header.kind
                && (a.header.address_family == rtnetlink::packet_route::AddressFamily::Inet6
                    || a.header.scope == b.header.scope)
                && a.header.protocol == b.header.protocol
                && route_table(&a) == route_table(&b)
                && a.attributes
                    .iter()
                    .filter(|attribute| {
                        !(matches!(attribute, RouteAttribute::Table(_))
                            || a.header.destination_prefix_length == 0
                                && matches!(attribute, RouteAttribute::Destination(_)))
                    })
                    .all(|attribute| b.attributes.contains(attribute))
        }
        _ => false,
    }
}

fn multiset_eq<T: PartialEq>(a: &[T], b: &[T]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut matched = vec![false; b.len()];
    for item in a {
        let Some(index) = b
            .iter()
            .enumerate()
            .find_map(|(i, other)| (!matched[i] && other == item).then_some(i))
        else {
            return false;
        };
        matched[index] = true;
    }
    true
}

fn resource_semantically_eq(a: &Resource, b: &Resource) -> bool {
    match (a, b) {
        (Resource::Rule(a), Resource::Rule(b)) => {
            let (Ok(a), Ok(b)) = (decode_rule(a), decode_rule(b)) else {
                return false;
            };
            let a_attrs: Vec<_> = a
                .attributes
                .iter()
                .filter(|attr| !matches!(attr, RuleAttribute::Table(_)))
                .collect();
            let b_attrs: Vec<_> = b
                .attributes
                .iter()
                .filter(|attr| !matches!(attr, RuleAttribute::Table(_)))
                .collect();
            a.header.family == b.header.family
                && a.header.dst_len == b.header.dst_len
                && a.header.src_len == b.header.src_len
                && a.header.tos == b.header.tos
                && a.header.action == b.header.action
                && a.header.flags == b.header.flags
                && net::rule_table(&a) == net::rule_table(&b)
                && multiset_eq(&a_attrs, &b_attrs)
        }
        (Resource::Route(a), Resource::Route(b)) => {
            let (Ok(a), Ok(b)) = (decode_route(a), decode_route(b)) else {
                return false;
            };
            let a_flags = a.header.flags.difference(RouteFlags::Linkdown);
            let b_flags = b.header.flags.difference(RouteFlags::Linkdown);
            let a_attrs: Vec<_> = a
                .attributes
                .iter()
                .filter(|attr| {
                    !matches!(
                        attr,
                        RouteAttribute::Table(_) | RouteAttribute::CacheInfo(_)
                    )
                })
                .collect();
            let b_attrs: Vec<_> = b
                .attributes
                .iter()
                .filter(|attr| {
                    !matches!(
                        attr,
                        RouteAttribute::Table(_) | RouteAttribute::CacheInfo(_)
                    )
                })
                .collect();
            a.header.address_family == b.header.address_family
                && a.header.destination_prefix_length == b.header.destination_prefix_length
                && a.header.source_prefix_length == b.header.source_prefix_length
                && a.header.tos == b.header.tos
                && a.header.protocol == b.header.protocol
                && a.header.scope == b.header.scope
                && a.header.kind == b.header.kind
                && a_flags == b_flags
                && route_table(&a) == route_table(&b)
                && multiset_eq(&a_attrs, &b_attrs)
        }
        _ => false,
    }
}

pub fn verify_inventory(owned: &[Resource], live: &[Resource]) -> Result<(), String> {
    let mut matched = vec![false; owned.len()];
    for resource in live {
        let Some(index) = owned.iter().enumerate().find_map(|(index, owned)| {
            (!matched[index] && resource_semantically_eq(owned, resource)).then_some(index)
        }) else {
            return Err(
                "foreign or unacknowledged routing state found. Automatic mutation refused".into(),
            );
        };
        matched[index] = true;
    }
    Ok(())
}

async fn remove(handle: &Handle, resource: &Resource) -> Result<(), String> {
    let result = match resource {
        Resource::Rule(bytes) => handle.rule().del(decode_rule(bytes)?).execute().await,
        Resource::Route(bytes) => handle.route().del(decode_route(bytes)?).execute().await,
    };
    match result {
        Ok(()) => Ok(()),
        // The kernel may have dropped the object between the snapshot and this
        // delete; that outcome leaves nothing to remove.
        Err(e) if net::is_no_such_object(&e) => Ok(()),
        Err(e) => Err(format!("delete journaled resource: {e}")),
    }
}

fn route_table(route: &RouteMessage) -> u32 {
    route
        .attributes
        .iter()
        .find_map(|attribute| match attribute {
            RouteAttribute::Table(table) => Some(*table),
            _ => None,
        })
        .unwrap_or(route.header.table as u32)
}

async fn snapshot(handle: &Handle) -> Result<Vec<Resource>, String> {
    let mut resources = Vec::new();
    for version in [IpVersion::V4, IpVersion::V6] {
        if version == IpVersion::V6 && !net::host_has_ipv6() {
            continue;
        }
        let mut rules = handle.rule().get(version).execute();
        while let Some(rule) = rules
            .try_next()
            .await
            .map_err(|e| format!("read routing rules: {e}"))?
        {
            if net::is_xray_rule(&rule) || net::rule_table(&rule) == net::XRAY_ROUTE_TABLE {
                resources.push(Resource::Rule(encode(&rule)));
            }
        }
    }
    let v4 = RouteMessageBuilder::<std::net::Ipv4Addr>::new().build();
    let v6 = RouteMessageBuilder::<std::net::Ipv6Addr>::new().build();
    for query in [v4, v6] {
        if query.header.address_family == rtnetlink::packet_route::AddressFamily::Inet6
            && !net::host_has_ipv6()
        {
            continue;
        }
        let mut routes = handle.route().get(query).execute();
        while let Some(route) = routes
            .try_next()
            .await
            .map_err(|e| format!("read routes: {e}"))?
        {
            if route_table(&route) == net::XRAY_ROUTE_TABLE {
                resources.push(Resource::Route(encode(&route)));
            }
        }
    }
    Ok(resources)
}

async fn link(handle: &Handle, name: &str) -> Result<Option<LinkMessage>, String> {
    let mut links = handle.link().get().match_name(name.to_owned()).execute();
    match links.try_next().await {
        Ok(link) => Ok(link),
        Err(error) if net::is_no_such_device(&error) => Ok(None),
        Err(error) => Err(format!("read link {name}: {error}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rtnetlink::packet_core::DefaultNla;
    use rtnetlink::packet_route::route::{RouteCacheInfo, RouteCacheInfoBuffer};
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn rule_resource(priority: u32, table: u32) -> Resource {
        let mut rule = RuleMessage::default();
        rule.attributes.push(RuleAttribute::Priority(priority));
        rule.attributes.push(RuleAttribute::Table(table));
        Resource::Rule(encode(&rule))
    }

    fn private_tempdir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    #[test]
    fn mutation_lock_checks_runtime_dir_file_safety_and_contention() {
        let dir = private_tempdir();
        let euid = unsafe { libc::geteuid() };
        let ns = 4242u64;

        let lock = mutation_lock_in(dir.path(), euid, ns).unwrap();
        assert!(mutation_lock_in(dir.path(), euid, ns).is_err());
        drop(lock);

        let lock_path = dir.path().join(format!("v2ray-rs-netctl-{ns}.lock"));
        std::fs::set_permissions(&lock_path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(mutation_lock_in(dir.path(), euid, ns).is_err());
        assert_eq!(
            std::fs::metadata(&lock_path).unwrap().mode() & 0o777,
            0o644,
            "refusal must not chmod a pre-existing permissive lock"
        );
        std::fs::remove_file(&lock_path).unwrap();

        let target = dir.path().join("target");
        std::fs::write(&target, b"").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        symlink(&target, &lock_path).unwrap();
        assert!(mutation_lock_in(dir.path(), euid, ns).is_err());
        std::fs::remove_file(&lock_path).unwrap();

        std::fs::hard_link(&target, &lock_path).unwrap();
        assert!(mutation_lock_in(dir.path(), euid, ns).is_err());
        std::fs::remove_file(&lock_path).unwrap();

        let bad_dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(bad_dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(mutation_lock_in(bad_dir.path(), euid, ns).is_err());
    }

    #[test]
    fn inventory_refuses_foreign_and_duplicate_objects() {
        let own = rule_resource(8997, 254);
        let foreign = rule_resource(8998, 254);
        assert!(
            verify_inventory(std::slice::from_ref(&own), std::slice::from_ref(&foreign)).is_err()
        );
        assert!(verify_inventory(std::slice::from_ref(&own), &[own.clone(), own.clone()]).is_err());
        assert!(verify_inventory(&[own], &[]).is_ok());
    }

    #[test]
    fn inventory_ignores_volatile_route_fields_and_rejects_mismatches_or_corrupt_bytes() {
        let base = RouteMessageBuilder::<std::net::Ipv4Addr>::new()
            .destination_prefix(std::net::Ipv4Addr::UNSPECIFIED, 0)
            .output_interface(7)
            .table_id(net::XRAY_ROUTE_TABLE)
            .build();
        let mut live = base.clone();
        live.header.flags.insert(RouteFlags::Linkdown);
        live.attributes.push(RouteAttribute::CacheInfo(
            RouteCacheInfo::parse(&RouteCacheInfoBuffer::new(&[1u8; 32])).unwrap(),
        ));
        let owned = Resource::Route(encode(&base));
        let observed = Resource::Route(encode(&live));
        assert!(verify_inventory(std::slice::from_ref(&owned), &[observed]).is_ok());

        let mut wrong = base;
        wrong.attributes.push(RouteAttribute::Priority(99));
        assert!(
            verify_inventory(
                std::slice::from_ref(&owned),
                &[Resource::Route(encode(&wrong))]
            )
            .is_err()
        );
        assert!(verify_inventory(&[owned], &[Resource::Route(vec![0xff])]).is_err());
        assert!(verify_inventory(&[Resource::Rule(vec![0])], &[Resource::Rule(vec![0])]).is_err());
    }

    #[test]
    fn check_new_marker_requires_dummy_with_empty_or_matching_alias() {
        let mut link = LinkMessage::default();
        link.attributes
            .push(LinkAttribute::LinkInfo(vec![LinkInfo::Kind(
                InfoKind::Dummy,
            )]));
        assert!(check_new_marker(&link, "v2ray-rs:1:s").is_ok());

        link.attributes.push(LinkAttribute::IfAlias(String::new()));
        assert!(check_new_marker(&link, "v2ray-rs:1:s").is_ok());

        link.attributes = vec![
            LinkAttribute::LinkInfo(vec![LinkInfo::Kind(InfoKind::Dummy)]),
            LinkAttribute::IfAlias("v2ray-rs:1:s".into()),
        ];
        assert!(check_new_marker(&link, "v2ray-rs:1:s").is_ok());

        link.attributes = vec![
            LinkAttribute::LinkInfo(vec![LinkInfo::Kind(InfoKind::Dummy)]),
            LinkAttribute::IfAlias("v2ray-rs:2:other".into()),
        ];
        assert!(check_new_marker(&link, "v2ray-rs:1:s").is_err());

        link.attributes = vec![LinkAttribute::LinkInfo(vec![LinkInfo::Kind(
            InfoKind::Bridge,
        )])];
        assert!(check_new_marker(&link, "v2ray-rs:1:s").is_err());
    }

    #[test]
    fn journal_identity_and_epoch_are_required_before_mutation() {
        let dir = private_tempdir();
        let path = dir.path().join("journal.json");
        let mut session = Session {
            backend: "xray".to_string(),
            iface: "tun0".to_string(),
            ownership: Some(Ownership::new().unwrap()),
        };
        let id = session.ownership.as_ref().unwrap().session_id.to_string();
        v2ray_rs_tun_session::write(&path, &session).unwrap();
        assert!(Owner::open(&path, "tun0", &id).is_ok());
        assert!(Owner::open(&path, "tun0", "").is_err());
        assert!(Owner::open(&path, "tun1", &id).is_err());
        session.ownership.as_mut().unwrap().epoch.namespace_inode += 1;
        v2ray_rs_tun_session::write(&path, &session).unwrap();
        assert!(Owner::open(&path, "tun0", &id).is_err());
        session.ownership = None;
        v2ray_rs_tun_session::write(&path, &session).unwrap();
        assert!(Owner::open(&path, "tun0", &id).is_err());
    }

    #[test]
    fn acknowledged_rules_are_compared_with_complete_selectors() {
        let mut first = RuleMessage::default();
        first.attributes.push(RuleAttribute::Priority(8997));
        let mut second = first.clone();
        second.attributes.push(RuleAttribute::Table(254));
        let a = Resource::Rule(encode(&first));
        let b = Resource::Rule(encode(&second));
        assert!(verify_inventory(&[a], &[b]).is_err());
    }

    #[test]
    fn rule_intent_accepts_omitted_zero_mark_only_with_matching_mask() {
        let mut requested = RuleMessage::default();
        requested.attributes = vec![RuleAttribute::FwMark(0), RuleAttribute::FwMask(255)];
        let intent = Resource::Rule(encode(&requested));

        let mut reported = requested;
        reported.attributes = vec![RuleAttribute::FwMask(255)];
        assert!(matches_intent(&intent, &Resource::Rule(encode(&reported))));

        reported.attributes.push(RuleAttribute::FwMark(1));
        assert!(!matches_intent(&intent, &Resource::Rule(encode(&reported))));

        reported.attributes = vec![RuleAttribute::FwMask(127)];
        assert!(!matches_intent(&intent, &Resource::Rule(encode(&reported))));

        reported.attributes.clear();
        assert!(!matches_intent(&intent, &Resource::Rule(encode(&reported))));
    }

    #[test]
    fn marker_without_owned_alias_is_refused_without_journal_writes() {
        let dir = private_tempdir();
        let path = dir.path().join("journal.json");
        let session = Session {
            backend: "xray".to_string(),
            iface: "tun0".to_string(),
            ownership: Some(Ownership::new().unwrap()),
        };
        let id = session.ownership.as_ref().unwrap().session_id.to_string();
        v2ray_rs_tun_session::write(&path, &session).unwrap();
        let original = std::fs::read(&path).unwrap();
        let mut owner = Owner::open(&path, "tun0", &id).unwrap();

        let marker = |alias: Option<&str>| {
            let mut message = LinkMessage::default();
            message.header.index = 7;
            message
                .attributes
                .push(LinkAttribute::LinkInfo(vec![LinkInfo::Kind(
                    InfoKind::Dummy,
                )]));
            if let Some(alias) = alias {
                message
                    .attributes
                    .push(LinkAttribute::IfAlias(alias.to_owned()));
            }
            message
        };

        // Interrupted tagging: the dummy link carries no alias at all.
        assert!(owner.verify_marker(&marker(None)).is_err());
        // A live alias from another session is equally refused.
        assert!(
            owner
                .verify_marker(&marker(Some(&format!(
                    "{ALIAS_PREFIX}{}:00000000-0000-0000-0000-000000000000",
                    owner.owner_uid
                ))))
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), original);
    }

    #[test]
    fn inventory_accepts_a_live_subset_of_owned() {
        let kept = rule_resource(8997, 254);
        let removed = rule_resource(8998, 254);
        let owned = [kept.clone(), removed];
        let live = std::slice::from_ref(&kept);
        assert!(verify_inventory(&owned, live).is_ok());

        let live = [kept.clone(), kept.clone()];
        let owned = std::slice::from_ref(&kept);
        assert!(verify_inventory(owned, &live).is_err());
    }

    #[test]
    fn phase_gates_allow_only_documented_transitions() {
        assert!(check_active_phase(Phase::Applying).is_ok());
        for phase in [
            Phase::Prepared,
            Phase::Reserved,
            Phase::Active,
            Phase::Cleaning,
            Phase::Complete,
        ] {
            assert!(check_active_phase(phase).is_err(), "{phase:?}");
        }
        for phase in [
            Phase::Prepared,
            Phase::Reserved,
            Phase::Applying,
            Phase::Active,
        ] {
            assert!(check_reserve_phase(phase).is_ok(), "{phase:?}");
        }
        assert!(check_reserve_phase(Phase::Cleaning).is_err());
        assert!(check_reserve_phase(Phase::Complete).is_err());
    }

    #[test]
    fn attach_refuses_a_device_older_than_the_reservation() {
        let older = device_created_after_reservation("tun0", 7, Some(9)).unwrap_err();
        assert!(older.contains("existed before"), "{older}");
        assert!(device_created_after_reservation("tun0", 10, Some(9)).is_ok());
    }

    #[test]
    fn attach_requires_a_recorded_reservation_and_a_resumable_phase() {
        assert!(attach_reservation_index(Phase::Prepared, Some(9)).is_err());
        assert!(attach_reservation_index(Phase::Cleaning, Some(9)).is_err());
        assert!(attach_reservation_index(Phase::Complete, Some(9)).is_err());
        for phase in [Phase::Reserved, Phase::Applying, Phase::Active] {
            assert_eq!(attach_reservation_index(phase, Some(9)), Ok(9));
            assert!(attach_reservation_index(phase, None).is_err());
        }
    }

    #[test]
    fn kernel_tun_kind_requires_the_tun_link_info() {
        let mut link = LinkMessage::default();
        link.attributes
            .push(LinkAttribute::LinkInfo(vec![LinkInfo::Kind(
                InfoKind::Dummy,
            )]));
        assert!(!is_kernel_tun_link(&link));

        link.attributes = vec![LinkAttribute::LinkInfo(vec![LinkInfo::Kind(InfoKind::Tun)])];
        assert!(!is_kernel_tun_link(&link));

        link.attributes = vec![LinkAttribute::LinkInfo(vec![
            LinkInfo::Kind(InfoKind::Tun),
            LinkInfo::Data(InfoData::Tun(vec![InfoTun::Other(DefaultNla::new(
                IFLA_TUN_TYPE,
                vec![2],
            ))])),
        ])];
        assert!(!is_kernel_tun_link(&link));

        link.attributes = vec![LinkAttribute::LinkInfo(vec![
            LinkInfo::Kind(InfoKind::Tun),
            LinkInfo::Data(InfoData::Tun(vec![InfoTun::Other(DefaultNla::new(
                IFLA_TUN_TYPE,
                vec![IFF_TUN_TYPE],
            ))])),
        ])];
        assert!(is_kernel_tun_link(&link));
    }

    #[test]
    fn device_identity_error_names_recreated_indexes_and_keeps_other_refusals() {
        let recreated = device_identity_error("tun0", Some(38), 34, true, true).unwrap_err();
        assert!(recreated.contains("recreated"), "{recreated}");
        assert!(recreated.contains("38"), "{recreated}");
        assert!(recreated.contains("34"), "{recreated}");

        assert!(device_identity_error("tun0", Some(34), 34, true, true).is_ok());

        let identity = "TUN device identity changed; refusing to touch networking";
        assert_eq!(
            device_identity_error("tun0", Some(38), 34, false, true).unwrap_err(),
            identity
        );
        assert_eq!(
            device_identity_error("tun0", Some(34), 34, true, false).unwrap_err(),
            identity
        );

        let unrecorded = device_identity_error("tun0", None, 34, true, true).unwrap_err();
        assert!(unrecorded.contains("recorded none"), "{unrecorded}");
    }
}
