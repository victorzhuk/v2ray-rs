## Purpose

Standardize main window chrome with a single header bar, source navigation and onboarding surface, page actions, restart banner, and active node indicators.
## Requirements
### Requirement: Single HeaderBar per window
The main window SHALL have exactly one top-level application header. Source views, embedded Preferences pages and the logs pane SHALL NOT repeat the application header.

#### Scenario: Subscriptions page has no HeaderBar
- **WHEN** the user selects Subscriptions
- **THEN** the source content SHALL display below the single application header without a nested header

#### Scenario: Routing page has no HeaderBar
- **WHEN** the user selects Routing inside Preferences
- **THEN** the page SHALL use the enclosing dialog's navigation without a second application header

#### Scenario: Logs page has no HeaderBar
- **WHEN** the user views the logs pane
- **THEN** the logs SHALL appear without a nested application header

### Requirement: Page action buttons in content area
Page-specific action buttons (Add Subscription, Add Rule, Presets, Clear Logs) SHALL be placed in the page content area, right-aligned at the top of the page, with low-emphasis styling and an accessible name.

#### Scenario: Subscriptions page action buttons
- **WHEN** user views the Subscriptions page
- **THEN** the "Add Subscription" button appears at the top-right of the page content

#### Scenario: Routing page action buttons
- **WHEN** user views the Routing page
- **THEN** the "Add Rule" and "Presets" buttons appear at the top-right of the page content

#### Scenario: Logs page action buttons
- **WHEN** user views the Logs page
- **THEN** the "Clear Logs" button appears at the top-right of the page content

### Requirement: Source navigation and onboarding share the main surface
The main content SHALL present onboarding on first use and otherwise offer labeled Subscriptions and Nodes choices above the persistent logs. Routing and Settings SHALL be reachable through Preferences. Symbolic controls SHALL have accessible text.

#### Scenario: Changing sources
- **WHEN** a user switches from Subscriptions to Nodes
- **THEN** the upper content SHALL change, the log history and split position SHALL remain and no extra primary tabs SHALL appear

#### Scenario: First run
- **WHEN** onboarding is required
- **THEN** the wizard SHALL occupy the main content directly and normal source controls SHALL become available upon completion

### Requirement: Restart-required banner
While the backend is starting or running, the main window SHALL show a persistent banner when `RuntimeConfigSnapshot::diverges_from` reports divergence from committed settings. The banner SHALL offer Apply & Restart and Discard. Discard SHALL restore affected runtime settings through the shared writer and synchronize window lifecycle settings such as `minimize_to_tray`. It SHALL dismiss the banner only after restoration commits. A successful restart or completed disconnect SHALL also resolve the banner.

#### Scenario: Connected DNS or routing change
- **WHEN** a committed DNS or routing edit differs from the launched snapshot
- **THEN** the app SHALL display Apply & Restart and Discard

#### Scenario: Minimize-to-tray follows rollback, reset, and discard
- **WHEN** a `minimize_to_tray` edit fails to save, resets to defaults, or is discarded
- **THEN** GPUI `lifecycle.minimize_to_tray` SHALL match the committed `desktop.settings.minimize_to_tray` value

#### Scenario: Discard cannot save the restoration
- **WHEN** the writer rejects restoration
- **THEN** the app SHALL report the failure and retain the banner

#### Scenario: Divergence resolved
- **WHEN** restoration commits, restart applies the requested changes, or disconnect completes
- **THEN** the app SHALL dismiss the banner

### Requirement: Restart-required banner for manual nodes
The main window SHALL reuse the restart-required banner for connected manual-node changes that diverge from the launched runtime snapshot.

#### Scenario: Connected manual-node change
- **WHEN** the backend is connected and the user adds, edits, deletes, or toggles the enabled state of a manual node
- **THEN** a banner appears with `Apply & Restart` and `Discard` actions

#### Scenario: Discard connected manual-node change
- **WHEN** the user selects `Discard` after connected manual-node changes
- **THEN** the banner is dismissed and the persisted manual-node set returns to the launched snapshot

### Requirement: Live subscription editing while connected
Subscription and node controls (toggles, reorder, add, menu actions) SHALL remain enabled while the backend is starting or running; connected changes SHALL be persisted without interrupting the running session and SHALL reuse the restart-required banner.

#### Scenario: Toggle a subscription node while connected
- **WHEN** the backend is connected and the user toggles, reorders, adds, or removes subscription nodes or subscriptions
- **THEN** the change is persisted, the running connection stays up, and the restart-required banner offers `Apply & Restart`

### Requirement: Active node indicator
The subscription and manual node lists SHALL mark the currently connected node while the backend is running.

#### Scenario: Connected node marked in the list
- **WHEN** the backend reaches Running with a resolved node
- **THEN** the corresponding row shows a `Connected` tag, which is removed when the session ends or the connection switches nodes

### Requirement: Restart-required banner for strategy changes
Changing the auto-resolve strategy (or the Real Delay ranking toggle) while the backend is starting or running SHALL NOT disconnect automatically; it SHALL mark the runtime configuration as diverged and reuse the restart-required banner, applying the change only on explicit "Apply & Restart".

#### Scenario: Strategy change while connected shows the banner
- **WHEN** the backend is connected and the user changes the auto-resolve strategy
- **THEN** the connection SHALL stay up and the restart-required banner SHALL appear with `Apply & Restart`

#### Scenario: Strategy change applies on explicit restart
- **WHEN** the user clicks `Apply & Restart` after a strategy change
- **THEN** the system SHALL disconnect and reconnect using the new strategy

#### Scenario: Strategy change while disconnected applies silently
- **WHEN** the backend is stopped and the user changes the auto-resolve strategy
- **THEN** no banner SHALL appear and the next connection SHALL use the new strategy

### Requirement: Preferences pages contain content within the viewport width
All Preferences sections (`System`, `Network`, `Routing`, `DNS`, `TUN`, `Anti-DPI`) SHALL constrain their scroll viewport, cards, setting rows, and wrapping control groups so no control or text clips horizontally past the right edge of the dialog at or above the 640px minimum window width.

#### Scenario: System settings remain visible at minimum window width
- **WHEN** the user opens Preferences to the System section in a 640px-wide window with multiple detected backends and multiple built-in themes
- **THEN** every row label remains readable without single-character vertical crushing and every right-side control (switches, theme choices, inputs, and Reset to Defaults) stays within the visible horizontal bounds

#### Scenario: Multi-option button groups wrap inside setting rows
- **WHEN** a setting row contains a group of theme choices, DNS presets, log levels, or backend options wider than the remaining row width
- **THEN** the control group SHALL wrap onto additional lines or stack beneath the label instead of pushing sibling rows off-screen

### Requirement: Backend selector displays compact version tags
The System Preferences proxy backend selector SHALL display each detected backend with a compact version label (backend name plus short version token) rather than the raw multi-token stdout version banner.

#### Scenario: Long xray version banner stays compact in selector
- **WHEN** backend detection reports `Xray 26.11.9 (Xray, Penetrates Everything.) cc94037-dirty (go1.27.5-X:nodwarf5 linux/amd64)`
- **THEN** the System backend button SHALL show a concise label such as `Xray 26.11.9` without overflowing the backend card

#### Scenario: No usable version token
- **WHEN** detection returns a banner without a version token
- **THEN** the selector SHALL show the backend name alone and retain the full detected details in a wrapping caption

### Requirement: Narrow Preferences remain operable
GPUI SHALL keep controls reachable by keyboard and pointer after vertical scrolling in both supported languages.

#### Scenario: Translated controls and long paths
- **WHEN** the user visits each of the six sections at 640x480 in English and Russian with long paths and backend banners
- **THEN** controls SHALL fit the content area without horizontal scrolling or clipping
- **AND** focus SHALL reveal each action and allow activation

### Requirement: Config preview resolves effective imported profiles and DNS subnet hint matches validation
`ConfigPreview` in both frontends SHALL resolve the active subscription's `imported_profile` via `resolve_effective_config` before generating preview JSON. DNS Client Subnet hints SHALL specify IP-only syntax (matching `IpAddr` validation), and enabling DNS or changing DNS strategy in GPUI SHALL validate the current DNS state before saving.

#### Scenario: Preview uses imported profile rules and DNS
- **WHEN** the first candidate belongs to a subscription with `use_imported_profile = true`
- **THEN** GPUI Config Preview SHALL reflect the imported routing and DNS profile instead of global settings alone

#### Scenario: DNS Client Subnet placeholder instructs IP address
- **WHEN** the user views DNS Client Subnet in GPUI Preferences
- **THEN** the placeholder and description SHALL describe an IP address (not CIDR) matching runtime validation

#### Scenario: GTK routing hides disabled-subscription detours and preserves run order
- **WHEN** GTK renders routing preferences with interleaved groups and a disabled subscription
- **THEN** it SHALL display contiguous `routing_rules.runs()` and exclude nodes from disabled subscriptions in `via_node` choices
