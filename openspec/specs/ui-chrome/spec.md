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
The main window SHALL display a persistent restart banner when the persisted runtime configuration diverges from the active runtime snapshot while the backend is starting or running.

#### Scenario: Connected DNS or routing change
- **WHEN** the backend is connected and the user changes a runtime-relevant DNS or routing setting
- **THEN** a banner appears with "Apply & Restart" and "Discard" actions

#### Scenario: Divergence resolved
- **WHEN** the user applies the restart, discards the changes, or disconnects
- **THEN** the banner is dismissed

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

