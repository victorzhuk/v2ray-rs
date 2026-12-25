# Spec: onboarding-wizard

## Purpose

Guide first-time users through backend detection and optional subscription import before showing the main window.

## Requirements

### Requirement: First-time onboarding wizard
The system SHALL display a setup wizard on first launch to guide the user through initial configuration.

#### Scenario: First launch
- **WHEN** the app launches for the first time (no existing config)
- **THEN** the system SHALL display the onboarding wizard instead of the main window

#### Scenario: Subsequent launches
- **WHEN** the app launches with existing configuration
- **THEN** the system SHALL skip the wizard and show the main window directly

### Requirement: Wizard steps
The wizard SHALL guide the user through welcome, verified backend selection, optional import, and completion. A selection change SHALL invalidate pending validation for the previous selection. The wizard SHALL offer installation guidance when no backend is usable. Finish SHALL admit one submission at a time. The wizard SHALL mark onboarding complete and open the main window only after settings commit and import commits or the user explicitly skips it.

#### Scenario: Backend detection step
- **WHEN** the user enters backend selection
- **THEN** the wizard SHALL require a verified backend to advance and give installation guidance if none is usable

#### Scenario: Subscription import step
- **WHEN** the user reaches the subscription step
- **THEN** the wizard SHALL accept a subscription URL or an explicit Skip

#### Scenario: Completion
- **WHEN** settings commit and the required import commits or is skipped
- **THEN** the wizard SHALL mark onboarding complete and open the main window

#### Scenario: Backend selection changes during validation
- **WHEN** validation for a custom backend is pending and the user selects another backend
- **THEN** the previous result SHALL NOT advance the wizard or validate the new selection

#### Scenario: Finish overlaps an unfinished import
- **WHEN** the user invokes Finish again while an import is pending
- **THEN** the wizard SHALL NOT start a duplicate import or complete onboarding early

#### Scenario: Import fails or is skipped
- **WHEN** the import fails before commit
- **THEN** the wizard SHALL remain open for retry or explicit Skip
- **AND** Skip SHALL permit completion once settings commit
