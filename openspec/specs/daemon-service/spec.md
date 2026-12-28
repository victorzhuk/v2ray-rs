# daemon-service Specification

## Purpose

Defines the headless authoritative `v2ray-rsd` daemon covering dual-mode FHS/XDG storage, workspace persistence, background refresh and probes, session/TUN/anti-DPI supervision, OS service readiness, and XDG-to-system data import.

## Requirements

### Requirement: Dual-mode daemon storage and runtime paths
User mode SHALL use existing profile paths and `<runtime_dir>/v2ray-rsd.sock`. System mode SHALL separate private runtime files from the group-accessible socket. Explicit directory overrides SHALL preserve disjoint storage roles. An explicit `--socket` SHALL select the listener independently of those directories.

#### Scenario: System mode resolves FHS layout
- **WHEN** `v2ray-rsd --system` starts without directory overrides
- **THEN** it SHALL resolve config under `/etc/v2ray-rs`, data in `/var/lib/v2ray-rs/data`, state in `/var/lib/v2ray-rs/state`, private runtime files in `/run/v2ray-rs/private` (0700), cache under `/var/cache/v2ray-rs`, and bind `/run/v2ray-rs/v2ray-rsd.sock`

#### Scenario: User mode resolves isolated profile paths
- **WHEN** `v2ray-rsd --profile test` starts with overridden directories
- **THEN** it SHALL bind `<runtime_dir>/v2ray-rsd.sock` and read/write exclusively inside the profile's isolated directories

### Requirement: Unprivileged system execution preserving privileged helper boundaries
In system mode, `v2ray-rsd` SHALL run without requiring UID `0` (targeting dedicated service user `v2ray-rs:v2ray-rs`), SHALL bind its socket with mode `0660` in system mode and `0600` in user mode inside a verified non-symlink parent directory, and SHALL continue delegating privileged TUN routing and anti-DPI operations to `v2ray-rs-netctl` and `v2ray-rs-antidpi` with existing `tun_session.v1.json` and `antidpi.v1.json` ownership journals.

#### Scenario: System daemon binds group-restricted socket safely
- **WHEN** `v2ray-rsd --system` binds its UDS in `/run/v2ray-rs`
- **THEN** it SHALL reject a symlinked socket path, remove only a verified stale socket after acquiring `InstanceLock`, and set socket permissions to `0660`

#### Scenario: System daemon executes existing TUN and anti-DPI helpers
- **WHEN** `v2ray-rsd` running as `v2ray-rs:v2ray-rs` starts an xray TUN or anti-DPI session
- **THEN** it SHALL invoke `v2ray-rs-netctl` and `v2ray-rs-antidpi` through `v2ray-rs-process` and maintain `tun_session.v1.json` and `antidpi.v1.json` without requiring UID `0`

### Requirement: Authoritative workspace, schedulers, probes, and session supervision
`v2ray-rsd` SHALL hold the exclusive `InstanceLock` for its runtime directory, own the single serialized `WorkspaceStore`, run subscription auto-refresh and `GeodataRefreshService`, coordinate bounded probe jobs (`MAX_PROBE_JOBS = 32` for TCP ping, Real Delay, Observatory, and Geo availability), run startup TUN/anti-DPI recovery before accepting connects, and supervise `process::session` lifecycle including bounded reconnect retries.

#### Scenario: Concurrent CLI and GUI mutations serialize without data loss
- **WHEN** two connected clients submit concurrent subscription or preference updates
- **THEN** `v2ray-rsd` SHALL serialize writes through `WorkspaceStore`, reject stale preference baselines with conflict snapshots, and broadcast committed updates to all subscribers

#### Scenario: Startup recovery gates early connect RPCs
- **WHEN** a client sends a `connect` RPC while startup TUN recovery is still pending or failed
- **THEN** `v2ray-rsd` SHALL refuse the connect and report the active recovery state and operator action

#### Scenario: Headless supervision after client departure
- **WHEN** the last client disconnects from IPC during an active session
- **THEN** `v2ray-rsd` SHALL supervise backend health, crash respawns, and background refreshes independently of client attachment

### Requirement: Service readiness notification and graceful shutdown
`v2ray-rsd` SHALL notify systemd via `NOTIFY_SOCKET` (`READY=1` after acquiring `InstanceLock`, loading workspace state, and binding the listening socket; `STOPPING=1` on shutdown) using pure standard-library Unix datagram I/O, SHALL support an optional `--pid-file` for SysV init managers, and SHALL handle `SIGTERM`, `SIGINT`, and `SIGHUP` by draining pending workspace writes, stopping any active backend with verified TUN/anti-DPI teardown, removing its socket and PID file, and exiting cleanly.

#### Scenario: Systemd readiness fires only after socket bind
- **WHEN** `v2ray-rsd` starts with `NOTIFY_SOCKET` pointing to a test Unix datagram socket
- **THEN** it SHALL emit `READY=1` only after the UDS listener is accepting connections and `STOPPING=1` upon receiving `SIGTERM`

#### Scenario: Graceful SIGTERM drains edits and tears down tunnel
- **WHEN** `v2ray-rsd` receives `SIGTERM` while a backend session is active
- **THEN** it SHALL drain accepted workspace writes, gracefully stop the backend and verify TUN/anti-DPI cleanup, remove its socket and optional PID file, and exit with status `0`

#### Scenario: Shutdown cannot verify cleanup
- **WHEN** teardown fails during a stop RPC or signal
- **THEN** the daemon SHALL retain ownership evidence, report failure and prevent a clean shutdown result
- **AND** the next start SHALL gate connections until recovery succeeds

### Requirement: Explicit non-destructive XDG-to-system data import
`v2ray-rsd import-user-data` SHALL copy recognized profile data into system FHS directories without changing the source. It SHALL reject symlinks and overlapping roots except the exact read-only source fallbacks `<source-data>/state` and `<source-data>/runtime`. It SHALL enforce owner-only `0700` directories and `0600` files, and refuse non-empty targets without `--force`.

#### Scenario: Clean import into empty system directories
- **WHEN** an administrator runs `v2ray-rsd import-user-data --source-config ... --source-data ... --source-state ...` against empty system directories
- **THEN** all user config, subscriptions, blobs, manual nodes, routing rules, presets, and latency snapshot SHALL be copied using atomic per-file replacement with `0700`/`0600` permissions while leaving source files byte-identical

#### Scenario: Existing profile uses XDG source fallbacks
- **WHEN** an administrator imports a stopped profile whose state and instance lock use `<source-data>/state` and `<source-data>/runtime`
- **THEN** import SHALL accept those exact paths, leave their contents unchanged, and copy only recognized persisted data
- **AND** import SHALL reject other nested source paths and all overlaps with the target

#### Scenario: Non-empty system target refused without force
- **WHEN** `v2ray-rsd import-user-data` targets a system directory that already contains `settings.toml` or `subscriptions.json` and `--force` is omitted
- **THEN** the command SHALL fail with a non-zero exit code and leave both source and target files untouched

#### Scenario: Forced import encounters an unsafe source or a running writer
- **WHEN** either workspace is active or a path component is a symlink, even with `--force`
- **THEN** import SHALL fail before replacement and leave both workspaces unchanged

#### Scenario: Import fails after partial replacement
- **WHEN** a write fails or import is interrupted after the first replacement
- **THEN** startup SHALL remain blocked until verified backups restore the prior target or recovery completes
- **AND** recovery SHALL preserve concurrent edits and exclude PID files, locks, instance stamps and ownership journals from import
