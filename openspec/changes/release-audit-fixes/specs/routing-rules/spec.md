## ADDED Requirements

### Requirement: Routing edits publish only after commit
The routing manager SHALL apply an edit to an isolated candidate state. It SHALL publish that state only when the write commits. A rejected edit SHALL leave both saved and published rules unchanged.

#### Scenario: Routing write is rejected
- **WHEN** a rule edit cannot replace the saved file
- **THEN** the manager SHALL report the failure and continue to use the previously committed rules

## MODIFIED Requirements

### Requirement: Rule validation
Routing validation SHALL report invalid values and reject duplicate IDs on insert and load. Presets SHALL pass rule validation and resulting ID uniqueness checks before any mutation. Port ranges SHALL start above zero. Rule values SHALL exclude controls. Domains SHALL use nonempty hostname labels with valid letter, digit, and hyphen placement. Suffix wildcards SHALL be one leading `*.` before valid labels. DNS match validation SHALL apply the same label and control checks.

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
