# Spec: GUI Daemon Client

## Purpose

Defines thin-client GUI behavior for `v2ray-rs` (GPUI and GTK4), including daemon discovery, user-mode `v2ray-rsd` auto-spawn, live event/log synchronization, disconnect handling, and detach-on-quit semantics.

## Requirements

### Requirement: Always-thin GUI client with no in-process data plane
Both GPUI (default) and GTK4 (optional source build) frontends in `v2ray-rs` SHALL operate exclusively as RPC clients of `v2ray-rsd` through a shared daemon client adapter in `crates/ui`. Neither frontend SHALL execute `ProcessManager`, `WorkspaceStore` disk writes, `GeodataRefreshService`, or direct subscription fetches in-process.

#### Scenario: GPUI and GTK4 share the same daemon-backed workflow state
- **WHEN** GPUI or GTK4 connects to the same running `v2ray-rsd` instance
- **THEN** both frontends SHALL project identical connection state, prerequisites, committed settings, subscriptions, manual nodes, routing rules, and probe results received over IPC

#### Scenario: External CLI mutation reflects immediately in an open GUI
- **WHEN** `v2ray-rsctl connect` or `v2ray-rsctl sub refresh` mutates state while `v2ray-rs` GUI is open
- **THEN** the GUI and tray SHALL update from the daemon's broadcast control stream without restarting or polling disk files

#### Scenario: A client and daemon use different IPC versions
- **WHEN** a version 1 client contacts a version 2 daemon or a version 2 client contacts a version 1 daemon
- **THEN** the handshake SHALL fail before the client can subscribe or mutate the workspace
- **AND** the GUI SHALL NOT start a replacement daemon on a version mismatch

### Requirement: User-mode auto-spawn of v2ray-rsd on socket miss
When discovery targets a user/profile socket and no daemon listens, `v2ray-rs` SHALL auto-start user-mode `v2ray-rsd` (`systemd --user` when installed for default production, else detached sibling `v2ray-rsd` with matching profile/overrides) and wait within a bounded readiness deadline. It SHALL NOT auto-spawn when an explicit `--socket`/`V2RAY_RS_SOCKET` or a system socket fails or denies authorization.

#### Scenario: First GUI launch in user or AppImage mode starts local daemon
- **WHEN** a user launches `v2ray-rs` (or `--profile dev` with overridden directories) and no `v2ray-rsd` is running
- **THEN** `v2ray-rs` SHALL auto-spawn user-mode `v2ray-rsd` with matching profile/override arguments, connect once ready, and render the workspace

#### Scenario: Unauthorized system socket does not silently spawn a conflicting user daemon
- **WHEN** `/run/v2ray-rs/v2ray-rsd.sock` exists and rejects the GUI due to missing `v2ray-rs` group membership
- **THEN** `v2ray-rs` SHALL display the authorization error and remediation steps instead of silently spawning a separate user daemon

### Requirement: GUI exit detaches without stopping active tunnels
Closing without tray retention or quitting the `v2ray-rs` GUI SHALL flush any pending client-side preference edits to `v2ray-rsd`, tear down only local UI resources (window, tray listener, D-Bus activation, IPC socket), and exit without stopping `v2ray-rsd` or any active backend/TUN session. Explicit **Disconnect** SHALL request session teardown. Closing with minimize enabled and a confirmed active tray host SHALL hide the window and preserve IPC.

#### Scenario: Quit GUI while connected leaves tunnel running
- **WHEN** a session is `Running` and the user selects Quit in the GUI window or tray
- **THEN** `v2ray-rs` SHALL flush pending edits, close its IPC connection, and exit with status `0` while `v2ray-rsd` and the backend remain `Running`

#### Scenario: An edit fails during ordinary Quit
- **WHEN** the daemon rejects a pending save or its receipt is lost
- **THEN** the GUI SHALL retain the draft, report the failure and allow reconciliation before retrying Quit

#### Scenario: Reopening GUI reattaches to live session
- **WHEN** the user relaunches `v2ray-rs` after quitting while a tunnel is active
- **THEN** the GUI SHALL reconnect to `v2ray-rsd`, display the active `Running` state and recent log tail, and allow Disconnect or node switching

### Requirement: Visible daemon disconnect and bounded reconnect handling
If the IPC connection to `v2ray-rsd` drops unexpectedly while the GUI is open, `v2ray-rs` SHALL mark the client disconnected from the daemon, disable mutating connection actions, attempt bounded automatic reconnection, and resynchronize full workspace and session state upon reconnect without clearing daemon-side state.

#### Scenario: Daemon restarts while GUI is open
- **WHEN** `v2ray-rsd` restarts (for example via `systemctl restart v2ray-rsd`) while `v2ray-rs` is open
- **THEN** `v2ray-rs` SHALL display a transient daemon-reconnecting banner, reconnect automatically once the socket returns, and synchronize to the daemon's current snapshot

#### Scenario: Reconnect deadline expires
- **WHEN** the selected daemon remains unavailable after bounded retries
- **THEN** the GUI SHALL offer manual retry and keep mutations disabled until a fresh snapshot arrives
- **AND** it SHALL NOT replay unacknowledged writes or connection requests automatically
