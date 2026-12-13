# Tasks

## 1. Shared controls and onboarding

- [x] 1.1 Confirm the shell report and create a parity ledger from design.md. For each workflow list the canonical scenario, GTK reference, GPUI test and remaining gap. Mark the known Discard discrepancy explicitly.
- [x] 1.2 Implement input, menu, validation and modal primitives with view-local draft revisions and disposable observers. Verify keyboard traversal, IME, paste, focus return, inline errors, screen reader names and EN/RU catalog coverage.
- [x] 1.3 Port first-run detection, single-choice selection, import or skip and completion. Test missing backend, prefixed URL, existing profile, failed save and preservation of preloaded settings.

## 2. Source management

- [x] 2.1 Render virtualized sources and manual nodes. Test duplicate labels, recycling, expansion, scroll anchors, latest latency and egress, active-node badge and bounded row count against the large fixture.
- [x] 2.2 Port file and URL imports, refresh, imported-profile consent, enable, rename and delete. Verify cancelled file selection, mixed valid and invalid data, scheduled failures and identity preservation across refresh.
- [x] 2.3 Port all four manual node editors and direct Connect actions. Verify unchanged hidden metadata, invalid submissions, backend-specific notes, disabled nodes, removal of an active target and strategy fallback.
- [x] 2.4 Route pointer and keyboard moves through the same command. Test cross-subscription rejection, stale drops during refresh, committed order after restart and reconciliation after a failed save.
- [x] 2.5 Bind TCP, Real Delay, egress and availability jobs. Exercise sorting, scheduled updates, cancellation, stale backend results, timeouts, TUN restrictions and restart from persisted samples using bounded fixtures.

## 3. Preferences and preview

- [x] 3.1 Port System and diagnostics. Verify language restart notice, tray updates, notification settings, log-level applicability, privacy and failure-streak behavior.
- [x] 3.2 Port Network settings. Test address Apply and Enter, conflicting ports, stale path validation, preset synchronization and keepalive values at 0, 600, 601, 32767 and 32768 with rejection and retry.
- [x] 3.3 Port Routing with presets, autocomplete and priority moves. Check group and target preservation, keyboard reorder, invalid stored rows, confirmed reset and failed-write rollback.
- [x] 3.4 Port DNS servers, presets, matchers, hosts, advanced fields and Effective DNS. Assert one write per action, exact pair deletion, preserved unset ports and recomputation after routing, backend or node changes.
- [x] 3.5 Port TUN confirmations, capability display and bypass form. Compare argument vectors with GTK fixtures and test malformed input, cancellation, delayed probes, receipt mismatches and rejected toggles using stubs.
- [x] 3.6 Port Anti-DPI Preferences through the existing models. Verify malformed inline-list confirmation, duplicate and blank handling, unchanged hostlist files, helper gating and deferred restart.
- [x] 3.7 Implement token-scoped preview reads and redaction. Race refresh, mask, path switch and close/reopen. Verify malformed and missing files, accessible text and path-only copy using synthetic credentials.

## 4. Integrate and unlock the alternate frontend

- [x] 4.1 Exercise connected edits and Apply & Restart, including failed writes and retained direct targets. Verify Discard with confirmation, concurrent changes, failed receipts and preservation of unrelated settings and running sessions.
- [x] 4.2 Run all 12 joined lifecycle cases through both adapters with real event loops and controlled services. Check logs, tray state, helper call counts, owner identity and retry behavior. Require failures on absent displays.
- [x] 4.3 Run the complete workflow ledger in both locales, repeat keyboard and accessibility checks, then save and reopen the same disposable fixture sequentially with GTK, GPUI and GTK. Compare stable IDs and untouched data.
- [x] 4.4 After the ledger passes, enable the GPUI-only production entry, document the build command, and rerun required-display tests with `--no-default-features --features gpui-ui,geodata-fetch`. Verify ordinary builds and release jobs still select GTK.
