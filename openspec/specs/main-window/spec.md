# Spec: main-window

## Purpose

Define the primary application window layout with subscriptions/nodes management, logs, status bar, and access to routing and settings.

## Requirements

### Requirement: Application window structure
The system SHALL display a main window with a header bar, an upper-pane source switcher for `Subscriptions` and `Nodes`, a logs pane, and a connection status bar.

#### Scenario: Window layout
- **WHEN** the main window is displayed
- **THEN** it SHALL contain a header bar with app title and hamburger menu, a resizable vertical split with the selected source above the logs, and a persistent bottom bar showing connection state. The menu SHALL offer Preferences and View Generated Config.

#### Scenario: Nodes section visible
- **WHEN** the main window is displayed
- **THEN** the upper pane lets the user switch between subscription management and manual-node management without opening Preferences

### Requirement: Subscriptions page
The system SHALL provide a page for managing proxy subscriptions. Subscription source classification SHALL treat `http://` and `https://` case-insensitively and validate HTTP(S) URLs with the shared SSRF public-target check before saving. Edits and refreshes SHALL reconcile by subscription ID so concurrent edits never discard fetched nodes, and corrupt `subscriptions.json` or `custom_nodes.json` load failures SHALL surface an error banner with explicit Reset Data recovery.

#### Scenario: View subscriptions
- **WHEN** the user navigates to the Subscriptions tab
- **THEN** the system SHALL display a list of all subscriptions with name, URL, node count, and last updated time

#### Scenario: Add subscription
- **WHEN** the user clicks "Add Subscription"
- **THEN** the system SHALL show a dialog to enter a name and URL, validate URL scheme and public-target policy, then import and parse the subscription

#### Scenario: Uppercase HTTPS URL is not treated as a local file
- **WHEN** the user enters `HTTPS://example.com/sub` in GPUI
- **THEN** the app SHALL classify it as a URL subscription and validate it with `v2ray_rs_subscription::subscription_url_is_public`

#### Scenario: Fast refresh completing before add save preserves fetched nodes
- **WHEN** a newly added subscription finishes refreshing before the add receipt returns, or an unrelated subscription is toggled during refresh
- **THEN** the UI SHALL retain the committed fetched nodes and update restart and geodata sync state

#### Scenario: Corrupt collection offers Reset Data in GPUI
- **WHEN** `subscriptions.json` or `custom_nodes.json` fails to parse at startup in GPUI
- **THEN** the app SHALL display the load failure and provide a Reset Data action backed by the serialized writer

#### Scenario: View subscription nodes
- **WHEN** the user expands a subscription
- **THEN** the system SHALL show all nodes with name, address, protocol, and enable/disable toggle

#### Scenario: Remove subscription
- **WHEN** the user deletes a subscription
- **THEN** the system SHALL remove it and all its nodes after confirmation

### Requirement: Routing rules and Settings
The system SHALL provide routing rule management and settings via the hamburger menu → Preferences dialog (not a main-window tab).

#### Scenario: Open Preferences
- **WHEN** the user opens the hamburger menu and selects "Preferences"
- **THEN** the system SHALL show one Preferences dialog with System, Network, Routing, DNS, TUN and Anti-DPI pages

### Requirement: Logs page
The system SHALL keep the current-session log buffer visible even while the backend is stopped. Auto-scroll SHALL follow the tail only on initial render or when new lines arrive while scrolled to the tail, and Copy SHALL copy all displayed lines (or state explicitly if truncated).

#### Scenario: Log view while stopped
- **WHEN** no backend process is running
- **THEN** the Logs page SHALL continue showing the most recent in-memory logs together with a "Process not running" indicator

#### Scenario: Tail scroll does not jump after scrolling up or idle redraw
- **WHEN** the logs pane has already initialized and redraws without new appended lines
- **THEN** auto-scroll SHALL NOT jump unexpectedly

#### Scenario: Unfiltered Copy matches displayed buffer
- **WHEN** the buffer holds more than 500 lines and the user clicks Copy without a filter
- **THEN** the clipboard SHALL receive all shown lines or the UI notice SHALL state the exact truncation cap

### Requirement: Connection status bar
The system SHALL display a persistent status bar showing current connection state with a connect or disconnect button and active connection details for both subscription and manual nodes.

#### Scenario: Status bar when connected
- **WHEN** the backend process is running
- **THEN** the status bar SHALL show "Connected" with the active subscription name, node name, latency, backend, strategy, connected-since timestamp, and a "Disconnect" button

#### Scenario: Status bar when disconnected
- **WHEN** no backend process is running
- **THEN** the status bar SHALL show "Disconnected" with a "Connect" button and placeholders indicating no active node

#### Scenario: Status bar when connected to manual node
- **WHEN** the active connection comes from a manual node
- **THEN** the status bar shows `Manual` as the source label together with the node name, latency, backend, strategy, and connected-since timestamp

### Requirement: Status bar distinguishes restarts from connects
While a connection is starting, the status bar SHALL distinguish why: an in-place respawn after the backend exited unexpectedly SHALL show "Restarting after crash", and an attempt started by auto-reconnect SHALL show "Reconnecting (n/3)" with the current attempt number. Other starts SHALL keep showing "Connecting…".

#### Scenario: Crash respawn
- **WHEN** a connected backend exits unexpectedly and the system respawns it
- **THEN** the status bar SHALL show "Restarting after crash" until the backend is running again or the connection ends

#### Scenario: Auto-reconnect attempt
- **WHEN** the second scheduled auto-reconnect starts a connection
- **THEN** the status bar SHALL show "Reconnecting (2/3)"

#### Scenario: User connect
- **WHEN** the user clicks Connect
- **THEN** the status bar SHALL show "Connecting…"

### Requirement: Application localization applies message catalogs without altering numeric locale
At startup, the UI SHALL initialize `gettext` for `LC_MESSAGES` using the persisted `Language` setting without overriding `LC_NUMERIC` or `LC_ALL`, and SHALL look up primary window, status bar, Preferences, and dialog strings through the translation catalog. Changing `Language` in Preferences SHALL persist the choice and inform the user that restarting the application completes full UI relabeling.

#### Scenario: Russian language selection translates UI without comma decimal separators
- **WHEN** `settings.language` is `Russian` (`ru_RU`) at application startup
- **THEN** primary window and Preferences labels SHALL resolve from the `ru_RU` message catalog while floating-point formatting under `LC_NUMERIC` continues using `.` decimal separators

#### Scenario: Language change surfaces restart notice
- **WHEN** the user changes the `Language` dropdown in System Preferences while the app is running
- **THEN** the new `Language` SHALL be persisted and the UI SHALL display a non-blocking notice stating that an application restart is required to relabel open views

### Requirement: CleanupPending exposes a persistent retry control and disables Connect
While cleanup is pending, the main window SHALL disable the Connect button, suppress duplicate generic error toasts from state changes, and display a persistent banner offering "Retry cleanup" when retryable or "Operator recovery" when `cleanup_recovery` is required, hiding the button while a retry or operator recovery is in flight.

#### Scenario: Retry cleanup remains accessible after toast timeout
- **WHEN** the active session reports pending cleanup and more than 5 seconds elapse
- **THEN** a persistent banner SHALL still offer "Retry cleanup", Connect SHALL be insensitive, and only one error/cleanup notification SHALL have appeared

#### Scenario: Unretryable cleanup switches GTK banner to Operator recovery
- **WHEN** `cleanup_recovery` is `true` in GTK
- **THEN** the persistent banner SHALL label its button "Operator recovery" and invoke the operator recovery flow instead of calling the no-op retry path

### Requirement: Broken settings reset flows through WorkspaceStore
The confirmed reset action SHALL reset `settings.toml` and update the cached `AppSettings` snapshot through the serialized workspace writer and SHALL resync the geodata service and subscription view whether or not the file existed on disk.

#### Scenario: Store cache reflects reset settings immediately
- **WHEN** the user confirms resetting a broken `settings.toml`
- **THEN** `WorkspaceStore::load_settings()` SHALL immediately return `AppSettings::default()` and dependent UI/services SHALL resync

### Requirement: Keyboard and assistive access across the desktop
The main window, wizard, menus and dialogs SHALL support keyboard navigation and expose localized roles, names, state, validation messages and actionable controls to Linux assistive technology. Focus SHALL be visible and predictable through redraws and modal transitions.

#### Scenario: Keyboard-only edit
- **WHEN** a user opens Preferences, navigates to an input, enters composed text and closes the dialog using the keyboard
- **THEN** the input SHALL preserve committed characters, focus SHALL stay inside the open modal and closing SHALL return focus to the invoker or the nearest remaining control

#### Scenario: Screen reader follows changing state
- **WHEN** a screen reader user navigates from a disconnected session to a pending cleanup failure
- **THEN** the disabled connection action, localized failure and actionable recovery control SHALL be exposed without relying on color or a transient toast

### Requirement: GPUI preserves built-in themes and keeps main thread non-blocking
GPUI SHALL preserve built-in curated themes and re-apply the user's `AppearanceSettings` after every `ThemeRegistry::watch_dir` reload, surface theme file parse failures, run backend detection, capability probes, `gsettings` fallback queries, D-Bus `StatusNotifierWatcher` checks, and reset awaits off the UI thread, and run orphan PID reaping before startup TUN recovery.

#### Scenario: Built-in themes survive watch_dir reload
- **WHEN** GPUI starts with `ThemeRegistry::watch_dir` active or a file changes inside `<config_dir>/themes`
- **THEN** all 8 built-in themes SHALL remain registered and any saved custom light/dark theme SHALL remain applied

#### Scenario: Startup orphan check precedes TUN recovery in GPUI
- **WHEN** GPUI starts with a leftover `backend.pid` file
- **THEN** `PidFile::check_and_kill_orphaned` SHALL run before startup TUN recovery

#### Scenario: GPUI dispatches accepted transition notifications and health gates
- **WHEN** a GPUI session emits accepted state transitions, `Health`, `DnsHealth`, `EngineDegraded`, `NodePins`, or `OfferSubscriptionRefresh`
- **THEN** GPUI SHALL route each event through `Desktop`, emit `TrayHandle::notify_state_change` once per eligible transition, and honor `notifications_enabled`
