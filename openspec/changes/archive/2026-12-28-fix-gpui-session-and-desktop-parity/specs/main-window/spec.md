## MODIFIED Requirements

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
- **THEN** the app SHALL classify it as a URL subscription and validate it with `validate_subscription_url`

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

### Requirement: CleanupPending exposes a persistent retry control and disables Connect
While cleanup is pending, the main window SHALL disable the Connect button, suppress duplicate generic error toasts from state changes, and display a persistent banner offering "Retry cleanup" when retryable or "Operator recovery" when `cleanup_recovery` is required, hiding the button while a retry or operator recovery is in flight.

#### Scenario: Retry cleanup remains accessible after toast timeout
- **WHEN** the active session reports pending cleanup and more than 5 seconds elapse
- **THEN** a persistent banner SHALL still offer "Retry cleanup", Connect SHALL be insensitive, and only one error/cleanup notification SHALL have appeared

#### Scenario: Unretryable cleanup switches GTK banner to Operator recovery
- **WHEN** `cleanup_recovery` is `true` in GTK
- **THEN** the persistent banner SHALL label its button "Operator recovery" and invoke the operator recovery flow instead of calling the no-op retry path

## ADDED Requirements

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
