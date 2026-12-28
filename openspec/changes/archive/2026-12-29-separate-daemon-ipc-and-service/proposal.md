# Separate the daemon and IPC protocol

## Why

`v2ray-rs` currently couples the control plane, authoritative workspace persistence, background schedulers, probes, and data-plane supervision inside the graphical desktop executable (`crates/ui`). Closing the GUI tears down active tunnels, headless Linux servers cannot run `v2ray-rs` without graphical libraries, and no CLI or OS service can supervise or inspect sessions independently. Separating the daemon and its versioned IPC protocol establishes an authoritative, headless service foundation before adding CLI clients, migrating the GUI, and shipping OS service units.

## What Changes

- Add `crates/protocol` (`v2ray-rs-protocol`) defining the versioned Unix domain socket (UDS) typed JSON wire protocol, handshake, full workspace/lifecycle/probe/recovery RPC surface, dual-lane event streaming (reliable control/advisory/probe lane plus bounded lossy log tail with drop accounting), and client socket discovery rules.
- Add `crates/daemon` (`v2ray-rsd`) as the authoritative headless daemon owning `WorkspaceStore`, subscription auto-refresh, `GeodataRefreshService`, bounded probe execution (TCP ping, Real Delay, Observatory, Geo availability), preflight checks, config generation, `process::session` supervision, and TUN/anti-DPI startup and operator recovery.
- Support dual-mode daemon storage and runtime paths: system service mode (`--system` using FHS `/etc/v2ray-rs`, `/var/lib/v2ray-rs/{data,state}`, `/run/v2ray-rs/private`, `/var/cache/v2ray-rs`, `/run/v2ray-rs/v2ray-rsd.sock`) and user/profile mode (existing XDG paths with `--profile` and `--*-dir` overrides and `<runtime_dir>/v2ray-rsd.sock`).
- Enforce socket-permission and `SO_PEERCRED` peer UID/GID authorization (`0660` `v2ray-rs` group in system mode, `0600` owner-only in user mode), run system mode unprivileged as `v2ray-rs:v2ray-rs` while preserving existing `v2ray-rs-netctl`, `v2ray-rs-antidpi`, and `v2ray-rs-run` helper boundaries, and report daemon readiness via `NOTIFY_SOCKET` (`sd_notify`) and optional PID file.
- Add an explicit, non-destructive `v2ray-rsd import-user-data` migration subcommand to copy an existing user XDG profile into system FHS directories with `v2ray-rs:v2ray-rs` `0700`/`0600` ownership and non-empty target refusal unless `--force` is passed.
- Move the toolkit-free `WorkspaceStore` and `GeodataRefreshService` (or expose them from a shared workspace boundary) so `v2ray-rsd` owns authoritative persistence without pulling GUI dependencies, while keeping existing `crates/ui` compiling cleanly until Change 3 migrates it.

## Capabilities

### New Capabilities

- `daemon-ipc-protocol`: Versioned UDS typed JSON RPC and dual-lane streaming protocol, `SO_PEERCRED` peer authorization contract, and deterministic client socket discovery.
- `daemon-service`: Headless authoritative `v2ray-rsd` daemon supporting dual-mode FHS/XDG paths, session/TUN/anti-DPI supervision, background refresh and probes, OS service readiness (`NOTIFY_SOCKET` and PID file), graceful signal teardown, and explicit XDG-to-system data import.

### Modified Capabilities

- `workspace-architecture`: Extend the workspace dependency DAG with `v2ray-rs-protocol` and `v2ray-rs-daemon` (`v2ray-rsd`), keeping both completely free of GUI/display/GTK/GPUI dependencies while preserving existing helper and crate invariants.

## Impact

- New workspace crates: `crates/protocol` (`v2ray-rs-protocol`) and `crates/daemon` (`v2ray-rs-daemon`, binary `v2ray-rsd`).
- Updated root `Cargo.toml` workspace members/dependencies and shared toolkit-free store/geodata modules extracted from `crates/ui` (keeping `crates/ui` functional until `migrate-gui-to-daemon-client` lands).
- Adds UDS integration tests covering protocol negotiation, peer authorization rejection, workspace write conflict detection, lifecycle/log streaming, TUN recovery, and `import-user-data`.
