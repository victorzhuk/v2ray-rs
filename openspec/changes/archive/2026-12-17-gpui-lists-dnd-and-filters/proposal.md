# Proposal

## Why

The GPUI Routing preferences page and main Subscriptions view lack pointer drag-and-drop reordering even though `ui-drag-and-drop` requires it, routing rules are rendered flat without preset grouping or safe confirmed clear-all controls, and users have no quick toggle to filter subscription items down to enabled or reachable nodes.

## What Changes

- Display consecutive rules with the same group under one header. Preserve stored priority even when a preset appears in several runs.
- Remove a named preset's rules across all its runs. Show the total affected count.
- Move the full-list clear action onto the `Routing Rules` section header with an inline confirmation step (`Clear All` -> confirm/cancel) so users can drop the entire routing rule list intentionally without accidental single-click data loss in the Presets card.
- Wire GPUI pointer drag-and-drop (`on_drag`, `on_drop`, visual drop indicators) alongside keyboard/button reorder controls for:
  - Move individual rules within a run or move one contiguous run by its header.
  - Subscriptions in the main workspace list.
  - Nodes within a single subscription (rejecting cross-subscription drops without mutating either list) and manual nodes.
- Disable pointer and keyboard moves for sources and nodes while either filter is active.
- Add a 3-way filter pill (`All` / `Enabled` / `Reachable`) in the main workspace toolbar next to `Filter nodes...`, applying to expanded subscription items and manual nodes (tracking manual node ping latency in `ShellState` so `Reachable` behaves consistently across both tabs).

## Capabilities

### New Capabilities

### Modified Capabilities

- `routing-rules`: Add preset-grouped display with per-group removal and a confirmed Clear All action on the Routing Rules header.
- `ui-drag-and-drop`: Define moves within and between runs and guard filtered lists across input methods.
- `ui-lists`: Add the main-window 3-way filter pill (`All` / `Enabled` / `Reachable`) alongside text search for subscription items and manual nodes.

## Impact

- `crates/core/src/models/routing.rs`: Remove a named preset across runs and move one contiguous run while preserving relative rule order.
- `crates/ui/src/gpui_app/preferences.rs`: Grouped routing rule rendering, per-group remove, confirmed `Clear All` header control, and GPUI drag-and-drop handlers for rules and groups.
- `crates/ui/src/gpui_app/shell.rs` and `crates/ui/src/gpui_app/live.rs`: Subscription and node drag-and-drop handlers, `NodeFilterMode` (`All` / `Enabled` / `Reachable`) toolbar pill, manual node latency tracking in `ShellState`, and filtered-drag disable guard.
- `crates/ui/src/gpui_app/workflows.rs`: Extend tests to cover preset removal, run moves, within-run moves, and filter-mode predicates.
