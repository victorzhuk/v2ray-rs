## Purpose

Let users create, edit, delete, reorder, validate, and autocomplete routing rules using GeoData.

## Requirements

### Requirement: Create routing rules
The system SHALL allow users to create routing rules specifying a match condition and an action.

#### Scenario: Create GeoIP rule
- **WHEN** the user creates a rule with match "GeoIP: RU" and action "direct"
- **THEN** the system SHALL store the rule and include it in config generation

#### Scenario: Create domain pattern rule
- **WHEN** the user creates a rule with match "domain: *.google.com" and action "proxy"
- **THEN** the system SHALL store the rule matching all google.com subdomains

#### Scenario: Create IP CIDR rule
- **WHEN** the user creates a rule with match "IP: 192.168.0.0/16" and action "direct"
- **THEN** the system SHALL store the rule matching the local network range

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

### Requirement: Rule ordering and priority
The system SHALL maintain an ordered list of routing rules, where rules are evaluated from highest to lowest priority. Users SHALL be able to reorder rules.

#### Scenario: Reorder rules
- **WHEN** the user moves a rule from position 5 to position 1
- **THEN** that rule SHALL be evaluated before all others that were previously ahead of it

#### Scenario: First match wins
- **WHEN** traffic matches multiple rules
- **THEN** the first matching rule (highest priority) SHALL determine the action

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

### Requirement: Predefined rule templates
The system SHALL support both built-in presets and user-defined custom presets.

#### Scenario: Save a custom preset
- **WHEN** the user saves the current routing rules as a named preset
- **THEN** the preset SHALL be persisted and available for later application

#### Scenario: Delete a custom preset
- **WHEN** the user deletes a saved custom preset
- **THEN** it SHALL be removed from persisted storage without affecting built-in presets

### Requirement: GeoData autocomplete in rule input
The rule editor SHALL provide autocomplete for both GeoIP and GeoSite values using the current backend's geodata index.

#### Scenario: GeoIP autocomplete normalizes uppercase
- **WHEN** the user types `r` in a GeoIP field
- **THEN** the system suggests uppercase country codes such as `RU` and stores the selected value in uppercase

#### Scenario: GeoSite autocomplete normalizes lowercase
- **WHEN** the user types `goo` in a GeoSite field
- **THEN** the system suggests lowercase categories such as `google` and stores the selected value in lowercase

### Requirement: Keyword rules reject wildcards
The system SHALL reject a domain keyword rule whose value contains `*`, with an error stating that a keyword is a plain substring and pointing users to the Domain rule type for wildcard suffixes. Rules already stored with such a keyword SHALL load without error and SHALL NOT be rewritten automatically. The routing rule list SHALL mark each stored invalid rule with error styling and use the validation message as its subtitle until the user edits or deletes it.

#### Scenario: Wildcard keyword rejected on save
- **WHEN** the user creates or edits a rule with match `Domain Keyword: *.ru`
- **THEN** the system SHALL reject the rule and SHALL NOT persist it

#### Scenario: Stored wildcard keyword surfaced
- **WHEN** stored routing rules contain a keyword rule `*.ru` from an earlier version
- **THEN** the rules SHALL load, the stored value SHALL stay `*.ru`, and its row SHALL show the validation error as its subtitle

#### Scenario: Plain keyword accepted
- **WHEN** the user creates a rule with match `Domain Keyword: sina`
- **THEN** the system SHALL store the rule

### Requirement: Full-domain rules reject wildcards
The system SHALL reject a full-domain routing rule whose value contains `*`, with an error stating that full-domain rules match an exact host and pointing users to suffix domain rules for wildcards. Rules already stored with `*` SHALL load without error and SHALL NOT be rewritten automatically. The routing rule list SHALL mark each stored invalid rule with error styling and show the validation message as its subtitle until the user edits or deletes it.

#### Scenario: Wildcard full-domain rule rejected on save
- **WHEN** the user creates or edits a routing rule with match `Domain Full: *.example.com`
- **THEN** the system SHALL reject the rule with a wildcard error and SHALL NOT persist it

#### Scenario: Stored wildcard full-domain rule surfaced on load
- **WHEN** stored routing rules contain a full-domain rule `*.example.com`
- **THEN** the rules SHALL load with `*.example.com` unchanged and its row SHALL show the validation error as its subtitle

#### Scenario: Exact hostname accepted in full-domain rule
- **WHEN** the user creates a routing rule with match `Domain Full: api.example.com`
- **THEN** the system SHALL store the rule

### Requirement: Routing rules are grouped by preset with per-group removal
GPUI SHALL display consecutive rules with the same group as one run in stored priority order.
Each named header SHALL show the total number of rules its Remove action deletes across all runs.
Ungrouped rules SHALL use the "Custom Rules" label without a preset removal action.

#### Scenario: Interleaved presets retain priority
- **WHEN** the stored order is A1, B1, A2
- **THEN** the page SHALL show three runs in that order without writing any changes
- **AND** removing preset A from either header SHALL remove exactly A1 and A2 and preserve B1 and the saved preset

#### Scenario: Preset rules appear under a named group header
- **WHEN** the user applies the `"RU Bypass"` preset and adds a custom domain rule
- **THEN** the Routing Rules section SHALL display a `"RU Bypass"` group containing the preset's rules and a `"Custom Rules"` group containing the custom rule

#### Scenario: Removing a preset group drops only its rules
- **WHEN** the user activates Remove on the `"RU Bypass"` group while custom rules also exist
- **THEN** all rules with `group == Some("RU Bypass")` SHALL be removed, custom rules SHALL remain intact, and the updated rule set SHALL be persisted

### Requirement: Routing rules header provides confirmed Clear All
GPUI SHALL require inline confirmation on the Routing Rules header before clearing all rules.
An empty list SHALL disable Clear All.

#### Scenario: Confirmation expires
- **WHEN** the list changes, the user switches sections or Preferences closes during confirmation
- **THEN** the previous confirmation SHALL no longer authorize clearing any rules

#### Scenario: Clear All requires confirmation before dropping rules
- **WHEN** the user clicks `Clear All` on the `Routing Rules` header
- **THEN** the header SHALL present inline Confirm and Cancel actions without mutating the rule list yet

#### Scenario: Confirming Clear All removes all rules and persists
- **WHEN** the user clicks Confirm after initiating `Clear All`
- **THEN** all routing rules SHALL be removed, the empty `RoutingRuleSet` SHALL be persisted, and the confirmation state SHALL reset

#### Scenario: Cancelling Clear All preserves existing rules
- **WHEN** the user clicks Cancel after initiating `Clear All`
- **THEN** all routing rules SHALL remain unchanged and the header SHALL return to its default `Clear All` button

### Requirement: Routing edits publish only after commit
The routing manager SHALL apply an edit to an isolated candidate state. It SHALL publish that state only when the write commits. A rejected edit SHALL leave both saved and published rules unchanged.

#### Scenario: Routing write is rejected
- **WHEN** a rule edit cannot replace the saved file
- **THEN** the manager SHALL report the failure and continue to use the previously committed rules
