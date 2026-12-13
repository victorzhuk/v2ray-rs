## Purpose

Enable drag-and-drop reordering of subscriptions, subscription nodes, and routing rules.

## Requirements

### Requirement: Drag-and-Drop List Reordering
The system SHALL support drag-and-drop and keyboard reordering of routing rules, subscriptions and nodes within a subscription. Each operation SHALL use the current collection and stable item identity or reject a stale target. A failed write SHALL produce visible feedback and reconcile with committed order without reverting newer edits.

#### Scenario: Drag subscription to reorder sources
- **WHEN** a user drags a subscription row to a new position
- **THEN** the subscription order SHALL update immediately and persist

#### Scenario: Drag node within a subscription
- **WHEN** a user drags a node row within a subscription
- **THEN** the node order SHALL update immediately and persist

#### Scenario: Move a rule without a pointer
- **WHEN** the user invokes Move Up on the second routing rule using the keyboard
- **THEN** the rule SHALL take first priority, retain focus and preserve the same metadata and persisted ordering as a drag

#### Scenario: A drag is invalidated
- **WHEN** a dragged node is dropped into another subscription or its original target disappears during refresh
- **THEN** the client SHALL reject the drop without mutating either list

#### Scenario: A move cannot be saved
- **WHEN** the latest submitted move fails to persist
- **THEN** the client SHALL show the error and restore the committed order unless a newer edit is already pending
