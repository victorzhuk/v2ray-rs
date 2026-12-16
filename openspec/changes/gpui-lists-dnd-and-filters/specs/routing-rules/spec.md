# Spec Delta

## ADDED Requirements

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
