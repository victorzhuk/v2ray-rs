# Spec Delta

## MODIFIED Requirements

### Requirement: Application window structure
The system SHALL display a main window with a header bar, an upper-pane source switcher for `Subscriptions` and `Nodes`, a logs pane, and a connection status bar.

#### Scenario: Window layout
- **WHEN** the main window is displayed
- **THEN** it SHALL contain a header bar with app title and hamburger menu, a resizable vertical split with the selected source above the logs, and a persistent bottom bar showing connection state. The menu SHALL offer Preferences and View Generated Config.

#### Scenario: Nodes section visible
- **WHEN** the main window is displayed
- **THEN** the upper pane lets the user switch between subscription management and manual-node management without opening Preferences

### Requirement: Routing rules and Settings
The system SHALL provide routing rule management and settings via the hamburger menu → Preferences dialog (not a main-window tab).

#### Scenario: Open Preferences
- **WHEN** the user opens the hamburger menu and selects "Preferences"
- **THEN** the system SHALL show one Preferences dialog with System, Network, Routing, DNS, TUN and Anti-DPI pages

### Requirement: CleanupPending exposes a persistent retry control and disables Connect
While cleanup is pending, the main window SHALL disable the Connect button, suppress duplicate generic error toasts from state changes, and display a persistent banner offering "Retry cleanup" until cleanup succeeds.

#### Scenario: Retry cleanup remains accessible after toast timeout
- **WHEN** the active session reports pending cleanup and more than 5 seconds elapse
- **THEN** a persistent banner SHALL still offer "Retry cleanup", Connect SHALL be insensitive, and only one error/cleanup notification SHALL have appeared

### Requirement: Broken settings reset flows through WorkspaceStore
The confirmed reset action SHALL reset `settings.toml` and update the cached `AppSettings` snapshot through the serialized workspace writer and SHALL resync the geodata service and subscription view whether or not the file existed on disk.

#### Scenario: Store cache reflects reset settings immediately
- **WHEN** the user confirms resetting a broken `settings.toml`
- **THEN** `WorkspaceStore::load_settings()` SHALL immediately return `AppSettings::default()` and dependent UI/services SHALL resync

## ADDED Requirements

### Requirement: Keyboard and assistive access across the desktop
The main window, wizard, menus and dialogs SHALL support keyboard navigation and expose localized roles, names, state, validation messages and actionable controls to Linux assistive technology. Focus SHALL be visible and predictable through redraws and modal transitions.

#### Scenario: Keyboard-only edit
- **WHEN** a user opens Preferences, navigates to an input, enters composed text and closes the dialog using the keyboard
- **THEN** the input SHALL preserve committed characters, focus SHALL stay inside the open modal and closing SHALL return focus to the invoker or the nearest remaining control

#### Scenario: Screen reader follows changing state
- **WHEN** a screen reader user navigates from a disconnected session to a pending cleanup failure
- **THEN** the disabled connection action, localized failure and actionable recovery control SHALL be exposed without relying on color or a transient toast
