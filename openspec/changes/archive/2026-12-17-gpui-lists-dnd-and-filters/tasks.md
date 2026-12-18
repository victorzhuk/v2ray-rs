# Tasks

## 1. Routing priority

- [x] 1.1 In `RoutingRuleSet`, move a row within a run or one whole run by stable IDs. Remove named presets across runs. Test interleaved labels, both directions, stale IDs and unchanged metadata.
- [x] 1.2 Render runs in stored order with exact removal counts. Replace Clear Rules with confirmed Clear All. Verify cancel, empty state, edit invalidation, tab switch and close.
- [x] 1.3 Exercise pointer and keyboard moves in GPUI. Verify focus, saved order after reload and first-match behavior for overlapping rules.

## 2. Sources and nodes

- [x] 2.1 Add All, Enabled and Reachable to both tabs. Verify combined search, expansion and full counts. Hydrate manual latency and verdicts. Test success followed by failure and restart, independent signals and stale probes.
- [x] 2.2 Support subscription, same-subscription node and manual node moves. Verify filtered keyboard and pointer rejection, filter changes during drag, refresh, cross-owner rejection and nested button clicks.

## 3. Persistence and acceptance

- [x] 3.1 Connect revision-aware save results in `live.rs` for each collection. Exercise failed writes, closed channels and two pending edits. Verify committed order, error feedback and preview after recovery.
- [x] 3.2 Run GPUI interactions on disposable profiles, then workspace tests and all-targets Clippy with warnings denied. Bound each command to 20 minutes, two build jobs and two test threads.
