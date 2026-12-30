# Migrate both desktop frontends to the daemon

## Why

Even after `v2ray-rsd` and `v2ray-rsctl` exist, the desktop GUI (`crates/ui` / `v2ray-rs`) still runs `WorkspaceStore`, `process::session`, background refreshes, and probes in-process. Keeping dual in-process and daemon execution paths risks disk races between GUI and daemon, breaks tunnel persistence when the GUI exits, and duplicates controller logic across GPUI and GTK4. Migrating `crates/ui` to an always-thin RPC client completes the control/data plane separation across both frontends.

## What Changes

- **BREAKING**: Refactor `crates/ui` (`v2ray-rs`) into a pure thin RPC client for `v2ray-rsd` across both GPUI (default) and GTK4 (optional source build), removing direct in-process `WorkspaceStore` disk writes, `process::session` spawning, `GeodataRefreshService`, and `v2ray-rs-subscription` execution from the GUI executable.
- Implement shared socket discovery in `crates/ui` (`--socket` / `V2RAY_RS_SOCKET` -> system socket unless non-production `--profile` or directory override -> user socket) plus automatic user-mode `v2ray-rsd` startup on miss (`systemd --user` when active/installed, otherwise detached sibling `v2ray-rsd` process with bounded socket readiness wait) so AppImage, `~/.local` tarball, and `--profile` dev/test launches continue working out of the box.
- **BREAKING**: Decouple GUI exit from active tunnel teardown: closing without tray retention or quitting the GUI detaches cleanly and leaves `v2ray-rsd` and any active tunnel running; explicit **Disconnect** (window or tray) stops the daemon's active session.
- Move backend `InstanceLock` (`runtime_dir/v2ray-rs.lock`) ownership to `v2ray-rsd` while keeping single-window desktop activation (`org.freedesktop.Application` / UI lock) in `v2ray-rs`, and preserve `settings.toml` compatibility for UI preferences (`appearance`, `language`, `minimize_to_tray`, `notifications_enabled`).
- Keep window chrome, `TrayService`, desktop notifications, theme watching, i18n, onboarding wizard, and conflict-checked Preferences draft reconciliation in `crates/ui`, fed by the daemon's reliable control stream and bounded lossy log tail.

## Capabilities

### New Capabilities

- `gui-daemon-client`: Thin-client daemon connection, user-mode auto-spawn, live event/log synchronization, disconnect/reconnect recovery UI, and detach-on-quit semantics shared by GPUI and GTK4.

### Modified Capabilities

- `workspace-architecture`: Remove `v2ray-rs-process` and `v2ray-rs-subscription` direct runtime dependencies from `v2ray-rs-ui` in favor of `v2ray-rs-protocol`, moving authoritative store and session decision ownership to `v2ray-rsd`.
- `process-lifecycle`: Reassign runtime lock (`v2ray-rs.lock`), `backend.pid`, and signal-triggered backend teardown ownership from the GUI process to `v2ray-rsd`, clarifying that GUI quit detaches without stopping the backend.
- `system-tray`: Update tray quit and minimize-to-tray semantics so quitting the GUI detaches from `v2ray-rsd` while active tunnels persist, and tray Disconnect explicitly stops the daemon session.
- `runtime-profiles`: Define profile-scoped daemon socket placement (`<runtime_dir>/v2ray-rsd.sock`) and system-socket bypass for non-production profiles and directory overrides.

## Impact

- Depends on `separate-daemon-ipc-and-service` and the shared client and acceptance binary from `add-daemon-cli-client`.
- Modifies `crates/ui` (`Cargo.toml`, `src/desktop/`, `src/gpui_app/`, `src/app/`, `src/platform.rs`, `src/cli.rs`) and GUI integration tests (`frontend_roundtrip.rs`, headless desktop controller tests, GTK/GPUI workflow tests).
- Preserves existing `/usr/bin/v2ray-rs` binary name, desktop entry, and GTK4 optional source-build parity.
