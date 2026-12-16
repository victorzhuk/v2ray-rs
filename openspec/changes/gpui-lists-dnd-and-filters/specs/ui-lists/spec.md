# Spec Delta

## ADDED Requirements

### Requirement: Workspace toolbar filters items by status
GPUI SHALL combine text search with All, Enabled or Reachable across both tabs.
Enabled SHALL match the node's enabled flag. Reachable SHALL match any current TCP latency, Real Delay or available verdict.
Subscription counts SHALL reflect the full list.

#### Scenario: Enabled filter hides disabled subscription nodes
- **WHEN** a subscription has 7 enabled nodes and 24 disabled nodes and the user selects `Enabled` in the workspace toolbar
- **THEN** expanding that subscription SHALL display only the 7 enabled nodes while the header continues to show `7/31`

#### Scenario: Reachable filter shows only probed reachable nodes
- **WHEN** a subscription contains nodes with latency samples or passing availability verdicts alongside untested or unreachable nodes and the user selects `Reachable`
- **THEN** only nodes with a recorded TCP latency, Real Delay, or passing availability verdict SHALL be displayed

#### Scenario: Status filter combines with text search
- **WHEN** the user selects `Enabled` and types `"Germany"` into `Filter nodes...`
- **THEN** only enabled nodes matching `"Germany"` SHALL be shown

#### Scenario: Status filter applies to Manual Nodes tab
- **WHEN** the user switches to the `Nodes` tab with `Enabled` or `Reachable` selected
- **THEN** only manual nodes satisfying the active status filter (and any search query) SHALL be displayed

#### Scenario: A failed measurement replaces a prior success
- **WHEN** the last TCP probe fails after a successful probe
- **THEN** TCP alone SHALL no longer qualify that node, including after restart
- **AND** an independent Real Delay sample or available verdict SHALL still qualify it

#### Scenario: A removed node returns a late result
- **WHEN** a delayed result arrives after removal and another node has the same label
- **THEN** the replacement SHALL NOT inherit the result
