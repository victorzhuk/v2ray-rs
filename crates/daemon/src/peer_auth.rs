use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr;

use tokio::net::UnixStream;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeerCreds {
    pub pid: u32,
    pub uid: u32,
    pub gid: u32,
}

pub fn credentials_of_fd(fd: libc::c_int) -> io::Result<PeerCreds> {
    let mut cred = libc::ucred {
        pid: 0,
        uid: 0,
        gid: 0,
    };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    let rc = unsafe {
        libc::getsockopt(
            fd,
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut _ as *mut libc::c_void,
            &mut len,
        )
    };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    if len as usize != std::mem::size_of::<libc::ucred>() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "short SO_PEERCRED payload",
        ));
    }
    Ok(PeerCreds {
        pid: cred.pid as u32,
        uid: cred.uid,
        gid: cred.gid,
    })
}

pub async fn peer_creds(stream: &UnixStream) -> io::Result<PeerCreds> {
    let dup = unsafe { libc::fcntl(stream.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
    if dup < 0 {
        return Err(io::Error::last_os_error());
    }
    let fd = unsafe { OwnedFd::from_raw_fd(dup) };
    tokio::task::spawn_blocking(move || credentials_of_fd(fd.as_raw_fd()))
        .await
        .map_err(|err| io::Error::other(err.to_string()))?
}

pub trait PeerAuthorizer: Send + Sync {
    fn authorize(&self, creds: &PeerCreds) -> Result<(), String>;
    fn socket_mode(&self) -> u32;
    fn socket_gid(&self) -> Option<u32> {
        None
    }
}

pub struct UserAuthorizer {
    uid: u32,
}

impl UserAuthorizer {
    pub fn current() -> Self {
        Self {
            uid: unsafe { libc::geteuid() },
        }
    }
}

impl PeerAuthorizer for UserAuthorizer {
    fn authorize(&self, creds: &PeerCreds) -> Result<(), String> {
        if creds.uid == self.uid {
            Ok(())
        } else {
            Err(format!(
                "peer uid {} is not the socket owner uid {}",
                creds.uid, self.uid
            ))
        }
    }

    fn socket_mode(&self) -> u32 {
        0o600
    }
}

pub struct SystemAuthorizer {
    service_uid: u32,
    group_gid: Option<u32>,
}

impl SystemAuthorizer {
    pub fn for_service(service_uid: u32) -> Self {
        let group_name = std::env::var("V2RAY_RS_PEER_GROUP")
            .ok()
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "v2ray-rs".to_string());
        Self::with_group_name(service_uid, &group_name)
    }

    pub fn with_group_name(service_uid: u32, group_name: &str) -> Self {
        Self {
            service_uid,
            group_gid: lookup_group_gid(group_name),
        }
    }
}

impl PeerAuthorizer for SystemAuthorizer {
    fn authorize(&self, creds: &PeerCreds) -> Result<(), String> {
        if creds.uid == 0 || creds.uid == self.service_uid {
            return Ok(());
        }
        let Some(target_gid) = self.group_gid else {
            return Err("v2ray-rs group does not exist".to_string());
        };
        if creds.gid == target_gid {
            return Ok(());
        }
        match supplementary_groups(creds.uid) {
            Some(groups) if groups.contains(&target_gid) => Ok(()),
            Some(_) => Err(format!(
                "peer uid {} is not a member of the v2ray-rs group",
                creds.uid
            )),
            None => Err(format!(
                "cannot resolve supplementary groups for peer uid {}",
                creds.uid
            )),
        }
    }

    fn socket_mode(&self) -> u32 {
        if self.group_gid.is_some() {
            0o660
        } else {
            0o600
        }
    }

    fn socket_gid(&self) -> Option<u32> {
        self.group_gid
    }
}

pub fn lookup_group_gid(name: &str) -> Option<u32> {
    let c_name = std::ffi::CString::new(name).ok()?;
    let mut buf = vec![0u8; 16384];
    let mut group = unsafe { std::mem::zeroed::<libc::group>() };
    let mut result: *mut libc::group = ptr::null_mut();
    let rc = unsafe {
        libc::getgrnam_r(
            c_name.as_ptr(),
            &mut group,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return None;
    }
    Some(unsafe { (*result).gr_gid })
}

fn supplementary_groups(uid: u32) -> Option<Vec<u32>> {
    let mut pwd = unsafe { std::mem::zeroed::<libc::passwd>() };
    let mut buf = vec![0u8; 16384];
    let mut result: *mut libc::passwd = ptr::null_mut();
    let rc = unsafe {
        libc::getpwuid_r(
            uid,
            &mut pwd,
            buf.as_mut_ptr() as *mut libc::c_char,
            buf.len(),
            &mut result,
        )
    };
    if rc != 0 || result.is_null() {
        return None;
    }
    let name = unsafe { CStr::from_ptr((*result).pw_name) };
    let mut ngroups: libc::c_int = 64;
    let mut groups = vec![0 as libc::gid_t; ngroups as usize];
    let rc = unsafe {
        libc::getgrouplist(
            name.as_ptr(),
            (*result).pw_gid,
            groups.as_mut_ptr(),
            &mut ngroups,
        )
    };
    if rc == -1 {
        if ngroups <= 0 || ngroups > 65536 {
            return None;
        }
        groups.resize(ngroups as usize, 0);
        let rc = unsafe {
            libc::getgrouplist(
                name.as_ptr(),
                (*result).pw_gid,
                groups.as_mut_ptr(),
                &mut ngroups,
            )
        };
        if rc == -1 {
            return None;
        }
    }
    groups.truncate(ngroups.max(0) as usize);
    Some(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_authorizer_accepts_only_matching_uid() {
        let auth = UserAuthorizer { uid: 1000 };
        let ok = PeerCreds {
            pid: 1,
            uid: 1000,
            gid: 1000,
        };
        let bad = PeerCreds {
            pid: 1,
            uid: 1001,
            gid: 1000,
        };
        assert!(auth.authorize(&ok).is_ok());
        assert!(auth.authorize(&bad).is_err());
        assert_eq!(auth.socket_mode(), 0o600);
    }

    #[test]
    fn system_authorizer_allows_root_service_and_group_member() {
        let auth = SystemAuthorizer {
            service_uid: 4242,
            group_gid: Some(9000),
        };
        let member = PeerCreds {
            pid: 1,
            uid: 1234,
            gid: 9000,
        };
        let outsider = PeerCreds {
            pid: 1,
            uid: 1234,
            gid: 1234,
        };
        assert!(
            auth.authorize(&PeerCreds {
                pid: 1,
                uid: 0,
                gid: 0
            })
            .is_ok()
        );
        assert!(
            auth.authorize(&PeerCreds {
                pid: 1,
                uid: 4242,
                gid: 4242
            })
            .is_ok()
        );
        assert!(auth.authorize(&member).is_ok());
        assert!(auth.authorize(&outsider).is_err());
        assert_eq!(auth.socket_mode(), 0o660);
        assert_eq!(auth.socket_gid(), Some(9000));
        assert_eq!(auth.group_gid, Some(9000));
    }

    #[test]
    fn system_authorizer_uses_owner_only_mode_without_group() {
        let auth = SystemAuthorizer {
            service_uid: 4242,
            group_gid: None,
        };
        assert_eq!(auth.socket_mode(), 0o600);
        assert_eq!(auth.socket_gid(), None);
        assert!(
            auth.authorize(&PeerCreds {
                pid: 1,
                uid: 4242,
                gid: 4242,
            })
            .is_ok()
        );
        assert!(
            auth.authorize(&PeerCreds {
                pid: 1,
                uid: 1234,
                gid: 9000,
            })
            .is_err()
        );
    }

    #[test]
    fn missing_group_lookup_returns_none() {
        assert_eq!(lookup_group_gid("v2ray-rs-missing-group-for-test"), None);
    }

    #[test]
    fn fd_credentials_report_current_process() {
        let (left, _right) = std::os::unix::net::UnixStream::pair().unwrap();
        let creds = credentials_of_fd(left.as_raw_fd()).unwrap();
        assert_eq!(creds.pid, std::process::id());
        assert_eq!(creds.uid, unsafe { libc::geteuid() });
    }
}
