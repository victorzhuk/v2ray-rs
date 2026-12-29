# Add the headless daemon CLI

## Why

Once `v2ray-rsd` owns the data plane and authoritative workspace state over a Unix domain socket, operators on headless Linux servers, SSH sessions, and scripted desktop workflows need a native, GUI-library-free command-line client to inspect and control the daemon without installing X11, Wayland, fontconfig, GPUI, or GTK libraries.

## What Changes

- Add `crates/cli` (`v2ray-rs-cli`, binary `v2ray-rsctl`) depending among workspace crates only on `v2ray-rs-core` and `v2ray-rs-protocol`, linking zero GUI, display, or process-supervision libraries.
- Implement deterministic daemon socket discovery (`--socket` / `V2RAY_RS_SOCKET`, system socket `/run/v2ray-rs/v2ray-rsd.sock` skipped when non-production `--profile` or directory overrides are supplied, falling back to `<runtime_dir>/v2ray-rsd.sock`) with clear diagnostics when unreachable or unauthorized.
- Implement operational and headless management subcommands covering daily server and desktop workflows: `connect`, `disconnect`, `status`, `logs` (`--follow`, `--tail`), `daemon status|stop`, `node list|add|rm|enable|disable|ping|real-delay`, `sub list|add|refresh|rm`, `geodata status|update`, `tun recover`, `config preview`, and `settings export|import`.
- Provide consistent `--json` machine-readable output and documented non-zero exit codes across all commands (deferring fine-grained per-field CLI subcommands for routing, DNS, TUN, and anti-DPI rules to a later change).

## Capabilities

### New Capabilities

- `daemon-cli`: Headless `v2ray-rsctl` command-line client communicating with `v2ray-rsd` over UDS for lifecycle control, log streaming, node/subscription/geodata management, probing, recovery, config preview, and settings import/export.

### Modified Capabilities

- `workspace-architecture`: Extend the workspace dependency DAG with `v2ray-rs-cli` (`v2ray-rsctl`) depending strictly on `v2ray-rs-core` and `v2ray-rs-protocol` with zero GUI, `process`, `subscription`, or `tray` dependencies.
- `daemon-ipc-protocol`: Add explicit subscription refresh, proxy URI import, and optional session health in daemon status.

## Impact

- Depends on `separate-daemon-ipc-and-service` (`v2ray-rs-protocol` and `v2ray-rsd`).
- New workspace crate: `crates/cli` (`v2ray-rs-cli`, binary `v2ray-rsctl`), included by the existing workspace glob.
- Adds headless CLI end-to-end tests exercising `v2ray-rsctl` against an isolated `v2ray-rsd` instance.
