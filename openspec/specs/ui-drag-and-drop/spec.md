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

### Requirement: Routing moves preserve contiguous priority runs
GPUI SHALL support keyboard and pointer moves within a run and moves of one complete run.
The moved item SHALL retain focus and its metadata. Both methods SHALL persist the same priority order.

#### Scenario: Move only the selected run
- **WHEN** the user moves the first run of A1, A2, B1, A3 down one position
- **THEN** the saved order SHALL be B1, A1, A2, A3
- **AND** the adjacent A rules SHALL share one header after reload

#### Scenario: Same label in a different run
- **WHEN** the user drops A1 on A2 in A1, B1, A2
- **THEN** the operation SHALL leave the list unchanged without submitting a write

#### Scenario: A refresh changes the run during a drag
- **WHEN** a run gains a member before drop
- **THEN** GPUI SHALL reject the stale move even if the first rule still exists

### Requirement: Filtered lists prevent hidden moves
GPUI SHALL disable pointer and keyboard reordering of subscriptions, subscription nodes and manual nodes while trimmed search text is nonempty or status differs from All.

#### Scenario: A filter changes during drag
- **WHEN** a user starts dragging a node and selects Enabled before dropping it
- **THEN** the order SHALL remain unchanged and no write SHALL occur

#### Scenario: A keyboard move would cross a hidden item
- **WHEN** text search hides a subscription or Reachable hides a manual node
- **THEN** keyboard and button moves SHALL remain disabled until both filters clear

### Requirement: GPUI list moves survive asynchronous saves
GPUI SHALL apply the same identity, error recovery and keyboard guarantees to manual nodes and routing runs as to subscription moves.

#### Scenario: Manual nodes with identical names
- **WHEN** the user moves one manual node past another with the same label
- **THEN** the intended IDs SHALL appear in the new order after reopening the workspace

#### Scenario: Two moves fail
- **WHEN** an earlier save fails while a newer move is pending
- **THEN** GPUI SHALL report the error and preserve the newer move
- **AND** if that save also fails, GPUI SHALL restore the last successfully saved order
