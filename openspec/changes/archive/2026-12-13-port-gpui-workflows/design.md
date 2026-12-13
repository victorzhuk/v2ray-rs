# Design

## Context

Stage 3 provides an isolated shell and the shared decision layer. The production GTK client remains the default. Most work now lives in `subscriptions/`, `nodes.rs`, `preferences/`, `wizard.rs` and `config_preview.rs`. Use the existing services, validators, persistence methods and translations as the source of behavior. The GUI is a client of those APIs.

## Goals / Non-Goals

Deliver a complete opt-in GPUI build. Preserve behavior observable in current files, session events and unchanged canonical specs. Avoid a field-by-field translation of GTK callbacks, a parallel data store, renderer-specific disk formats and new network or privilege behavior. Publishing and retiring GTK belong to stage 5.

## Decisions

### Port one complete workflow at a time

For each row, exercise the same synthetic inputs and assert visible actions, resulting state, emitted effects and durable data. Use isolated paths, fake helper outcomes and controlled backend fixtures. Keep unrelated unavailable operations disabled in the preview until the entire matrix passes.

| Slice and existing contracts | Port and verify |
| --- | --- |
| Wizard, `onboarding-wizard`, `backend-detection` | First-run vs existing profile, welcome, single backend choice, install guidance, optional import, URL prefix stripping, finish and retry after failed persistence. Preserve preloaded settings and refresh both sources. |
| `subscription-import`, `subscription-update` | URL and file sources, portal cancellation, rename, delete confirmation, partial failures, manual and scheduled refresh, imported profile consent, enable-all, per-node toggles, sorting and identity reconciliation. Keep fetch bounds and import rejection in the service. |
| `single-connection-management`, `connection-auto-resolve` | All four node forms, hidden transport metadata, backend applicability, duplicate names, direct Connect, disabled actions, strategy selection, started target and fallback notice. |
| `background-latency-testing`, `real-delay-latency-test`, `real-delay-capability-reset`, `geo-availability-probe` | Persisted values, manual and scheduled TCP, Real Delay, egress, availability results, progress, timeout, cancellation, sort and invalidation on backend switch. Preserve TUN restrictions and existing probe limits. |
| System, `diagnostic-logs`, `system-tray` | EN/RU and restart notice, tray and notification toggles, backend log level, connection logging applicability, first-failure toast and recovery, existing log privacy. |
| Network, `network-preferences-ui` | Backend and path validation, listen address, distinct proxy ports, timers, Real Delay presets, timeout and ranking. Check saved keepalive above the normal range and failed-write rollback. |
| Routing, `routing-rules`, `geodata-management` | Rule metadata and priority, presets, autocomplete, invalid stored rules, reset and failed saves. Recompute previews only from committed snapshots where required. |
| DNS, `dns-preferences-ui`, `dns-provider-presets` | Provider presets, servers, default ports, detours, matchers, exact host pairs, FakeIP, downgrade notes and Effective DNS from `ResolvedDnsPlan` after dependent changes. |
| TUN and Anti-DPI Preferences | Existing capability states, unavailable actions, verified grant outcomes, cancellation, exclusions, bypass input validation, warnings, strategy and inline domain validation, hostlist preservation and malformed data confirmation. Preserve the existing helper boundary. |
| `config-preview` | Read the active file, mask by default, reveal only on user action, refresh the same path, copy only its path, handle absent and malformed files and ignore late reads. |
| Connected edits, `ui-chrome`, `process-lifecycle` | Edit without interruption, detect divergence, restart through the existing barrier, keep a direct target when valid and show fallback otherwise. Keep recovery and quit behavior identical to the shared controller. |

### Stable identity and bounded updates

Flatten only expanded subscriptions into visible rows keyed by subscription UUID, `ConnectionNodeRef` or rule UUID. Do not retain expansion, edits, drag state or focus by array index. Capture the source, item, target and collection revision for a move. Resolve against the latest snapshot on drop, cancel an invalid move and use the same path for Move Up/Down. Keep row rendering proportional to the viewport plus a bounded overscan. Handle variable heights, wrapping, keyboard reveal and focus for off-screen rows. Restore scroll anchors after mutations. Sorting and refresh invalidate obsolete probe work by identity and generation.

### Drafts, sensitive data and races

Use toolkit-owned input buffers for incomplete text and share typed validators. Before hiding, retain unsaved drafts in application-owned memory only and remask sensitive fields on restore. Separate programmatic refresh from user submission. Preserve intentional draft text on validation errors and restore committed values for failed auto-saves only when the rejected revision is current. Release observers on close. Guard every late file selection, validation, grant and read against its originating identity.

In `config_preview.rs`, `SetPath` currently sends `Refresh`, which sets the preserve flag again. Replace that ambiguous sequence with distinct open, change-file and refresh intents plus a request token. Clear prior plaintext immediately on path change. Apply the current reveal choice on completion. Use the core redactor and test both visible and accessible text. Never send secrets to logs, test snapshots or clipboard actions intended for paths.

Preserve the current argument splitting contract with reference fixtures from `glib::shell_parse_argv`. Include quotes, escaped spaces, empty arguments, malformed input and literal metacharacters. A small compatible parser dependency is preferable to a shell. Retain a narrow GLib parsing dependency if compatibility cannot be established otherwise and account for it in packaging. No shell evaluation.

### Resolve drift explicitly

The shipped GTK banner exposes Apply & Restart, while canonical `ui-chrome` also requires Discard for manual nodes and runtime changes. Treat the latter as a gap in the reference implementation. In GPUI show the affected categories before confirmation. Use `RuntimeConfigSnapshot` and the serialized writer to restore only the confirmed runtime changes. Preserve unrelated preferences, service metadata and subsequent refreshes. Recheck revisions after confirmation, refuse conflicting writes, and reconcile each receipt. Keep the banner and report any failed or partial restore. Never reset a profile to emulate Discard.

## Risks / Trade-offs

- A GPUI test can bypass the real async boundary. Run the existing 12 lifecycle cases through shared fixtures and both real desktop adapters. Replace the thread-local test injection in `connection.rs` with test-only per-instance injection if the spawning thread changes. Keep the production path closed to injected services.
- Accessible editing and IME behavior can differ across controls. Require keyboard and Orca verification for the actual forms. Do not inherit the stage 1 verdict automatically.
- Parallel development can leave GTK and GPUI out of sync. Each new user workflow during the transition must have shared acceptance coverage before switching the default.

## Migration Plan

Build the real adapter through an isolated integration entry first. Once the matrix and sequential profile tests pass, enable the normal GPUI-only `run()` entry with `cargo build --locked -p v2ray-rs-ui --no-default-features --features gpui-ui,geodata-fetch`. Retain the fixture driver under tests. Keep the GTK default and prevent publication on any unresolved delta. A failed trial returns to the GTK artifact after clean shutdown with the same files.
