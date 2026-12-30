# Design: Migrate GUI (`v2ray-rs`) to Thin Daemon Client

## Context

See `proposal.md` for motivation. After `separate-daemon-ipc-and-service` lands, `v2ray-rsd` provides the authoritative workspace store, schedulers, probes, and session supervisor over UDS. Today `crates/ui` wires both GPUI (`gpui_app/live.rs`) and GTK4 (`app/mod.rs`) through `desktop::Desktop`, `desktop::runner::ServiceRunner`, `WorkspaceStore`, `GeodataRefreshService`, and `process::session::spawn`. This change replaces the local engine inside `crates/ui` with a shared UDS daemon client adapter so both GPUI and GTK4 become thin clients with zero dual-mode fallback complexity.

## Goals / Non-Goals

**Goals:**
- Remove `v2ray-rs-process` and `v2ray-rs-subscription` from `crates/ui`'s runtime dependency graph, replacing them with `v2ray-rs-protocol`.
- Keep both GPUI (default) and GTK4 (optional source build) working with full feature parity through the shared `desktop/` client adapter.
- Auto-spawn user-mode `v2ray-rsd` on socket miss for out-of-box AppImage, `~/.local` tarball, and `--profile` launches.
- Decouple GUI exit (`Quit` / window close without tray / `SIGTERM` to GUI) from active tunnel teardown so tunnels persist across GUI restarts and compositor crashes.

**Non-Goals:**
- Changing the GUI binary name (`/usr/bin/v2ray-rs`) or desktop entry.
- Shipping systemd/SysV unit files or package scripts (owned by `package-linux-os-services`).
- Removing UI-preference fields (`appearance`, `language`, `minimize_to_tray`, `notifications_enabled`) from `settings.toml` (they remain serialized in `AppSettings` for backward/rollback compatibility).

## Decisions

### 1. Shared Daemon Client Adapter Behind `crates/ui/src/desktop/`
- **Choice**: Replace `ServiceRunner`'s direct `process::session::spawn`, `WorkspaceStore` disk writer, `GeodataRefreshService`, and `subscription` calls with a `DaemonBridge` built on `v2ray_rs_protocol::DaemonClient`. `Desktop` becomes a pure client-side projection & draft coordinator holding the latest daemon snapshot, local editor drafts (`SettingsBaseline` / `RoutingDraft`), local `LogDelivery` ring (fed by the daemon's bounded lossy log stream), and tray/notification triggers.
- **Rationale**: Both `gpui_app/live.rs` and `app/mod.rs` already consume `Desktop` and `ServiceRunner`; swapping the backing layer keeps both frontends in lockstep and preserves headless controller tests (now driven by a mock or real in-test `DaemonClient`).
- **Compatibility**: Require IPC version 2 on both sides of the handshake. Version 1 lacks the desktop mutation and session contracts. Upgrade the daemon, CLI and GUI together.

### 1.1. Desktop mutations
- **Choice**: The daemon parses replacement URIs without changing node identity, stores pasted subscription bundles in its workspace, checks the rendered revision before reordering, clears persisted probe samples and restores the running session's configuration on Discard.
- **Rationale**: Both renderers retain their editing controls without local writes. Import paths and permissions belong to the daemon, which may use a different profile or account.

### 2. User-Mode Auto-Spawn Strategy
- **Choice**: When `v2ray-rs` connects using socket discovery:
  1. If `--socket` / `V2RAY_RS_SOCKET` was explicitly specified, connect directly and never auto-spawn.
  2. If the resolved target is `/run/v2ray-rs/v2ray-rsd.sock`: connect directly; on `EACCES`/`Unauthorized`, show group-membership remediation and never fall back to spawning a hidden user daemon.
  3. If the resolved target is the user/profile socket (`<runtime_dir>/v2ray-rsd.sock`) and connection fails with `ENOENT` or `ECONNREFUSED`:
     - For default production profile without directory overrides, check if `systemctl --user is-enabled` / unit `v2ray-rsd.service` exists and try `systemctl --user start v2ray-rsd.service`.
     - Otherwise (AppImage, `~/.local`, non-systemd, `--profile dev|test|custom`, directory overrides), resolve sibling `v2ray-rsd` next to `/proc/self/exe`, spawn detached (`setsid`, null stdio, forwarding `--profile` and `--*-dir` overrides), and poll/connect to `<runtime_dir>/v2ray-rsd.sock` with a bounded deadline (e.g., 5s).
- **Rationale**: Preserves zero-friction launch for AppImage, tarball, and dev-profile users while ensuring system-service authorization failures never silently split state across two daemons.

### 3. Separate UI Lock vs Daemon Runtime Lock
- **Choice**: `v2ray-rsd` owns `runtime_dir/v2ray-rs.lock` (the authoritative single-instance lock for backend/workspace ownership). `v2ray-rs` GUI acquires a separate `runtime_dir/v2ray-rs-ui.lock` paired with existing `org.freedesktop.Application` D-Bus window activation.
- **Rationale**: Prevents the GUI and its own user daemon from contending on the same `flock` file while preserving single-window focus handoff on second GUI launch.

### 4. Privilege Grant (`pkexec`) Under Thin GUI
- **Choice**: Preferences sends `PrivilegeGrant` only to a user-mode daemon when capabilities are missing. The daemon runs `pkexec` outside the mutation lock. The GUI refreshes `probe_privileges` after elevation. A system daemon refuses the grant. The GUI shows package guidance and exact admin commands instead.
- **Rationale**: System daemon runs as `v2ray-rs:v2ray-rs`, not the desktop user, so `ReloginRequired` for the desktop user applies to socket access (`v2ray-rs` group), while backend/helper provisioning follows package/admin guidance.

### 5. `--reset-instance` Handling
- Offline reset requires the existing confirmation and exclusive profile locks for the entire operation. Refuse an active daemon even if its socket is missing. Never reset system storage through the GUI.

## Risks / Trade-offs

- **Risk**: Users accustomed to "Quit GUI = disconnect VPN" might not realize the tunnel stays alive after closing/quitting the GUI → **Mitigation**: Keep an obvious **Disconnect** button in main window and tray, reflect active state clearly in tray tooltip and Quit confirmation/label when connected (or clear status text in tray menu: "Disconnect" vs "Quit GUI (keep tunnel)").
- **Risk**: `frontend_roundtrip.rs` and `gpui_app`/`app` tests assume direct in-process `WorkspaceStore` → **Mitigation**: Update integration tests to spin up an isolated `v2ray-rsd` (or protocol server fixture) per test directory so tests prove the real IPC path across GPUI and GTK4.
- **Risk**: Auto-spawned `v2ray-rsd` fails immediately (e.g. bad config or binary missing) → **Mitigation**: bounded readiness loop checks spawned child exit status immediately (avoiding 5s hang) and reports the exit status and executable path in GUI error banner.
