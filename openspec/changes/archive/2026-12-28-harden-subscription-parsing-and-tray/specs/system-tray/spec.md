## MODIFIED Requirements

### Requirement: Tray tooltip status
The system SHALL include active connection details in the tray tooltip, escaping `&`, `<`, and `>` in dynamic text (source, node name, error message) before placing it in StatusNotifierItem `ToolTip.description`.

#### Scenario: Tooltip when connected
- **WHEN** the backend process is running successfully
- **THEN** the tooltip SHALL show connection state, subscription, node, latency, backend, strategy, and connected-since timestamp with HTML special characters escaped

#### Scenario: Tooltip when connected to manual node
- **WHEN** the backend process is running successfully on a manual node
- **THEN** the tooltip shows connection state, source `Manual`, node, latency, backend, strategy, and connected-since timestamp

#### Scenario: Tooltip when disconnected
- **WHEN** the backend process is not running
- **THEN** the tooltip SHALL show "Disconnected" with no active node details

### Requirement: Tray notifications
The system SHALL offer optional desktop notifications based on accepted connection state transitions, independent of coalesced tray snapshots. It SHALL suppress the duplicate pending-cleanup error while retaining ordinary error notifications. Delivery SHALL run on one dedicated worker thread backed by a bounded queue (capacity 8) with a D-Bus timeout so rapid transitions are not dropped by a 2-second guard and slow daemons never spawn unbounded threads. Markup escaping SHALL apply only to `body` (leaving plain-text `summary` unescaped). Desktop shutdown SHALL cancel pending delivery without waiting for the notification service.

#### Scenario: Rapid transitions both notify without unbounded threads
- **WHEN** notifications are enabled and `Running` is immediately followed by `Error`
- **THEN** both notifications SHALL enqueue onto the single worker thread and issue once

#### Scenario: Notifications enabled
- **WHEN** notifications are enabled and the accepted state becomes `Running` or `Error`
- **THEN** the integration SHALL issue a notification unless it duplicates pending cleanup

#### Scenario: Notification service is slow
- **WHEN** ordinary shutdown starts with notification delivery outstanding
- **THEN** both desktop frontends SHALL cancel delivery without delaying exit

### Requirement: Tray snapshot converges and cleans icon resources
`TrayService` SHALL initialize `AppTray` from `snapshot_rx.borrow_and_update().clone()` and consume the UI's `watch` snapshot for state, connection metadata, and cleanup status.
The listener SHALL converge on the latest snapshot without requiring every intermediate value and SHALL exit when `handle.update` returns `None`.
The tray SHALL NOT read a `StateManager` it does not own.
`TrayHandle` SHALL implement `Drop` to stop its notifier, abort its listener task, and shut down its `ksni::Handle`, and SHALL honor the notifications flag.
`Notifier` SHALL escape dynamic markup in `body` only.
`render_svg()` SHALL demultiply `resvg` premultiplied RGBA pixels into straight ARGB32.
Pixmap-only startup SHALL NOT create temporary icon theme directories or invoke `gtk-update-icon-cache`.

#### Scenario: Initial non-default snapshot is reflected immediately
- **WHEN** `TrayService::spawn` starts while `snapshot_rx` already holds `cleanup_pending = true`
- **THEN** the initial `AppTray` menu and icon SHALL reflect `cleanup_pending = true` immediately

#### Scenario: Embedded SVG pixmaps render non-empty straight ARGB32 icons
- **WHEN** disconnected, connected, and error pixmap helpers run
- **THEN** each SHALL return non-empty 22×22 straight ARGB32 icon data

#### Scenario: Snapshot updates coalesce across a transition
- **WHEN** the tray listener misses intermediate snapshots and the latest snapshot is Running
- **THEN** the tray listener SHALL update the icon and menu to Connected
- **AND** transition notifications SHALL follow accepted app state transitions, not snapshot delivery

#### Scenario: Pixmap-only startup creates no temp icon theme
- **WHEN** `TrayService::spawn` starts with `icon_name()` returning an empty string
- **THEN** it SHALL render icons via `icon_pixmap()` without creating a temp hicolor directory or invoking `gtk-update-icon-cache`
