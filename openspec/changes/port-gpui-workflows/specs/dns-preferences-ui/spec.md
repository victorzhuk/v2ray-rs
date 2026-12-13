# Spec Delta

## MODIFIED Requirements

### Requirement: Programmatic widget updates do not re-enter handlers
When DNS preferences reflect a programmatic update, handlers SHALL NOT dispatch a new user edit. No borrow of shared settings SHALL span an operation capable of invoking a change handler synchronously.

#### Scenario: Applying a provider preset re-syncs the page
- **WHEN** the user applies a DNS provider preset while the IP strategy is set to something other than the preset's
- **THEN** the master enable switch and the strategy row SHALL both update to the preset's values, the settings SHALL be mutated once, and the application SHALL NOT abort

#### Scenario: Suppressed handlers do not write settings back
- **WHEN** the page drives a widget programmatically
- **THEN** the widget's change handler SHALL make no settings mutation and emit no settings change for that update
