# linux-os-services Specification

## Purpose

Defines idiomatic Linux service definitions (systemd system and user units, `sysusers.d`, `tmpfiles.d`, and SysV LSB init script) for running `v2ray-rsd` safely and disabled by default on installation.

## Requirements

### Requirement: Systemd system unit runs v2ray-rsd unprivileged with notify readiness
The repository SHALL ship a systemd system unit (`v2ray-rsd.service`) configured with `Type=notify`, `User=v2ray-rs`, `Group=v2ray-rs`, `ExecStart=/usr/bin/v2ray-rsd --system`, `Restart=on-failure`, and filesystem/namespace hardening that preserves file-capability execution on `v2ray-rs-netctl`, `v2ray-rs-antidpi`, and `setcap` backends. The unit SHALL NOT set `NoNewPrivileges=yes`.

#### Scenario: Systemd unit preserves file capabilities while running non-root
- **WHEN** `v2ray-rsd.service` (system unit) is inspected or validated with `systemd-analyze verify`
- **THEN** it SHALL declare `Type=notify`, `User=v2ray-rs`, `Group=v2ray-rs`, and `ExecStart=/usr/bin/v2ray-rsd --system`
- **AND** it SHALL omit `NoNewPrivileges=yes` so `setcap` helpers and backends retain their file capabilities on `execve`

#### Scenario: Installed system service can execute helpers
- **WHEN** the packaged unit runs in an isolated systemd environment
- **THEN** the service SHALL report `NoNewPrivs: 0` and complete a verified helper operation as the service user
- **AND** group clients SHALL reach the socket without access to the private runtime directory

### Requirement: Systemd user unit supports per-user XDG daemon sessions
The repository SHALL ship a systemd user unit (`v2ray-rsd.service` under `/usr/lib/systemd/user/`) configured with `Type=notify`, `ExecStart=/usr/bin/v2ray-rsd`, and `Restart=on-failure` so desktop or lingering users can manage their XDG daemon session through `systemctl --user`.

#### Scenario: User unit starts XDG daemon without --system
- **WHEN** the systemd user unit `v2ray-rsd.service` is inspected
- **THEN** it SHALL invoke `/usr/bin/v2ray-rsd` without `--system` and declare `Type=notify`

### Requirement: Declarative system identity and FHS directory provisioning
The repository SHALL ship `sysusers.d/v2ray-rs.conf` defining the `v2ray-rs` service user and group plus `v2ray-rs-bypass`. `tmpfiles.d/v2ray-rs.conf` SHALL provision the socket parent, private runtime, configuration, data, state and cache directories.

#### Scenario: System directories enforce strict ownership and modes
- **WHEN** `sysusers.d/v2ray-rs.conf` and `tmpfiles.d/v2ray-rs.conf` are inspected
- **THEN** `/run/v2ray-rs/private` SHALL be provisioned as `0700 v2ray-rs v2ray-rs`
- **AND** `/run/v2ray-rs` SHALL allow group traversal (`0750 v2ray-rs v2ray-rs`) for socket access
- **AND** `/var/lib/v2ray-rs` SHALL be `0755 root root`
- **AND** `/etc/v2ray-rs`, `/var/lib/v2ray-rs/data`, `/var/lib/v2ray-rs/state`, and `/var/cache/v2ray-rs` SHALL be `0700` owned by `v2ray-rs:v2ray-rs`

### Requirement: SysV LSB init script manages v2ray-rsd without systemd
The repository SHALL ship a POSIX SysV LSB init script (`v2ray-rsd` targeting `/etc/init.d/v2ray-rsd`) supporting `start`, `stop`, `restart`, and `status`. `start` SHALL launch `v2ray-rsd --system --pid-file` as `v2ray-rs:v2ray-rs` and verify PID liveness and UDS readiness within a bounded deadline. `stop` SHALL send `SIGTERM` and wait for graceful teardown.

#### Scenario: SysV init script passes lint and readiness lifecycle checks
- **WHEN** the SysV init script is checked with `shellcheck` and exercised in a non-systemd test harness against overridden paths
- **THEN** `start` SHALL wait until the UDS socket is ready, `status` SHALL return `0` while running and `3` when stopped, and `stop` SHALL terminate the daemon cleanly and remove the PID file

#### Scenario: Stale service files
- **WHEN** the socket cannot complete a status handshake or the PID belongs to another process
- **THEN** the script SHALL NOT report readiness or signal the unrelated process

### Requirement: System services install disabled by default
Packages and installers SHALL install `v2ray-rsd` service definitions disabled by default without enabling or starting the system service automatically on install or upgrade. Post-install guidance SHALL document how to opt into system mode, enroll users in `v2ray-rs`, and run `v2ray-rsd import-user-data` to migrate existing XDG profiles.

#### Scenario: Upgrade preserves operator choice
- **WHEN** an administrator previously enabled the system service
- **THEN** upgrade SHALL preserve enablement, service identity and data without an implicit migration

#### Scenario: Existing desktop user upgrades without losing XDG profile
- **WHEN** a user with existing `~/.config/v2ray-rs` data and no enabled system service upgrades the package
- **THEN** the system service SHALL remain disabled, `/run/v2ray-rs/v2ray-rsd.sock` SHALL NOT be created automatically, and launching `v2ray-rs` SHALL continue using the user's existing XDG profile via user-mode `v2ray-rsd`
