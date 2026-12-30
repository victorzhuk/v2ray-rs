# Spec: System Tray

## Purpose

Show a system tray icon, context menu, tooltip, quick connect/disconnect, minimize-to-tray behavior, and optional notifications.

## Requirements

### Requirement: Tray icon display
The system SHALL display a system tray icon that reflects the current proxy connection state.

#### Scenario: Disconnected state
- **WHEN** no backend process is running
- **THEN** the tray icon SHALL display a gray/inactive icon

#### Scenario: Connected state
- **WHEN** the backend process is running successfully
- **THEN** the tray icon SHALL display a colored/active icon

#### Scenario: Error state
- **WHEN** the backend process has crashed or is in error state
- **THEN** the tray icon SHALL display a red/error icon

### Requirement: Tray context menu
The system SHALL display a context menu when the tray icon is activated. Clicking "Disconnect" SHALL stop the active session on `v2ray-rsd`, whereas clicking "Quit" SHALL detach and exit the GUI/tray client while leaving `v2ray-rsd` and any active tunnel running.

#### Scenario: Menu when disconnected
- **WHEN** the user activates the tray icon while disconnected
- **THEN** the menu SHALL show: "Connect", separator, status label ("Status: Disconnected", disabled), separator, "Open Main Window", "Quit"

#### Scenario: Menu when connected
- **WHEN** the user activates the tray icon while connected
- **THEN** the menu SHALL show: "Disconnect", separator, status label ("Status: Connected (node name)", disabled), separator, "Open Main Window", "Quit"

#### Scenario: Menu when connected to manual node
- **WHEN** the user activates the tray icon while connected to a manual node
- **THEN** the menu status label shows `Connected` together with source `Manual` and the active node name

#### Scenario: Disconnect enabled while starting
- **WHEN** the state is Starting
- **THEN** the menu SHALL show an enabled "Disconnect" item that cancels the connection attempt on `v2ray-rsd`

#### Scenario: Connect/Disconnect disabled during transitions
- **WHEN** the state is Stopping or disconnected from `v2ray-rsd`
- **THEN** the Connect/Disconnect menu item SHALL be disabled (not clickable)

#### Scenario: Cleanup is pending
- **WHEN** cleanup is pending
- **THEN** Connect SHALL be disabled
- **AND** Open Main Window and Quit SHALL remain available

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

### Requirement: Quick connect/disconnect
The system SHALL allow connecting and disconnecting via the tray menu.

#### Scenario: Connect from tray
- **WHEN** the user clicks "Connect" in the tray menu
- **THEN** the system SHALL start the backend process with the current config

#### Scenario: Disconnect from tray
- **WHEN** the user clicks "Disconnect" in the tray menu
- **THEN** the system SHALL gracefully stop the backend process

### Requirement: Minimize to tray
The system SHALL minimize on close only when the preference is enabled, the tray service is active and a host is confirmed on the session bus. Otherwise it SHALL detach and exit the GUI client while leaving `v2ray-rsd` running. A hidden GUI client SHALL retain its daemon subscription and editable state independently of the window.

#### Scenario: Close button minimizes
- **WHEN** the user clicks the window close button, minimize-to-tray is enabled, the tray service is active and `StatusNotifierWatcher.IsStatusNotifierHostRegistered` is `true` on session D-Bus
- **THEN** the main window SHALL be hidden and the GUI client SHALL continue running in the tray

#### Scenario: Close button quits when no tray host is registered
- **WHEN** the user clicks the window close button, minimize-to-tray is enabled, and no `StatusNotifierHost` is registered on session D-Bus (or D-Bus query fails)
- **THEN** the GUI client SHALL flush pending edits and exit cleanly while leaving `v2ray-rsd` and any active tunnel running

#### Scenario: Restore from tray
- **WHEN** the user clicks "Open Main Window" in the tray menu
- **THEN** one main window SHALL be shown with its prior state and request focus using desktop activation information where available. If the compositor refuses focus, the window SHALL remain visible and reachable

#### Scenario: Losing the tray while hidden
- **WHEN** the registered host or tray service disappears while the client is hidden and the display is available
- **THEN** the client SHALL restore the window without starting another session or losing pending edits

#### Scenario: The host disappears and a new window cannot open
- **WHEN** window restoration fails while the client also needs attention for pending cleanup or an unsaved edit
- **THEN** the client SHALL report the failure outside the missing window, bound automatic retries and retain pending work and recovery evidence
- **AND** a later activation or restored host SHALL allow another attempt without duplicating the session or forcing exit

#### Scenario: Activation and restore overlap
- **WHEN** a tray restore and a second launch request the window before it finishes opening
- **THEN** exactly one main window SHALL be presented using the same daemon client adapter

#### Scenario: Hidden quit needs attention
- **WHEN** a normal GUI quit from the tray encounters an unresolved preference write failure and the display is available
- **THEN** the client SHALL present the window with the failure and retry actions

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

### Requirement: System tray item identity is scoped to the active profile
The StatusNotifierItem identifier published to the system tray SHALL incorporate the active runtime profile identifier so concurrent profile instances register distinct tray items on the session bus.

#### Scenario: Production and custom profile publish distinct tray IDs
- **WHEN** a `production` instance and a `custom:work` instance both spawn their system tray service
- **THEN** each tray item SHALL advertise a distinct profile-scoped `id` rather than colliding on `"v2ray-rs"`
