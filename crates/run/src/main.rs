use std::ffi::{CStr, CString, OsString};
#[cfg(test)]
use std::os::unix::ffi::OsStrExt;
use std::os::unix::ffi::OsStringExt;

use libc::{c_char, gid_t, uid_t};

const BYPASS_USER: &str = "v2ray-rs-bypass";

/// Only session variables a desktop application needs. Everything else is
/// dropped, including loader, interpreter, and module-injection hooks.
const ALLOWED_ENV: &[&str] = &[
    "TERM",
    "LANG",
    "DISPLAY",
    "WAYLAND_DISPLAY",
    "XDG_RUNTIME_DIR",
    "DBUS_SESSION_BUS_ADDRESS",
    "XAUTHORITY",
];

const LC_CATEGORIES: [&str; 13] = [
    "ALL",
    "CTYPE",
    "NUMERIC",
    "TIME",
    "COLLATE",
    "MONETARY",
    "MESSAGES",
    "PAPER",
    "NAME",
    "ADDRESS",
    "TELEPHONE",
    "MEASUREMENT",
    "IDENTIFICATION",
];

const SAFE_PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";

struct BypassUser {
    uid: uid_t,
    gid: gid_t,
    home: Option<String>,
}

fn main() {
    if let Err(e) = disable_dumpable() {
        die(e);
    }
    if let Err(e) = close_inherited_fds() {
        die(e);
    }
    if let Err(e) = scrub_env_with_clearenv() {
        die(e);
    }
    let argv = match read_argv() {
        Ok(v) => v,
        Err(e) => die(e),
    };
    let command = match command_argv(&argv) {
        Ok(c) => c,
        Err(e) => die(e),
    };
    let user = match resolve_bypass_user() {
        Ok(v) => v,
        Err(e) => die(e),
    };
    if let Err(e) = drop_privileges(user.uid, user.gid) {
        die(e);
    }
    if let Err(e) = apply_identity_env(&user) {
        die(e);
    }
    exec_command(&command);
}

fn disable_dumpable() -> Result<(), &'static str> {
    // SAFETY: PR_SET_DUMPABLE takes a scalar flag and touches no memory.
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0, 0, 0, 0) } != 0 {
        return Err("prctl PR_SET_DUMPABLE failed");
    }
    Ok(())
}

fn read_argv() -> Result<Vec<CString>, &'static str> {
    std::env::args_os()
        .map(|s| CString::new(s.into_vec()).map_err(|_| "argv contains invalid byte"))
        .collect()
}

fn command_argv(argv: &[CString]) -> Result<Vec<CString>, &'static str> {
    if argv.len() < 2 {
        return Err("usage: v2ray-rs-run <command> [args...]");
    }
    let program = argv[1].as_bytes();
    if program.is_empty() {
        return Err("usage: v2ray-rs-run <command> [args...]");
    }
    if program.contains(&b'/') && !program.starts_with(b"/") {
        return Err("command must be an absolute path or a bare program name");
    }
    Ok(argv[1..].to_vec())
}

const MAX_LOOKUP_BUFFER: usize = 1024 * 1024;

fn resolve_bypass_user() -> Result<BypassUser, &'static str> {
    resolve_user(BYPASS_USER)
}

fn next_lookup_size(capacity: usize) -> Option<usize> {
    let next = capacity.saturating_mul(2).min(MAX_LOOKUP_BUFFER);
    (next > capacity).then_some(next)
}

fn validate_bypass_ids(uid: uid_t, gid: gid_t) -> Result<(), &'static str> {
    if uid == 0 || gid == 0 {
        return Err("bypass user must not resolve to root");
    }
    if uid == uid_t::MAX || gid == gid_t::MAX {
        return Err("bypass user must not resolve to invalid id");
    }
    Ok(())
}

fn resolve_user(name: &str) -> Result<BypassUser, &'static str> {
    let name = CString::new(name).map_err(|_| "invalid user name")?;
    let mut record = std::mem::MaybeUninit::<libc::passwd>::uninit();
    let mut buffer = Vec::<c_char>::new();
    let mut size = 1024;
    let pw = loop {
        buffer
            .try_reserve_exact(size)
            .map_err(|_| "user lookup failed")?;
        let mut result = std::ptr::null_mut();
        // SAFETY: name is NUL-terminated. The record and string storage are
        // private to this call, and libc can write up to capacity bytes.
        let rc = unsafe {
            libc::getpwnam_r(
                name.as_ptr(),
                record.as_mut_ptr(),
                buffer.as_mut_ptr(),
                buffer.capacity(),
                &mut result,
            )
        };
        if rc == libc::ERANGE {
            size = next_lookup_size(buffer.capacity()).ok_or("user lookup failed")?;
            continue;
        }
        if rc != 0 {
            return Err("user lookup failed");
        }
        if result.is_null() {
            return Err("user not found");
        }
        // SAFETY: success with a non-null result initializes the record.
        break unsafe { record.assume_init() };
    };
    let (uid, gid) = (pw.pw_uid, pw.pw_gid);
    validate_bypass_ids(uid, gid)?;
    let home = if pw.pw_dir.is_null() {
        None
    } else {
        // SAFETY: pw_dir points to a NUL-terminated string in the live buffer.
        let dir = unsafe { CStr::from_ptr(pw.pw_dir) };
        (!dir.is_empty()).then(|| dir.to_string_lossy().into_owned())
    };
    Ok(BypassUser { uid, gid, home })
}

fn drop_privileges(uid: uid_t, gid: gid_t) -> Result<(), &'static str> {
    unsafe {
        if libc::setgroups(0, std::ptr::null()) != 0 {
            return Err("setgroups failed");
        }
        if libc::setresgid(gid, gid, gid) != 0 {
            return Err("setresgid failed");
        }
        if libc::setresuid(uid, uid, uid) != 0 {
            return Err("setresuid failed");
        }

        let (mut ruid, mut euid, mut suid) = (0, 0, 0);
        if libc::getresuid(&mut ruid, &mut euid, &mut suid) != 0 {
            return Err("getresuid failed");
        }
        if ruid != uid || euid != uid || suid != uid {
            return Err("uid drop verification failed");
        }

        let (mut rgid, mut egid, mut sgid) = (0, 0, 0);
        if libc::getresgid(&mut rgid, &mut egid, &mut sgid) != 0 {
            return Err("getresgid failed");
        }
        if rgid != gid || egid != gid || sgid != gid {
            return Err("gid drop verification failed");
        }

        if libc::getgroups(0, std::ptr::null_mut()) != 0 {
            return Err("supplementary groups were not cleared");
        }
    }
    Ok(())
}

unsafe extern "C" {
    static environ: *const *const c_char;
}

fn parse_env_entry(entry: &[u8]) -> Option<(OsString, OsString)> {
    let pos = entry.iter().position(|&b| b == b'=')?;
    if pos == 0 {
        return None;
    }
    Some((
        OsString::from_vec(entry[..pos].to_vec()),
        OsString::from_vec(entry[pos + 1..].to_vec()),
    ))
}

unsafe fn collect_environ(mut ptr: *const *const c_char) -> Vec<(OsString, OsString)> {
    let mut entries = Vec::new();
    if ptr.is_null() {
        return entries;
    }
    loop {
        // SAFETY: caller passes a NULL-terminated argv-style environ array.
        let item = unsafe { *ptr };
        if item.is_null() {
            break;
        }
        // SAFETY: each non-null environ entry is NUL-terminated.
        let bytes = unsafe { CStr::from_ptr(item) }.to_bytes();
        if let Some(pair) = parse_env_entry(bytes) {
            entries.push(pair);
        }
        // SAFETY: advancing within the NULL-terminated array.
        ptr = unsafe { ptr.add(1) };
    }
    entries
}

fn filter_session_env(input: &[(OsString, OsString)]) -> Vec<(OsString, OsString)> {
    input
        .iter()
        .filter(|(k, _)| {
            // Only a UTF-8 key can match the allowlist; any other key is
            // dropped and its value bytes are never inspected.
            let name = k.to_str();
            k != "PATH"
                && k != "HOME"
                && k != "USER"
                && k != "LOGNAME"
                && name.is_some_and(|name| {
                    ALLOWED_ENV.contains(&name)
                        || name
                            .strip_prefix("LC_")
                            .is_some_and(|suffix| LC_CATEGORIES.contains(&suffix))
                })
        })
        .cloned()
        .collect()
}

fn identity_env(user: &BypassUser) -> Vec<(OsString, OsString)> {
    let mut out = Vec::with_capacity(4);
    out.push((OsString::from("PATH"), OsString::from(SAFE_PATH)));
    if let Some(home) = &user.home {
        out.push((OsString::from("HOME"), OsString::from(home)));
    }
    out.push((OsString::from("USER"), OsString::from(BYPASS_USER)));
    out.push((OsString::from("LOGNAME"), OsString::from(BYPASS_USER)));
    out
}

#[cfg(test)]
fn sanitize_env(input: &[(OsString, OsString)], user: &BypassUser) -> Vec<(OsString, OsString)> {
    let mut out = filter_session_env(input);
    out.extend(identity_env(user));
    out
}

fn set_env_var(key: &OsString, value: &OsString) -> Result<(), &'static str> {
    let k = CString::new(key.clone().into_vec()).map_err(|_| "invalid env key")?;
    let v = CString::new(value.clone().into_vec()).map_err(|_| "invalid env value")?;
    // SAFETY: k and v are NUL-terminated; program is single-threaded here.
    if unsafe { libc::setenv(k.as_ptr(), v.as_ptr(), 1) } != 0 {
        return Err("setenv failed");
    }
    Ok(())
}

fn scrub_env_with_clearenv() -> Result<(), &'static str> {
    // SAFETY: single-threaded startup before any helper threads exist.
    let raw = unsafe { collect_environ(environ) };
    let kept = filter_session_env(&raw);
    // SAFETY: clearenv clears the process environment atomically in-process.
    if unsafe { libc::clearenv() } != 0 {
        return Err("clearenv failed");
    }
    for (k, v) in &kept {
        set_env_var(k, v)?;
    }
    Ok(())
}

fn apply_identity_env(user: &BypassUser) -> Result<(), &'static str> {
    for (k, v) in &identity_env(user) {
        set_env_var(k, v)?;
    }
    Ok(())
}

fn close_inherited_fds() -> Result<(), &'static str> {
    let rc = unsafe {
        libc::syscall(
            libc::SYS_close_range,
            3 as libc::c_uint,
            libc::c_uint::MAX,
            0 as libc::c_uint,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    close_fds_via_procfs()
}

fn close_fds_via_procfs() -> Result<(), &'static str> {
    unsafe {
        let dir = libc::opendir(c"/proc/self/fd".as_ptr());
        if dir.is_null() {
            return Err("cannot close inherited descriptors");
        }
        let dir_fd = libc::dirfd(dir);
        let mut to_close = Vec::new();
        loop {
            *libc::__errno_location() = 0;
            let entry = libc::readdir(dir);
            if entry.is_null() {
                if *libc::__errno_location() != 0 {
                    libc::closedir(dir);
                    return Err("cannot enumerate inherited descriptors");
                }
                break;
            }
            let name = CStr::from_ptr((*entry).d_name.as_ptr());
            if let Ok(text) = name.to_str()
                && let Ok(fd) = text.parse::<libc::c_int>()
                && fd >= 3
                && fd != dir_fd
            {
                to_close.push(fd);
            }
        }
        libc::closedir(dir);
        for fd in to_close {
            libc::close(fd);
        }
        Ok(())
    }
}

fn exec_command(command: &[CString]) -> ! {
    let mut argv: Vec<*const c_char> = command.iter().map(|s| s.as_ptr()).collect();
    argv.push(std::ptr::null());
    unsafe {
        if libc::chdir(c"/".as_ptr()) != 0 {
            die("chdir / failed");
        }
        libc::execvp(argv[0], argv.as_ptr());
    }
    die("execvp failed");
}

fn write_stderr_best_effort(mut bytes: &[u8]) {
    while !bytes.is_empty() {
        // SAFETY: bytes points to readable memory for bytes.len() bytes.
        let rc = unsafe {
            libc::write(
                libc::STDERR_FILENO,
                bytes.as_ptr().cast::<libc::c_void>(),
                bytes.len(),
            )
        };
        if rc > 0 {
            bytes = &bytes[rc as usize..];
            continue;
        }
        if rc == -1 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINTR) {
            continue;
        }
        break;
    }
}

fn die(msg: &str) -> ! {
    write_stderr_best_effort(b"v2ray-rs-run: ");
    write_stderr_best_effort(msg.as_bytes());
    write_stderr_best_effort(b"\n");
    unsafe {
        libc::_exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::CString;

    fn cstrs(items: &[&str]) -> Vec<CString> {
        items.iter().map(|s| CString::new(*s).unwrap()).collect()
    }

    fn names(vec: &[CString]) -> Vec<&str> {
        vec.iter().map(|c| c.as_c_str().to_str().unwrap()).collect()
    }

    #[test]
    fn command_argv_drops_program_name_and_preserves_order() {
        let argv = cstrs(&["v2ray-rs-run", "curl", "ifconfig.me", "--silent"]);
        let command = command_argv(&argv).unwrap();
        assert_eq!(names(&command), &["curl", "ifconfig.me", "--silent"]);
    }

    #[test]
    fn command_argv_rejects_missing_command() {
        let argv = cstrs(&["v2ray-rs-run"]);
        assert!(command_argv(&argv).is_err());
    }

    #[test]
    fn command_argv_rejects_empty() {
        assert!(command_argv(&[]).is_err());
    }

    #[test]
    fn sanitize_env_keeps_only_session_variables() {
        let user = BypassUser {
            uid: 12345,
            gid: 12345,
            home: Some("/nonexistent".to_owned()),
        };
        let input: Vec<(OsString, OsString)> = [
            ("PYTHONPATH", "/evil"),
            ("LD_AUDIT", "/evil.so"),
            ("LD_PRELOAD", "/evil.so"),
            ("GIO_EXTRA_MODULES", "/evil"),
            ("GTK_MODULES", "evil"),
            ("GCONV_PATH", "/evil"),
            ("BASH_ENV", "/evil.sh"),
            ("HOSTALIASES", "/evil"),
            ("PATH", "/attacker/old"),
            ("HOME", "/home/attacker"),
            ("USER", "attacker"),
            ("LOGNAME", "attacker"),
            ("DISPLAY", ":0"),
            ("WAYLAND_DISPLAY", "wayland-0"),
            ("XDG_RUNTIME_DIR", "/run/user/1000"),
            ("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ("XAUTHORITY", "/run/user/1000/.Xauthority"),
            ("LANG", "en_US.UTF-8"),
            ("LC_ALL", "C.UTF-8"),
            ("TERM", "xterm-256color"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();

        let out = sanitize_env(&input, &user);
        let keys: Vec<&str> = out.iter().map(|(k, _)| k.to_str().unwrap()).collect();

        for stripped in [
            "PYTHONPATH",
            "LD_AUDIT",
            "LD_PRELOAD",
            "GIO_EXTRA_MODULES",
            "GTK_MODULES",
            "GCONV_PATH",
            "BASH_ENV",
            "HOSTALIASES",
        ] {
            assert!(!keys.contains(&stripped), "{stripped} should be stripped");
        }
        for kept in [
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
            "DBUS_SESSION_BUS_ADDRESS",
            "XAUTHORITY",
            "LANG",
            "LC_ALL",
            "TERM",
        ] {
            assert!(keys.contains(&kept), "{kept} should be preserved");
        }

        let value = |key: &str| {
            out.iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.to_str().unwrap())
                .unwrap()
        };
        assert_eq!(value("PATH"), SAFE_PATH);
        assert_eq!(value("HOME"), "/nonexistent");
        assert_eq!(value("USER"), BYPASS_USER);
        assert_eq!(value("LOGNAME"), BYPASS_USER);
        assert_eq!(
            out.iter().filter(|(k, _)| k == "PATH").count(),
            1,
            "exactly one PATH entry"
        );
    }

    #[test]
    fn sanitize_env_drops_non_utf8_keys_without_inspecting_values() {
        let user = BypassUser {
            uid: 12345,
            gid: 12345,
            home: None,
        };
        let input = vec![
            (
                OsString::from_vec(vec![b'B', 0xff]),
                OsString::from_vec(vec![0x80]),
            ),
            (
                OsString::from("LC_CTYPE"),
                OsString::from_vec(vec![b'x', 0xfe]),
            ),
        ];

        let out = sanitize_env(&input, &user);

        for (k, _) in &out {
            assert!(
                !k.as_bytes().contains(&0xff),
                "non-UTF-8 key must be dropped"
            );
        }
        let lc = out
            .iter()
            .find(|(k, _)| k.as_bytes() == b"LC_CTYPE")
            .expect("LC_CTYPE must be preserved");
        assert_eq!(lc.1.as_bytes(), b"x\xfe");
    }

    #[test]
    fn resolve_user_rejects_root() {
        assert!(matches!(
            resolve_user("root"),
            Err("bypass user must not resolve to root")
        ));
    }

    #[test]
    fn validate_bypass_ids_rejects_zero_gid() {
        assert!(matches!(
            validate_bypass_ids(1000, 0),
            Err("bypass user must not resolve to root")
        ));
    }

    #[test]
    fn validate_bypass_ids_rejects_max_sentinels() {
        for (uid, gid) in [(uid_t::MAX, 1000), (1000, gid_t::MAX)] {
            assert!(matches!(
                validate_bypass_ids(uid, gid),
                Err("bypass user must not resolve to invalid id")
            ));
        }
    }

    #[test]
    fn resolve_user_accepts_valid_account() {
        let user = resolve_user("nobody").expect("nobody account should resolve");
        assert_ne!(user.uid, 0);
        assert_ne!(user.gid, 0);
        assert_ne!(user.uid, uid_t::MAX);
        assert_ne!(user.gid, gid_t::MAX);
    }

    #[test]
    fn lookup_buffer_growth_is_capped_at_one_mib() {
        assert_eq!(MAX_LOOKUP_BUFFER, 1024 * 1024);
        assert_eq!(next_lookup_size(1024), Some(2048));
        assert_eq!(next_lookup_size(512 * 1024), Some(MAX_LOOKUP_BUFFER));
        assert_eq!(next_lookup_size(MAX_LOOKUP_BUFFER), None);
        assert_eq!(next_lookup_size(usize::MAX), None);
    }

    #[test]
    fn resolve_user_rejects_missing_user() {
        assert!(resolve_user("v2ray-rs-bypass-definitely-missing").is_err());
    }

    #[test]
    fn drop_privileges_fails_when_not_root() {
        // When running as an unprivileged user, setgroups(0) returns EPERM,
        // so the drop aborts before any exec path can be reached.
        if unsafe { libc::getuid() } == 0 {
            return;
        }
        assert!(drop_privileges(12345, 12345).is_err());
    }

    #[test]
    fn read_argv_rejects_interior_nul() {
        // Simulate an argv entry containing an interior NUL byte.
        let bad = std::ffi::OsString::from_vec(vec![0x2f, 0x00, 0x2f]);
        let result: Result<Vec<CString>, &'static str> = std::iter::once(bad)
            .map(|s| CString::new(s.into_vec()).map_err(|_| "argv contains invalid byte"))
            .collect();
        assert!(result.is_err());
    }

    #[test]
    fn close_inherited_fds_closes_non_cloexec_descriptors() {
        let dev_null = CString::new("/dev/null").unwrap();
        let fd = unsafe { libc::open(dev_null.as_ptr(), libc::O_RDONLY) };
        assert!(fd >= 3, "expected fd >= 3, got {fd}");
        unsafe {
            assert_eq!(libc::fcntl(fd, libc::F_SETFD, 0), 0);
        }

        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            close_inherited_fds().unwrap();
            let still_open = unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1;
            unsafe { libc::_exit(if still_open { 2 } else { 0 }) };
        }

        let mut status = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
        unsafe { libc::close(fd) };
        assert_eq!(waited, pid);
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
    }

    #[test]
    fn close_fds_via_procfs_closes_non_cloexec_descriptors() {
        let dev_null = CString::new("/dev/null").unwrap();
        let fd = unsafe { libc::open(dev_null.as_ptr(), libc::O_RDONLY) };
        assert!(fd >= 3, "expected fd >= 3, got {fd}");
        unsafe {
            assert_eq!(libc::fcntl(fd, libc::F_SETFD, 0), 0);
        }

        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            close_fds_via_procfs().unwrap();
            let still_open = unsafe { libc::fcntl(fd, libc::F_GETFD) } != -1;
            unsafe { libc::_exit(if still_open { 2 } else { 0 }) };
        }

        let mut status = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
        unsafe { libc::close(fd) };
        assert_eq!(waited, pid);
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
    }

    #[test]
    fn command_argv_rejects_a_relative_path() {
        for relative in ["./tool", "bin/tool"] {
            let argv = cstrs(&["v2ray-rs-run", relative]);
            assert!(command_argv(&argv).is_err(), "{relative} should be refused");
        }
        for accepted in ["/usr/bin/tool", "curl"] {
            let argv = cstrs(&["v2ray-rs-run", accepted]);
            assert_eq!(names(&command_argv(&argv).unwrap()), &[accepted]);
        }
    }

    #[test]
    fn sanitize_env_drops_unknown_lc_names() {
        let user = BypassUser {
            uid: 12345,
            gid: 12345,
            home: None,
        };
        let input: Vec<(OsString, OsString)> = [
            ("LC_PATH", "/evil"),
            ("LC_", "evil"),
            ("LC_../x", "evil"),
            ("LC_CTYPE", "C.UTF-8"),
        ]
        .into_iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();

        let keys: Vec<String> = sanitize_env(&input, &user)
            .into_iter()
            .filter_map(|(k, _)| k.to_str().map(str::to_owned))
            .collect();

        for dropped in ["LC_PATH", "LC_", "LC_../x"] {
            assert!(
                !keys.iter().any(|k| k == dropped),
                "{dropped} should be dropped"
            );
        }
        assert!(keys.iter().any(|k| k == "LC_CTYPE"));
    }

    #[test]
    fn parse_env_entry_skips_malformed_entries() {
        assert_eq!(parse_env_entry(b"MALFORMED_NO_EQUALS"), None);
        assert_eq!(parse_env_entry(b"=value"), None);
        assert_eq!(
            parse_env_entry(b"LANG=C.UTF-8"),
            Some((OsString::from("LANG"), OsString::from("C.UTF-8")))
        );
        assert_eq!(
            parse_env_entry(b"LC_CTYPE=x\xfe"),
            Some((
                OsString::from("LC_CTYPE"),
                OsString::from_vec(vec![b'x', 0xfe])
            ))
        );
    }

    #[test]
    fn scrub_env_handles_malformed_environ_in_child() {
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            unsafe extern "C" {
                static mut environ: *const *const c_char;
            }
            let fake: [*const c_char; 5] = [
                c"MALFORMED_NO_EQUALS".as_ptr(),
                c"=value".as_ptr(),
                c"LD_PRELOAD=/evil.so".as_ptr(),
                c"LANG=C.UTF-8".as_ptr(),
                std::ptr::null(),
            ];
            unsafe {
                environ = fake.as_ptr();
            }
            if scrub_env_with_clearenv().is_err() {
                unsafe { libc::_exit(2) };
            }
            let ok_lang = std::env::var_os("LANG").is_some_and(|v| v == "C.UTF-8");
            let no_preload = std::env::var_os("LD_PRELOAD").is_none();
            let no_path = std::env::var_os("PATH").is_none();
            unsafe {
                libc::_exit(if ok_lang && no_preload && no_path {
                    0
                } else {
                    3
                })
            };
        }
        let mut status = 0;
        let waited = unsafe { libc::waitpid(pid, &mut status, 0) };
        assert_eq!(waited, pid);
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 0);
    }

    #[test]
    fn die_exits_one_with_closed_or_epipe_stderr_and_backtrace() {
        // Case 1: closed stderr with RUST_BACKTRACE=1.
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            unsafe {
                libc::setenv(c"RUST_BACKTRACE".as_ptr(), c"1".as_ptr(), 1);
                libc::close(libc::STDERR_FILENO);
            }
            die("boom");
        }
        let mut status = 0;
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 1);

        // Case 2: broken pipe on stderr with SIGPIPE ignored.
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let pid = unsafe { libc::fork() };
        assert!(pid >= 0, "fork failed");
        if pid == 0 {
            unsafe {
                libc::signal(libc::SIGPIPE, libc::SIG_IGN);
                libc::setenv(c"RUST_BACKTRACE".as_ptr(), c"1".as_ptr(), 1);
                libc::close(fds[0]);
                libc::dup2(fds[1], libc::STDERR_FILENO);
                libc::close(fds[1]);
            }
            die("boom");
        }
        unsafe {
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
        let mut status = 0;
        assert_eq!(unsafe { libc::waitpid(pid, &mut status, 0) }, pid);
        assert!(libc::WIFEXITED(status) && libc::WEXITSTATUS(status) == 1);
    }
}
