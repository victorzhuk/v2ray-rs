# Spec Delta

## MODIFIED Requirements

### Requirement: Subscription and routing lists use boxed-list styling
Subscription and routing rows SHALL be visibly grouped within rounded boundaries with distinguishable hover, focus and selection states.

#### Scenario: Subscription list renders with boxed-list style
- **WHEN** the subscriptions page displays one or more subscriptions
- **THEN** the user SHALL see a grouped list with rounded borders and indented child rows when expanded

#### Scenario: Routing list renders with boxed-list style
- **WHEN** the routing page displays one or more rules
- **THEN** the user SHALL see ordered rows within the same grouped list style

### Requirement: Max two visible suffix widgets per row
List rows SHALL have at most two visible suffix widgets. Secondary actions (update, delete, move up/down, edit) SHALL be placed in a keyboard-accessible row menu.

#### Scenario: Subscription row suffixes
- **WHEN** a subscription row is displayed
- **THEN** only the enable switch and a menu button are visible as suffixes

#### Scenario: Routing rule row suffixes
- **WHEN** a routing rule row is displayed
- **THEN** only the enable switch and a menu button are visible as suffixes

### Requirement: Wizard backend selection uses radio group
Backend choices in the wizard SHALL form one accessible radio group so only one backend can be selected at a time.

#### Scenario: Single backend selection
- **WHEN** user selects a different backend in the wizard
- **THEN** the previously selected backend is automatically deselected

### Requirement: Manual nodes list uses boxed-list styling
The manual nodes list SHALL use a visually grouped list with rounded borders, consistent with the subscriptions list.

#### Scenario: Manual nodes list renders
- **WHEN** the `Nodes` section displays one or more manual nodes
- **THEN** its rows SHALL have the same grouped appearance as subscription rows

### Requirement: Node widgets update by ID and wizard preserves loaded state
The subscription view SHALL update latency and egress by subscription and node ID. The wizard SHALL preserve loaded settings, strip `v2raytun://import/` URL prefixes and synchronize the manual node view on completion.

#### Scenario: Subscription node latency badge updates in place via widget map
- **WHEN** a TCP ping or Real Delay result arrives for an expanded subscription node
- **THEN** the view SHALL update the matching row by stable identity without rebuilding unrelated rows or relying on a toolkit's child hierarchy

#### Scenario: Wizard strips v2raytun import prefix and preserves settings
- **WHEN** the user pastes `v2raytun://import/https://example.com/sub` in the wizard and finishes setup
- **THEN** the wizard SHALL import `https://example.com/sub`, retain pre-existing `AppSettings` fields, and synchronize the manual node view

#### Scenario: An off-screen node receives a result
- **WHEN** a result arrives after a sort or while a matching row is off screen
- **THEN** the latest value SHALL appear on that node when visible and SHALL NOT attach to a recycled row or another source with the same label

## REMOVED Requirements

### Requirement: Subscriptions use ExpanderRow for node lists
**Reason**: An expandable subscription can move off screen while its view is recycled.
**Migration**: Retain expansion by subscription identity under stable subscription expansion.

### Requirement: No Backend Found uses StatusPage
**Reason**: The widget class is specific to Adwaita.
**Migration**: Use the accessible missing-backend state with installation guidance.

## ADDED Requirements

### Requirement: Stable subscription expansion
Each subscription SHALL expose an accessible expand or collapse action. Preserve expansion and focus by identity during refresh, scrolling and reorder. Remove stale expansion state when a source is deleted.

#### Scenario: Expansion survives virtualization
- **WHEN** the user expands a source, scrolls away, reorders subscriptions and returns
- **THEN** the same source SHALL still reveal its children and a different source at its former position SHALL NOT inherit its expansion

#### Scenario: Keyboard expansion
- **WHEN** a keyboard user activates a focused expander
- **THEN** its announced expanded state and child visibility SHALL change together, with a reveal transition respecting reduced motion

### Requirement: Accessible missing-backend state
The wizard SHALL present a labeled error with an error icon and actionable installation guidance if backend detection finds no supported binary.

#### Scenario: No backends detected
- **WHEN** detection finishes without a supported backend
- **THEN** the guidance SHALL be available to keyboard and screen reader users and no nonexistent backend SHALL be selected
