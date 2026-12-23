## MODIFIED Requirements

### Requirement: Node widgets update by ID and wizard preserves loaded state
The subscription view SHALL apply latency and egress by subscription and node ID. The controller SHALL discard removed or changed samples before persistence and report failed writes without marking them committed. Bulk completion SHALL index results by node ID, traverse each affected subscription once, and leave unrelated rows intact. Both frontends SHALL share one toolkit-independent import-link decoder. The wizard SHALL preserve settings and synchronize manual nodes on completion.

#### Scenario: Subscription node latency badge updates in place via widget map
- **WHEN** a current probe sample arrives for a visible node
- **THEN** the visible row SHALL update in place by stable node ID

#### Scenario: An off-screen node receives a result
- **WHEN** a current probe sample arrives for an off-screen node
- **THEN** the row SHALL show that sample when it next becomes visible

#### Scenario: Late result after configuration change
- **WHEN** a probe returns after the measured node, connection settings, or backend changed
- **THEN** the result SHALL NOT be saved or overwrite a newer sample

#### Scenario: Probe result cannot be saved
- **WHEN** sample persistence fails
- **THEN** the app SHALL report the failure without presenting the result as committed

#### Scenario: Wizard strips v2raytun import prefix and preserves settings
- **WHEN** the same import link is supplied in GTK or GPUI onboarding or subscription editing
- **THEN** every entry point SHALL produce the same source or validation error
- **AND** successful onboarding SHALL retain existing settings and synchronize manual nodes
