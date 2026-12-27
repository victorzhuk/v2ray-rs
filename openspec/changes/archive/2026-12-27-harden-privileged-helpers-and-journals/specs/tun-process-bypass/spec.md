## MODIFIED Requirements

### Requirement: Launch tools outside the tunnel via a setuid wrapper
The setuid `v2ray-rs-run` wrapper SHALL require an absolute executable path or a bare program name resolved strictly against `SAFE_PATH` (rejecting relative paths containing `/`). It SHALL set `PR_SET_DUMPABLE=0`, close inherited FDs `>= 3`, and scrub the environment before calling `getpwnam_r`. It SHALL change its working directory to `/` before `execvp`. It SHALL drop real, effective, and saved UID and GID to `v2ray-rs-bypass` and SHALL pass no elevated privileges. Error output before privilege drop SHALL write directly via `libc::write(2, ...)` without panicking. The target and its descendants SHALL inherit the bypass identity. Wrapper lookup SHALL prefer the executable sibling and otherwise use eligible absolute search directories.

#### Scenario: Wrapper drops privilege then executes
- **WHEN** the wrapper receives an absolute command or bare program name and the privilege drop succeeds
- **THEN** it SHALL execute from `/` under the bypass account (resolving bare names strictly via `SAFE_PATH`)

#### Scenario: Closed or full stderr never panics as root
- **WHEN** `v2ray-rs-run` fails before dropping privileges with FD 2 closed or returning `EPIPE`/`ENOSPC` and `RUST_BACKTRACE=1`
- **THEN** `die()` SHALL invoke `libc::write` ignoring errors and exit immediately via `libc::_exit(1)` without unwinding

#### Scenario: Children inherit the bypass identity
- **WHEN** the target creates a child process
- **THEN** the child SHALL inherit the bypass identity

#### Scenario: Relative command
- **WHEN** `command[0]` is a relative path containing `/` (such as `./tool` or `bin/tool`)
- **THEN** the wrapper SHALL reject it without executing the target

### Requirement: Setuid wrapper verifies identity drop and sanitizes environment
The wrapper SHALL verify all real, effective, and saved IDs and cleared supplementary groups before executing the target. It SHALL scrub the inherited environment via `libc::clearenv()` before NSS lookup and preserve only allowlisted environment variables. The allowlist SHALL include `PATH`, `HOME`, `USER`, `LOGNAME`, `TERM`, `LANG`, valid `LC_*` names, `DISPLAY`, `WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`, and `XAUTHORITY`. Identity-related values SHALL reflect the dropped context and be applied after user lookup.

#### Scenario: Wrapper verifies UID and GID drop
- **WHEN** any required identity check fails
- **THEN** the wrapper SHALL refuse to execute the target

#### Scenario: Untrusted environment variables stripped
- **WHEN** the inherited environment includes unsafe or malformed `envp` entries (missing `=` or empty key)
- **THEN** `libc::clearenv()` SHALL remove them before `getpwnam_r` runs while preserving allowed desktop session variables

### Requirement: Privileged setup provisions bypass user and archive modes stay unprivileged
One-time `pkexec` privilege grant and distribution post-install hooks SHALL ensure the `v2ray-rs-bypass` system user exists when `v2ray-rs-run` is present. Package payloads and release archives SHALL ship `v2ray-rs-run` with mode `0755` and apply `root:v2ray-rs` `4750` only in root install hooks or `pkexec` grant.

#### Scenario: pkexec grant creates missing bypass user
- **WHEN** a user runs "Grant TUN privileges" on a host where `v2ray-rs-run` is present but the `v2ray-rs-bypass` system user does not yet exist
- **THEN** the elevated grant script SHALL create the unprivileged `v2ray-rs-bypass` system account (`nologin` shell, nonexistent home) before verifying installation state

#### Scenario: Arch package payload contains no setuid bit
- **WHEN** `pkg/archlinux/PKGBUILD` or `pkg/archlinux/bin/PKGBUILD` builds a package archive
- **THEN** `/usr/bin/v2ray-rs-run` in the archive payload SHALL have mode `0755`, and `post_install` / `post_upgrade` SHALL set `root:v2ray-rs` and mode `4750` after `groupadd`/`useradd` creates the group and bypass user
