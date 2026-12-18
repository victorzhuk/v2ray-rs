# Design

## Context

Routing uses first match. Grouping all matching labels together can show a different winner than the backend selects.
The GPUI shell saves whole collections through callbacks in `live.rs`. A notice alone cannot restore a failed move.

## Goals / Non-Goals

Support pointer and keyboard moves with identical results. Keep serialized formats, GTK and subscription membership unchanged.

## Decisions

### Preserve priority

Render maximal contiguous runs of equal `rule.group` in stored order. Display `None` as "Custom Rules".
Keep it distinct from a named preset with that text. Never regroup on load or render.

Identify a run by its ordered rule IDs and collection revision. Revalidate both runs before moving.
Move a single row only within its current run. Move the entire source run before the target when moving up, after it when moving down.
Apply the same direction convention to rows. Preserve all other relative order and metadata.
Recompute runs after each change. Adjacent equal groups now share a header without a second write.

Remove by exact preset name across all runs. Show the total number of matching rules. Leave the preset definition intact.
Disable Clear All when empty. Bind confirmation to the current list revision. Cancel on any edit, tab switch or close.

### Reorder and persist

Use stable IDs, owner identity and the collection revision at drag start. Validate again at drop.
Give rows and run headers separate grips, visible drop targets and keyboard moves. Keep focus on the moved item.
Nested actions never start drags. Reject missing, stale, self and cross-owner targets without saving.

Serialize submissions per collection. Associate completion with the submitted revision and snapshot.
Advance the committed order only on successful persistence. Report write and channel errors.
Restore the last committed state on latest failure. Preserve newer pending edits when an older operation fails.
Reconcile preview and restart indicators with the resulting state.

### Filter sources and nodes

Combine trimmed search text and status with AND. Keep the existing subscription name search and full enabled/total counts.
Disable all source and node moves while either filter is active. Check again at drop and keyboard invocation.
Keep the selected mode across tabs. Filtering never changes saved order or expansion state.

Use `ConnectionNodeRef` for samples. Hydrate manual and subscription results from the warm snapshot.
A successful TCP or Real Delay measurement or any available verdict qualifies independently.
A failed measurement clears only its own signal in memory and persisted samples. Ignore results for removed or replaced nodes.
Show manual latency when available.

## Risks / Trade-offs

Repeated headers preserve evaluation order. Show the affected count on each preset removal action to distinguish its scope from a run move.
Exercise delayed writes and refresh during drag through production callbacks. Pure workflow tests cannot establish that wiring.
