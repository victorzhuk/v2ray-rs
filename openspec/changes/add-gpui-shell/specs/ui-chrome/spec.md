# Spec Delta

## MODIFIED Requirements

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

### Requirement: Restart-required banner
The main window SHALL display a persistent restart banner when the persisted runtime configuration diverges from the active runtime snapshot while the backend is starting or running.

#### Scenario: Connected DNS or routing change
- **WHEN** the backend is connected and the user changes a runtime-relevant DNS or routing setting
- **THEN** a banner appears with "Apply & Restart" and "Discard" actions

#### Scenario: Divergence resolved
- **WHEN** the user applies the restart, discards the changes, or disconnects
- **THEN** the banner is dismissed

## REMOVED Requirements

### Requirement: ViewStack tabs have icons
**Reason**: The four-tab layout conflicts with the split main window and Preferences navigation.
**Migration**: Use the labeled source switcher and menu routes in the source navigation requirement.

### Requirement: No unnecessary widget wrappers
**Reason**: A GTK container hierarchy cannot define the behavior of another renderer.
**Migration**: Present onboarding in the main content area under the source navigation requirement.

## ADDED Requirements

### Requirement: Source navigation and onboarding share the main surface
The main content SHALL present onboarding on first use and otherwise offer labeled Subscriptions and Nodes choices above the persistent logs. Routing and Settings SHALL be reachable through Preferences. Symbolic controls SHALL have accessible text.

#### Scenario: Changing sources
- **WHEN** a user switches from Subscriptions to Nodes
- **THEN** the upper content SHALL change, the log history and split position SHALL remain and no extra primary tabs SHALL appear

#### Scenario: First run
- **WHEN** onboarding is required
- **THEN** the wizard SHALL occupy the main content directly and normal source controls SHALL become available upon completion
