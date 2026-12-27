use serde::{Deserialize, Serialize};
use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use uuid::Uuid;
pub const JOURNAL_VERSION: u32 = 1;
pub const SINGBOX_ROUTE_TABLE: u32 = 2022;
pub const RESERVATION_NAME: &str = "v2ray-rs-own";
pub const ALIAS_PREFIX: &str = "v2ray-rs:";
const MAX_JOURNAL_BYTES: u64 = 4 * 1024 * 1024;
const MAX_PID: u32 = i32::MAX as u32;

fn pid_valid(pid: u32) -> bool {
    (2..=MAX_PID).contains(&pid)
}

fn current_pid_namespace() -> io::Result<(u64, u64)> {
    let ns = std::fs::metadata("/proc/self/ns/pid")?;
    Ok((ns.dev(), ns.ino()))
}

fn confirm_pid_dead(pid: u32) -> io::Result<bool> {
    // SAFETY: kill(pid, 0) probes process existence without delivering a signal.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return Err(io::Error::other(
            "process stat is missing while pid is still alive",
        ));
    }
    let err = io::Error::last_os_error();
    if err.raw_os_error() == Some(libc::ESRCH) {
        Ok(false)
    } else {
        Err(err)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session<B> {
    pub backend: B,
    pub iface: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ownership: Option<Ownership>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Epoch {
    pub boot_id: Uuid,
    pub namespace_device: u64,
    pub namespace_inode: u64,
}

impl Epoch {
    pub fn current() -> io::Result<Self> {
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?;
        let ns = std::fs::metadata("/proc/self/ns/net")?;
        Ok(Self {
            boot_id: Uuid::parse_str(boot.trim()).map_err(io::Error::other)?,
            namespace_device: ns.dev(),
            namespace_inode: ns.ino(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub start_time_ticks: u64,
}

impl ProcessIdentity {
    pub fn of(pid: u32) -> io::Result<Self> {
        if !pid_valid(pid) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid process id {pid}"),
            ));
        }
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))?;
        let (_, fields) = stat
            .rsplit_once(") ")
            .ok_or_else(|| io::Error::other("invalid process stat"))?;
        let start_time_ticks = fields
            .split_whitespace()
            .nth(19)
            .ok_or_else(|| io::Error::other("process start time is missing"))?
            .parse()
            .map_err(io::Error::other)?;
        Ok(Self {
            pid,
            start_time_ticks,
        })
    }

    pub fn current() -> io::Result<Self> {
        Self::of(std::process::id())
    }

    pub fn parent() -> io::Result<Self> {
        // SAFETY: `getppid` takes no arguments and always returns the
        // caller's parent PID without touching memory.
        let ppid = unsafe { libc::getppid() };
        if ppid <= 1 {
            return Err(io::Error::other("parent process is unavailable or init"));
        }
        Self::of(ppid as u32)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Prepared,
    Reserved,
    Applying,
    Active,
    Cleaning,
    Complete,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "message", rename_all = "kebab-case")]
pub enum Resource {
    Route(Vec<u8>),
    Rule(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ownership {
    pub version: u32,
    pub session_id: Uuid,
    pub epoch: Epoch,
    pub controller: ProcessIdentity,
    pub phase: Phase,
    pub device_ifindex: Option<u32>,
    pub reservation_ifindex: Option<u32>,
    pub resources: Vec<Resource>,
    pub pending: Option<Resource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_namespace_device: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid_namespace_inode: Option<u64>,
}

impl Ownership {
    pub fn new() -> io::Result<Self> {
        let (pid_namespace_device, pid_namespace_inode) = current_pid_namespace()?;
        Ok(Self {
            version: JOURNAL_VERSION,
            session_id: Uuid::new_v4(),
            epoch: Epoch::current()?,
            controller: ProcessIdentity::current()?,
            phase: Phase::Prepared,
            device_ifindex: None,
            reservation_ifindex: None,
            resources: Vec::new(),
            pending: None,
            pid_namespace_device: Some(pid_namespace_device),
            pid_namespace_inode: Some(pid_namespace_inode),
        })
    }
    pub fn controller_matches(&self) -> io::Result<bool> {
        Ok(self.controller == ProcessIdentity::current()?)
    }

    fn verify_pid_namespace(&self) -> io::Result<()> {
        let (dev, ino) = current_pid_namespace()?;
        if self.pid_namespace_device != Some(dev) || self.pid_namespace_inode != Some(ino) {
            return Err(io::Error::other(
                "TUN journal belongs to another or unknown PID namespace",
            ));
        }
        Ok(())
    }

    /// Whether the recorded controller is still the live process with that PID
    /// and it is not the caller. A dead PID confirmed by ESRCH, a reused PID
    /// with different start ticks, and the calling controller itself return
    /// false. Invalid PIDs, PID namespace mismatches, and ambiguous probe
    /// errors fail closed with `Err`.
    pub fn controller_is_foreign_and_alive(&self, caller: &ProcessIdentity) -> io::Result<bool> {
        self.verify_pid_namespace()?;
        if !pid_valid(self.controller.pid) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid controller process id",
            ));
        }
        match ProcessIdentity::of(self.controller.pid) {
            Ok(live) => Ok(live == self.controller && live != *caller),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                confirm_pid_dead(self.controller.pid)
            }
            Err(error) => Err(error),
        }
    }

    pub fn verify_epoch(&self) -> io::Result<()> {
        if self.version != JOURNAL_VERSION {
            return Err(io::Error::other("unsupported TUN journal version"));
        }
        if self.epoch != Epoch::current()? {
            return Err(io::Error::other(
                "TUN journal belongs to another boot or network namespace",
            ));
        }
        self.verify_pid_namespace()?;
        Ok(())
    }
}

pub fn read<B: serde::de::DeserializeOwned>(path: &Path) -> io::Result<Session<B>> {
    read_with_owner(path).map(|(session, _)| session)
}

/// Reads and validates the journal, returning the owner UID from the same
/// opened inode that supplied the bytes. Callers never need a second path
/// lookup to attribute the journal.
pub fn read_with_owner<B: serde::de::DeserializeOwned>(
    path: &Path,
) -> io::Result<(Session<B>, u32)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    // SAFETY: geteuid has no preconditions and leaves credentials unchanged.
    let caller_uid = unsafe { libc::geteuid() };
    if !metadata.is_file()
        || metadata.uid() != caller_uid
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(io::Error::other(
            "TUN journal must be an owner-only regular file",
        ));
    }
    let owner_uid = metadata.uid();
    let mut bytes = Vec::new();
    file.take(MAX_JOURNAL_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return Err(io::Error::other("TUN journal exceeds size limit"));
    }
    let session = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    Ok((session, owner_uid))
}

fn open_verified_parent(parent: &Path) -> io::Result<File> {
    if parent.as_os_str().is_empty() || !parent.is_absolute() {
        return Err(io::Error::other(
            "TUN journal parent must be a non-empty absolute path",
        ));
    }
    // SAFETY: geteuid has no preconditions and leaves credentials unchanged.
    let caller_euid = unsafe { libc::geteuid() };
    let checked = std::fs::symlink_metadata(parent)?;
    if !checked.is_dir() || checked.uid() != caller_euid || checked.mode() & 0o777 != 0o700 {
        return Err(io::Error::other(
            "TUN journal parent must be an owner-only 0700 directory",
        ));
    }
    let dir = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(parent)?;
    let opened = dir.metadata()?;
    if !opened.is_dir()
        || opened.uid() != caller_euid
        || opened.mode() & 0o777 != 0o700
        || (opened.dev(), opened.ino()) != (checked.dev(), checked.ino())
    {
        return Err(io::Error::other(
            "TUN journal parent changed while it was being opened",
        ));
    }
    Ok(dir)
}

fn create_temp_in_dir(dir_fd: libc::c_int) -> io::Result<(File, CString)> {
    for _ in 0..16 {
        let name = format!(".tun-session-{}.tmp", Uuid::new_v4());
        let name_c = CString::new(name).map_err(io::Error::other)?;
        // SAFETY: dir_fd is an open directory descriptor and name_c is NUL-terminated.
        let fd = unsafe {
            libc::openat(
                dir_fd,
                name_c.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o600,
            )
        };
        if fd >= 0 {
            // SAFETY: openat returned a fresh owned descriptor.
            return Ok((unsafe { File::from_raw_fd(fd) }, name_c));
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "cannot allocate temporary TUN journal file",
    ))
}

pub fn write<B: Serialize>(path: &Path, session: &Session<B>) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| io::Error::other("TUN journal has no parent"))?;
    let file_name = path
        .file_name()
        .ok_or_else(|| io::Error::other("TUN journal has no file name"))?;
    let file_name_c = CString::new(file_name.as_bytes()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "TUN journal file name contains NUL",
        )
    })?;
    let bytes = serde_json::to_vec_pretty(session).map_err(io::Error::other)?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return Err(io::Error::other("TUN journal exceeds size limit"));
    }
    let dir = open_verified_parent(parent)?;
    let dir_fd = dir.as_raw_fd();
    let (mut file, tmp_name_c) = create_temp_in_dir(dir_fd)?;
    let write_res = (|| -> io::Result<()> {
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        drop(file);
        // SAFETY: dir_fd is pinned and tmp_name_c was created in that directory.
        unsafe { libc::unlinkat(dir_fd, tmp_name_c.as_ptr(), 0) };
        return Err(err);
    }
    drop(file);
    // SAFETY: dir_fd is pinned and both names are NUL-terminated relative filenames.
    if unsafe { libc::renameat(dir_fd, tmp_name_c.as_ptr(), dir_fd, file_name_c.as_ptr()) } != 0 {
        let err = io::Error::last_os_error();
        unsafe { libc::unlinkat(dir_fd, tmp_name_c.as_ptr(), 0) };
        return Err(err);
    }
    dir.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    fn private_tempdir() -> tempfile::TempDir {
        tempfile::Builder::new()
            .permissions(std::fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    #[test]
    fn unsafe_journal_files_are_refused_without_modification() {
        let dir = private_tempdir();
        let path = dir.path().join("journal.json");
        let session = Session {
            backend: "xray",
            iface: "tun0".to_owned(),
            ownership: Some(Ownership::new().unwrap()),
        };
        write(&path, &session).unwrap();
        let original = std::fs::read(&path).unwrap();
        let alias = dir.path().join("alias.json");
        symlink(&path, &alias).unwrap();
        assert!(read::<String>(&alias).is_err());
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(read::<String>(&path).is_err());
        assert_eq!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn write_refuses_symlink_permissive_and_relative_parents() {
        let dir = tempfile::tempdir().unwrap();
        let session = Session {
            backend: "xray",
            iface: "tun0".to_owned(),
            ownership: Some(Ownership::new().unwrap()),
        };

        assert!(write(Path::new("relative.json"), &session).is_err());
        assert!(write(Path::new("nested/relative.json"), &session).is_err());

        let target = dir.path().join("real");
        std::fs::create_dir(&target).unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
        let link = dir.path().join("link");
        symlink(&target, &link).unwrap();
        assert!(write(&link.join("journal.json"), &session).is_err());

        let permissive = dir.path().join("permissive");
        std::fs::create_dir(&permissive).unwrap();
        std::fs::set_permissions(&permissive, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(write(&permissive.join("journal.json"), &session).is_err());

        let unreadable = dir.path().join("unreadable");
        std::fs::create_dir(&unreadable).unwrap();
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o300)).unwrap();
        let unreadable_res = write(&unreadable.join("journal.json"), &session);
        std::fs::set_permissions(&unreadable, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(unreadable_res.is_err());

        let private = dir.path().join("private");
        std::fs::create_dir(&private).unwrap();
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ok_path = private.join("journal.json");
        write(&ok_path, &session).unwrap();
        assert_eq!(std::fs::metadata(&ok_path).unwrap().mode() & 0o777, 0o600);
    }

    #[test]
    fn controller_gate_and_pid_validation_fail_closed() {
        let current = ProcessIdentity::current().unwrap();
        let mut ownership = Ownership::new().unwrap();
        ownership.controller = current.clone();
        assert!(!ownership.controller_is_foreign_and_alive(&current).unwrap());

        let foreign_caller = ProcessIdentity {
            pid: 2_000_000_000,
            start_time_ticks: 0,
        };
        assert!(
            ownership
                .controller_is_foreign_and_alive(&foreign_caller)
                .unwrap()
        );

        for invalid_pid in [0, 1, u32::MAX] {
            assert!(ProcessIdentity::of(invalid_pid).is_err());
            ownership.controller = ProcessIdentity {
                pid: invalid_pid,
                start_time_ticks: 0,
            };
            assert!(
                ownership
                    .controller_is_foreign_and_alive(&foreign_caller)
                    .is_err(),
                "invalid pid {invalid_pid} must fail closed"
            );
        }

        ownership.controller = ProcessIdentity {
            pid: current.pid,
            start_time_ticks: current.start_time_ticks + 1,
        };
        assert!(
            !ownership
                .controller_is_foreign_and_alive(&foreign_caller)
                .unwrap()
        );

        ownership.controller = current;
        ownership.pid_namespace_inode = ownership.pid_namespace_inode.map(|i| i.wrapping_add(1));
        assert!(ownership.verify_epoch().is_err());
        assert!(
            ownership
                .controller_is_foreign_and_alive(&foreign_caller)
                .is_err()
        );

        ownership.pid_namespace_device = None;
        ownership.pid_namespace_inode = None;
        assert!(ownership.verify_epoch().is_err());
        assert!(
            ownership
                .controller_is_foreign_and_alive(&foreign_caller)
                .is_err()
        );
    }

    #[test]
    fn interrupted_mutation_intent_survives_reload() {
        let dir = private_tempdir();
        let path = dir.path().join("journal.json");
        let mut session = Session {
            backend: "xray".to_owned(),
            iface: "tun0".to_owned(),
            ownership: Some(Ownership::new().unwrap()),
        };
        let ownership = session.ownership.as_mut().unwrap();
        ownership.phase = Phase::Applying;
        ownership.pending = Some(Resource::Rule(vec![0]));
        write(&path, &session).unwrap();
        assert_eq!(read::<String>(&path).unwrap(), session);
        session.ownership.as_mut().unwrap().version += 1;
        write(&path, &session).unwrap();
        assert!(
            read::<String>(&path)
                .unwrap()
                .ownership
                .unwrap()
                .verify_epoch()
                .is_err()
        );
    }
}
