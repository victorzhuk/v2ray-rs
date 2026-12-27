## Purpose

Let selected process traffic bypass the xray TUN tunnel via a dedicated unprivileged user and setuid wrapper.

## Requirements

### Requirement: Dedicated bypass user and per-UID policy rule
The system SHALL provide an unprivileged `v2ray-rs-bypass` account. The app SHALL pass its UID when present. Before opening netlink, the route helper SHALL verify any supplied UID against that account. It SHALL route that UID to the main table before the unmarked-to-main rule for each applicable family and remove the bypass rule on down or recovery. An absent account without a supplied UID SHALL NOT block connection.

#### Scenario: Bypass rule installed on xray TUN up
- **WHEN** Xray TUN starts with the bypass account UID
- **THEN** the helper SHALL install the rule for IPv4 and for IPv6 when an IPv6 tunnel address is configured

#### Scenario: Incorrect bypass UID
- **WHEN** the helper receives a UID that is not the dedicated account
- **THEN** it SHALL reject the request before opening netlink

#### Scenario: Bypass user absent
- **WHEN** the dedicated account is absent and no bypass UID was supplied
- **THEN** TUN startup SHALL proceed without a bypass rule

#### Scenario: Bypass rule removed on down and recover
- **WHEN** the helper tears down owned Xray TUN routing
- **THEN** it SHALL remove the owned per-UID rule with the other owned rules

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

### Requirement: Run-with-bypass UI action
The TUN preferences page SHALL offer an action to launch a user-supplied command
through the `v2ray-rs-run` wrapper. The action SHALL be available for the xray
backend, where per-process bypass requires the wrapper, and SHALL be disabled when
the wrapper binary is not present. For sing-box the action is unnecessary because
sing-box excludes processes by name natively.

#### Scenario: Launch a command outside the tunnel (xray)
- **WHEN** the active backend is xray, TUN is connected, and the user enters a command in the Run-with-bypass action
- **THEN** the system SHALL launch the command through `v2ray-rs-run` so its traffic bypasses the tunnel

#### Scenario: Action disabled without the wrapper
- **WHEN** the `v2ray-rs-run` binary cannot be located
- **THEN** the Run-with-bypass action SHALL be insensitive with a note rather than failing on use

### Requirement: Scope of xray per-process bypass
Per-process bypass on xray SHALL apply only to tools launched through the
`v2ray-rs-run` wrapper. The system SHALL NOT move already-running processes
between cgroups, SHALL NOT require `cap_sys_admin`, and SHALL NOT add a `/proc`
reconciler for xray. Exclusion of already-running tools by name SHALL remain a
sing-box capability.

#### Scenario: Already-running xray tool is not auto-bypassed
- **WHEN** a tool is already running under the user's normal UID (started from a terminal or a systemd unit) while xray TUN is active
- **THEN** its traffic SHALL continue through the tunnel, and the documented way to bypass it on xray SHALL be to relaunch it via Run-with-bypass or to use the sing-box backend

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

### Requirement: Setuid wrapper closes inherited file descriptors before execution
Before `execvp`, the wrapper SHALL close inherited descriptors greater than two using `close_range` or its procfs fallback. If neither method succeeds, it SHALL abort without executing the target.

#### Scenario: Open caller descriptor >= 3 is closed across wrapper execution
- **WHEN** the caller supplies an open descriptor greater than two
- **THEN** the target SHALL inherit no such caller descriptor

#### Scenario: Both closure methods fail
- **WHEN** neither `close_range` nor the procfs fallback can close inherited descriptors
- **THEN** the wrapper SHALL report failure without executing the target
