use std::fs;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::os::unix::net::{SocketAddr, UnixDatagram};
use std::path::{Path, PathBuf};

const NOTIFY_SOCKET_ENV: &str = "NOTIFY_SOCKET";
const ABSTRACT_PREFIX: u8 = b'@';

pub fn notify_ready() -> Result<(), String> {
    notify_env("READY=1")
}

pub fn notify_stopping() -> Result<(), String> {
    notify_env("STOPPING=1")
}

pub fn notify_env(message: &str) -> Result<(), String> {
    let socket = std::env::var_os(NOTIFY_SOCKET_ENV).map(PathBuf::from);
    send_status(socket.as_deref(), message)
}

pub fn send_status(socket: Option<&Path>, message: &str) -> Result<(), String> {
    let Some(socket) = socket else {
        return Ok(());
    };
    let datagram = UnixDatagram::unbound().map_err(|err| format!("NOTIFY_SOCKET: {err}"))?;
    let bytes = socket.as_os_str().as_bytes();
    let sent = match bytes.strip_prefix(&[ABSTRACT_PREFIX]) {
        Some(name) => {
            let address = SocketAddr::from_abstract_name(name).map_err(|err| {
                format!("NOTIFY_SOCKET @{}: {err}", String::from_utf8_lossy(name))
            })?;
            datagram.send_to_addr(message.as_bytes(), &address)
        }
        None => datagram.send_to(message.as_bytes(), socket),
    };
    sent.map(|_| ())
        .map_err(|err| format!("NOTIFY_SOCKET {}: {err}", socket.display()))
}

#[derive(Debug)]
pub struct PidFile {
    path: PathBuf,
    dev: u64,
    ino: u64,
    removed: bool,
}

impl PidFile {
    pub fn remove(&mut self) {
        if self.removed {
            return;
        }
        self.removed = true;
        remove_owned_pid_file(&self.path, self.dev, self.ino);
    }
}

impl Drop for PidFile {
    fn drop(&mut self) {
        self.remove();
    }
}

pub fn write_pid_file(path: &Path, pid: u32) -> Result<PidFile, String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("pid file {} has no parent directory", path.display()))?;
    let name = path
        .file_name()
        .ok_or_else(|| format!("pid file {} has no name", path.display()))?;

    verify_replaceable_pid_target(path)?;

    let mut tmp_name = name.to_os_string();
    tmp_name.push(format!(".tmp.{}", std::process::id()));
    let tmp_path = parent.join(tmp_name);

    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp_path)
        .map_err(|err| format!("write pid file {}: {err}", path.display()))?;

    let meta = match file.metadata() {
        Ok(meta) => meta,
        Err(err) => {
            return Err(format!(
                "inspect temporary pid file {}: {err}",
                tmp_path.display()
            ));
        }
    };
    let dev = meta.dev();
    let ino = meta.ino();

    let mut write = || -> std::io::Result<()> {
        use std::io::Write;
        let content = format!("{pid}\n");
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        Ok(())
    };
    if let Err(err) = write() {
        drop(file);
        remove_matching_file(&tmp_path, dev, ino);
        return Err(format!("write pid file {}: {err}", path.display()));
    }

    drop(file);
    if let Err(err) = verify_replaceable_pid_target(path) {
        remove_matching_file(&tmp_path, dev, ino);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        remove_matching_file(&tmp_path, dev, ino);
        return Err(format!("write pid file {}: {err}", path.display()));
    }
    if let Ok(dir) = fs::File::open(parent) {
        let _ = dir.sync_all();
    }
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.dev() == dev && meta.ino() == ino => {}
        Ok(_) => {
            return Err(format!(
                "pid file {} was replaced while installing",
                path.display()
            ));
        }
        Err(err) => {
            return Err(format!("inspect pid file {}: {err}", path.display()));
        }
    }
    Ok(PidFile {
        path: path.to_path_buf(),
        dev,
        ino,
        removed: false,
    })
}

fn verify_replaceable_pid_target(path: &Path) -> Result<(), String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.file_type().is_file() {
                return Err(format!("pid path {} is not a regular file", path.display()));
            }
            let euid = unsafe { libc::geteuid() };
            if meta.uid() != euid && meta.uid() != 0 {
                return Err(format!(
                    "pid file {} is owned by uid {}, expected {euid} or 0",
                    path.display(),
                    meta.uid()
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!("inspect pid file {}: {err}", path.display())),
    }
}

fn remove_matching_file(path: &Path, dev: u64, ino: u64) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if meta.file_type().is_file()
        && meta.dev() == dev
        && meta.ino() == ino
        && let Err(err) = fs::remove_file(path)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("remove temporary pid file {}: {err}", path.display());
    }
}

fn remove_owned_pid_file(path: &Path, dev: u64, ino: u64) {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return,
        Err(err) => {
            log::warn!("inspect pid file {}: {err}", path.display());
            return;
        }
    };
    let euid = unsafe { libc::geteuid() };
    if !meta.file_type().is_file()
        || meta.dev() != dev
        || meta.ino() != ino
        || (meta.uid() != euid && meta.uid() != 0)
    {
        return;
    }
    if let Err(err) = fs::remove_file(path)
        && err.kind() != std::io::ErrorKind::NotFound
    {
        log::warn!("remove pid file {}: {err}", path.display());
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::*;

    static ABSTRACT_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn bind_abstract(name: &[u8]) -> UnixDatagram {
        let address = SocketAddr::from_abstract_name(name).unwrap();
        UnixDatagram::bind_addr(&address).unwrap()
    }

    #[test]
    fn sends_readiness_datagram() {
        let tmp = tempfile::tempdir().unwrap();
        let socket = tmp.path().join("notify.sock");
        let receiver = UnixDatagram::bind(&socket).unwrap();
        send_status(Some(&socket), "READY=1").unwrap();
        let mut buf = [0u8; 64];
        let n = receiver.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"READY=1");
    }

    #[test]
    fn sends_abstract_readiness_datagram() {
        let sequence = ABSTRACT_COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("v2ray-rsd-notify-test-{}-{sequence}", std::process::id());
        let receiver = bind_abstract(name.as_bytes());
        let socket = PathBuf::from(format!("@{name}"));
        send_status(Some(&socket), "READY=1").unwrap();
        let mut buf = [0u8; 64];
        let n = receiver.recv(&mut buf).unwrap();
        assert_eq!(&buf[..n], b"READY=1");
    }

    #[test]
    fn writes_pid_file_atomically_with_mode_0600() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v2ray-rsd.pid");
        let mut pid_file = write_pid_file(&path, 4242).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "4242\n");
        let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        pid_file.remove();
        assert!(!path.exists());
    }

    #[test]
    fn create_failure_keeps_unowned_temporary_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v2ray-rsd.pid");
        let tmp_path = tmp
            .path()
            .join(format!("v2ray-rsd.pid.tmp.{}", std::process::id()));
        fs::write(&tmp_path, "existing").unwrap();
        assert!(write_pid_file(&path, 4242).is_err());
        assert!(!path.exists());
        assert_eq!(fs::read_to_string(&tmp_path).unwrap(), "existing");
    }

    #[test]
    fn remove_keeps_replaced_pid_file_inode() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("v2ray-rsd.pid");
        let replacement = tmp.path().join("v2ray-rsd.pid.replacement");
        let mut pid_file = write_pid_file(&path, 4242).unwrap();
        // Create replacement while path still holds the original inode so the
        // filesystem cannot recycle the freed inode number across remove+write.
        fs::write(&replacement, "replacement\n").unwrap();
        fs::rename(&replacement, &path).unwrap();
        pid_file.remove();
        assert_eq!(fs::read_to_string(&path).unwrap(), "replacement\n");
    }

    #[test]
    fn refuses_to_replace_symlinked_pid_target() {
        let tmp = tempfile::tempdir().unwrap();
        let victim = tmp.path().join("victim");
        let path = tmp.path().join("v2ray-rsd.pid");
        fs::write(&victim, "keep").unwrap();
        std::os::unix::fs::symlink(&victim, &path).unwrap();
        assert!(write_pid_file(&path, 4242).is_err());
        assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
        assert!(
            fs::symlink_metadata(&path)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }
}
