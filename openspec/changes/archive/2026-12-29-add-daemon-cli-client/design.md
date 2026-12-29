# Design: Headless Daemon CLI Client (`v2ray-rsctl`)

## Context

See `proposal.md` for motivation. `separate-daemon-ipc-and-service` introduces `v2ray-rs-protocol` and `v2ray-rsd`. This change adds `crates/cli` (`v2ray-rsctl`) as a standalone, lightweight binary so headless Linux servers and shell scripts can control and inspect `v2ray-rsd` without linking any GUI stack.

## Goals / Non-Goals

**Goals:**
- Provide a clean `clap`-based CLI covering operational lifecycle, live log streaming, node/subscription/geodata management, probing, redacted config preview, TUN recovery, and settings export/import.
- Guarantee zero GUI, display, or direct process/subscription crate dependencies in `v2ray-rsctl`.
- Support reliable automation via `--json` stdout formatting and stable exit codes.

**Non-Goals:**
- Fine-grained per-field CLI CRUD subcommands for routing rules, DNS servers/rules/hosts, TUN exclusions, or anti-DPI strategy chains (deferred to a follow-up change; headless servers can use `settings export|import` meanwhile).
- Auto-spawning `v2ray-rsd` from CLI commands (unlike GUI auto-spawn, CLI reports unreachable daemon cleanly so scripts never leak unexpected background daemons).
- Renaming or altering `/usr/bin/v2ray-rs` (kept as the GUI binary).

## Decisions

### 1. Separate Binary (`v2ray-rsctl`) Over Combined GUI+CLI Binary
- **Choice**: Dedicated crate `crates/cli` producing `v2ray-rsctl`, depending among workspace crates only on `v2ray-rs-core` and `v2ray-rs-protocol`.
- **Rationale**: Keeps headless server deployments free of `libxcb`, `libxkbcommon`, `libfontconfig`, `libdbus`, GPUI, and GTK; preserves existing `/usr/bin/v2ray-rs` packaging and smoke-test contracts; matches Linux daemon conventions (`systemctl`, `networkctl`, `v2ray-rs-netctl`).
- **Alternatives rejected**:
  - *Subcommands on `v2ray-rs`*: forces GUI dynamic libraries onto headless CLI users or requires dual packaged builds of `v2ray-rs`.
  - *CLI dispatcher exec'ing `v2ray-rs-gui`*: breaks existing `/usr/bin/v2ray-rs` direct GUI binary assumptions in `.deb`, PKGBUILD, AppImage, and smoke scripts.

### 2. Async Client Wrapper in `crates/protocol`
- **Choice**: Place the reusable UDS client transport (`DaemonClient` with handshake, typed RPC calls, and event/log stream subscription) inside `crates/protocol` so `crates/cli` and later `crates/ui` share one client implementation.
- **Rationale**: Eliminates duplicated framing, timeout, reconnect, and error-mapping logic between `v2ray-rsctl` and `v2ray-rs`.

### 3. Output and Exit Code Contract
- **Choice**: Global flags (`--socket`, `--profile`, `--config-dir`, `--data-dir`, `--cache-dir`, `--runtime-dir`, `--state-dir`, `--json`) parsed before subcommands. In `--json` mode, unary commands print one JSON document to stdout and streaming commands (`logs --follow`) print one JSON object per line (NDJSON). Errors always write to stderr.
- **Exit codes**: `0` success, `1` runtime/operation error, `2` CLI usage or validation error, `3` daemon unreachable / socket not found, `4` peer unauthorized or protocol version mismatch.

### 4. Node Addressing Ergonomics
- **Choice**: Commands taking a node (`connect --node`, `node enable|disable|rm|ping|real-delay`) accept either a node UUID, a `<subscription-name>/<node-name>` selector, or a unique node name, failing with exit code `2` and listing candidates when ambiguous.

### 5. Daemon-side RPCs for CLI-only operations

The daemon fetches subscriptions and parses proxy URIs. The CLI stays independent of `v2ray-rs-subscription`.

- `subscription_refresh` takes one subscription ID. It commits the reconciled subscription once and returns the revision, node count, and added, removed, and unchanged counts.
- `subscription_add` and `manual_node_import` return the committed revision and item ID. The CLI uses the ID instead of comparing snapshots, so another client's add does not change the reported item.
- `daemon_status` includes the latest session health verdict and optional detail in `session.health`. The field is absent from older daemon responses and null before the first verdict.
- `recover_pending` checks the expected recovery kind and the operator release decision under the daemon's mutation lock. The daemon uses the journal's target for TUN recovery and retains existing authorization for both recovery methods.

### 6. Unix peer trust and local files

The shared client checks the kernel peer UID against the daemon's hello and the expected runtime's trust policy before issuing RPCs. The CLI reads regular files only and bounds settings imports and log tails. Settings exports replace the destination atomically with an owner-only file.

## Risks / Trade-offs

- **Risk**: `settings import` could overwrite concurrent edits made in GUI → **Mitigation**: `settings import` submits the baseline captured before validation. Only explicit `--force` permits replacing stale settings. Validation remains mandatory.
- **Risk**: Long-running probe/refresh RPCs (`sub refresh`, `node real-delay`, `geodata update`) might appear hung or exceed short RPC timeouts → **Mitigation**: use per-operation bounded timeouts matching backend/fetch limits (e.g., 65s for subscription refresh, 30s for Real Delay) and honor `SIGINT`/`SIGTERM` cancellation cleanly.
