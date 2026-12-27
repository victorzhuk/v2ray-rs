## MODIFIED Requirements

### Requirement: Edit and delete routing rules
The system SHALL allow users to modify existing rules' match conditions and actions while preserving the rule's `enabled` state and optional `group` metadata, and to delete rules. Changing a rule's action away from `Proxy` SHALL clear `via_node`.

#### Scenario: Change rule action
- **WHEN** the user changes a rule's action from "proxy" to "direct" or "block"
- **THEN** the system SHALL update the rule, clear `via_node`, and trigger config regeneration

#### Scenario: Editing a disabled or grouped rule preserves metadata
- **WHEN** an existing routing rule has `enabled = false` or `group = Some("work")` and the user edits its match condition or action in the rule dialog
- **THEN** the updated rule SHALL retain `enabled = false` and `group = Some("work")`

#### Scenario: Delete rule
- **WHEN** the user deletes a routing rule
- **THEN** the rule SHALL be removed and config SHALL be regenerated

### Requirement: Rule validation
Routing validation SHALL report invalid values and reject duplicate IDs on insert and load. Presets SHALL pass rule validation and resulting ID uniqueness checks before any mutation. Port ranges SHALL start above zero. Rule values SHALL exclude controls. Domains SHALL use nonempty hostname labels with valid letter, digit, and hyphen placement. Suffix wildcards SHALL be one leading `*.` before valid labels. DNS match validation SHALL apply the same label and control checks. Runtime validation (`validate_runtime_inputs`) SHALL evaluate only enabled rules, matching `resolve_effective_config` so legacy disabled invalid rules do not block connection.

#### Scenario: Invalid country code
- **WHEN** a user enters lowercase `ru` as a GeoIP country code
- **THEN** validation SHALL reject it with an error

#### Scenario: Invalid IP CIDR
- **WHEN** a user enters an invalid IP CIDR
- **THEN** validation SHALL reject it with an error

#### Scenario: Duplicate IDs
- **WHEN** an inserted or loaded rule duplicates an existing ID
- **THEN** the rule set SHALL be rejected without publishing the duplicate

#### Scenario: Invalid preset member
- **WHEN** any preset rule is invalid or would duplicate an ID
- **THEN** no preset rule SHALL be applied

#### Scenario: Invalid range or domain
- **WHEN** a rule starts a port range at zero, contains a control character, or uses `*.` or `*.example..com`
- **THEN** validation SHALL reject it without saving the rule

#### Scenario: Legacy disabled invalid rule does not block connect
- **WHEN** a stored routing rule set contains a disabled rule with a legacy wildcard keyword
- **THEN** `validate_runtime_inputs` SHALL ignore the disabled rule instead of blocking connection
