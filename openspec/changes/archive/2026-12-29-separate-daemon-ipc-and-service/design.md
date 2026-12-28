# Design: Separate Daemon IPC Protocol and Service (`v2ray-rsd`)

## Context

See `proposal.md` for motivation. Today `v2ray-rs-core`, `v2ray-rs-process`, and `v2ray-rs-subscription` are already toolkit-free, while `WorkspaceStore`, `GeodataRefreshService`, probe admission (`ProbeResults`), and the connection controller (`desktop/`) live inside `crates/ui`. This change introduces the wire protocol (`crates/protocol`) and authoritative daemon (`crates/daemon`) without breaking `crates/ui` before `migrate-gui-to-daemon-client` lands.

## Goals / Non-Goals

**Goals:**
- Define a small, versioned, auditable UDS protocol in `crates/protocol` reusing `serde` domain models from `v2ray-rs-core` and workspace `tokio`/`serde_json` dependencies.
- Build `v2ray-rsd` (`crates/daemon`) owning authoritative workspace persistence, background schedulers, probes, config generation, session supervision, and TUN/anti-DPI recovery in both `--system` (FHS) and user/profile (XDG) modes.
- Keep system-mode execution unprivileged (`v2ray-rs:v2ray-rs`), preserving `v2ray-rs-netctl`, `v2ray-rs-antidpi`, `v2ray-rs-run`, and versioned ownership journals.
- Support idiomatic Linux service readiness (`NOTIFY_SOCKET` and `--pid-file`) and safe one-shot XDG-to-system data import (`import-user-data`).

**Non-Goals:**
- Adding the `v2ray-rsctl` CLI binary (owned by `add-daemon-cli-client`).
- Refactoring GPUI/GTK frontends to thin clients (owned by `migrate-gui-to-daemon-client`).
- Shipping systemd/SysV unit files or package scripts (owned by `package-linux-os-services`).

## Decisions

### 1. Wire Transport and Framing (`crates/protocol`)
- **Choice**: Unix domain socket + newline-delimited JSON (NDJSON) with a strict per-frame byte cap (4 MiB for RPC payloads to accommodate large subscription JSON bundles, 64 KiB for log batches) and explicit `hello` handshake carrying `protocol_version: u32` (starting at `1`).
- Reuse serializable core values. Define wire projections for process state and other non-serializable values. Exclude credentials from status, diagnostics, log streams and preview.
- **Alternatives rejected**:
  - *gRPC (`tonic`/`prost`) over UDS*: pulls HTTP/2 server stack (`tonic` server/router) and requires duplicating all `core` serde domain enums into `.proto` schemas.
  - *D-Bus (`zbus`)*: requires `dbus-daemon` (awkward on minimal SysV/headless servers and per-test `--runtime-dir` fixtures) and handles bursty 10K-line log streams poorly.

### 2. Dual-Lane Streaming Over One UDS Connection
- Use independent authenticated streams for logs and control. Bound each subscriber queue. Evict old log lines with exact counts. Disconnect stalled control subscribers and require a fresh snapshot.
- **Rationale**: Preserves the existing `process-lifecycle` invariant that backend log floods never stall state transitions or cleanup errors.

### 3. Peer Authorization (`SO_PEERCRED` + Filesystem Modes)
- **Choice**: Before reading the first line from an accepted `UnixStream`, the daemon calls `stream.peer_cred()` (`SO_PEERCRED`):
  - In **user mode**: socket parent is verified `0700` owned by `geteuid()`; socket mode is `0600`; `cred.uid() == geteuid()`.
  - In **system mode**: socket parent is verified owned by `v2ray-rs` (or `root`) and neither group-writable nor world-writable; socket mode is `0660` group `v2ray-rs`; peer is accepted iff `cred.uid() == 0`, `cred.uid() == geteuid()`, or the peer's primary GID or `/etc/group` supplementary group list includes `v2ray-rs` (resolved via `getgrouplist` / `getpwuid_r` on `spawn_blocking`).
- **Rationale**: Defense-in-depth beyond filesystem permissions, reuses the exact `v2ray-rs` authorization group already enforced by `v2ray-rs-netctl`, `v2ray-rs-antidpi`, and `v2ray-rs-run`.

### 4. Extracting Authoritative `WorkspaceStore` and `GeodataRefreshService`
- **Choice**: Move `WorkspaceStore` and `GeodataRefreshService` (plus pure `desktop/` orchestration helpers that do not depend on tray/GUI widgets, or a dedicated toolkit-free daemon runtime module) into a shared crate boundary (or move `WorkspaceStore` into `v2ray-rs-core` / keep re-export in `crates/ui` during the transition) so `v2ray-rsd` owns the canonical writer without `crates/daemon` depending on `crates/ui`.
- **Rationale**: Avoids code duplication between `v2ray-rsd` and `crates/ui` during Change 1 while keeping `crates/ui` compiling and passing tests until Change 3 removes direct store usage from `crates/ui`.
- **Note on `tokio` features**: Keep `v2ray-rs-core` free of `tokio` if `WorkspaceStore` uses `std::sync::mpsc` + `oneshot` or place the async store wrapper in `crates/daemon` (or a small shared module) so minimal crates like `v2ray-rs-netctl` and `v2ray-rs-tray` never inherit heavy dependencies.

### 5. Dual-Mode Paths (`--system` vs User/Profile)
- **Choice**: Extend `AppPaths` in `v2ray-rs-core` with `AppPaths::for_system(overrides)` mapping:
  - `config_dir`: `/etc/v2ray-rs`
  - `data_dir`: `/var/lib/v2ray-rs/data`
  - `state_dir`: `/var/lib/v2ray-rs/state`
  - `cache_dir`: `/var/cache/v2ray-rs`
  - `runtime_dir`: `/run/v2ray-rs/private` (0700 for locks, backend PID and generated files)
  - System socket at `/run/v2ray-rs/v2ray-rsd.sock` under a 0750 parent. An explicit `--socket` replaces this endpoint. User mode defaults to the profile runtime directory.
- **Rationale**: Preserves `AppPaths` role-separation invariants (`data_dir != state_dir`) while following Linux FHS cleanly. In `--system` mode, `v2ray-rsd` still supports `--*-dir` overrides for containerized/isolated tests without root.

### 6. Readiness Notification (`NOTIFY_SOCKET`) and SysV PID File
- **Choice**: Implement a ~30-line pure-stdlib Unix datagram sender in `crates/daemon/src/readiness.rs` that reads `NOTIFY_SOCKET` (handling both filesystem paths and `@` abstract sockets) and sends `READY=1` / `STOPPING=1` / `STATUS=...`. Optionally write/remove `--pid-file` atomically (`0644` or `0640`) after socket bind.
- **Rationale**: Zero external `libsystemd` C dependency (keeps static/musl-friendly options open and avoids build-time `libsystemd-dev` requirement).

### 7. Non-Destructive `import-user-data`
- **Choice**: `v2ray-rsd import-user-data --source-config <dir> --source-data <dir> --source-state <dir>` copies `settings.toml`, `subscriptions.json`, `subscriptions/*`, `custom_nodes.json`, `routing_rules.json`, `presets/*`, and `latency_snapshot.json` into the system FHS paths. Use `O_NOFOLLOW`, atomic writes, `0700`/`0600` modes, and service ownership when running as root. Refuse non-empty destinations unless `--force` is passed.
- **Locking**: Hold the source's existing instance lock read-only and refuse import if it is missing, unsafe, or held by another process. Use `--source-runtime <dir>` when the source uses a non-default runtime directory. Never create or modify source files. Hold the target instance lock throughout import. Root may acquire the verified service-owned target lock without changing its ownership.
- **Source fallback paths**: Allow the app's existing XDG fallbacks at exactly `<source-data>/state` and `<source-data>/runtime`. These remain read-only and the import copies only recognized files. Reject all other overlaps, including any overlap with target directories.

## Risks / Trade-offs

- Keep data and state in sibling directories. Reject overlapping overrides before any writes.
- **Risk**: Peer group lookup (`getgrouplist`) could miss newly-enrolled groups or block the async accept loop → **Mitigation**: perform `getgrouplist` in `tokio::task::spawn_blocking` with fresh NSS lookup per connection; cache nothing across connections so group membership changes apply cleanly.
- Under the instance lock, verify socket ownership and failed liveness before stale removal. Preserve live, foreign and non-socket entries even with custom endpoints.

Stage import files in their destination filesystems. Verify backups before forced replacement. Keep a durable recovery record until every file commits. Block startup during import or incomplete recovery. Restore only unchanged import outputs after failure. Stop for operator review on concurrent edits.
