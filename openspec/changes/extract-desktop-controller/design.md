# Design

## Context

This extraction can proceed on GTK during the qualification hold. Stages 3 through 5 still require a passing qualification. The original GTK application kept `glib::SourceId`, Relm4 controllers, commit receipts, connection generations and `RuntimeConfigSnapshot` together in `crates/ui/src/app/mod.rs`. Keep the serialized writer in `workspace.rs` and backend supervision in `process::session`.

## Goals / Non-Goals

Run the same decision tests without initializing GTK or a display. Retain the public `run` and `WorkspaceStore` exports, command line, settings formats, dependency graph and GTK behavior. No general plugin interface, new crate, global event bus, protocol logic or GPUI dependency.

## Decisions

### Separate decisions from effects incrementally

Use private `crates/ui/src/desktop/` modules. A single owner processes typed inputs synchronously, updates plain Rust state and returns a small set of typed effects. Run asynchronous work outside that update. Keep sections small enough to test with a fake clock and recorded effect results.

| Layer | Owns | Must stay outside |
| --- | --- | --- |
| Desktop state | Current target and generation, health, pending cleanup, reconnect intent and budget, launched snapshot, draft provenance, save sequence and pending quit | Widget handles, I/O and a second mutable copy of every workspace collection |
| Effect runner | Existing session handle, Tokio timers and tasks, workspace receipts, probe jobs, tray snapshots and notification delivery | Layout, synchronous waits in event callbacks, new backend supervision |
| GTK adapter | `AppMsg` translation, window visibility, dialogs, focus, selection, split position, translated strings | Retry policy, persistence decisions, direct helper launches |
| Existing services | `WorkspaceStore` snapshots and single writer, config generation, `process::session`, subscriptions, geodata, logging, `ksni` | Toolkit callbacks or dependencies in headless crates |

Move one decision family at a time behind the existing Relm4 adapter. Retain page-local draft strings and focus. A page submits validated changes with identity and baseline. The controller schedules effects and reconciles results. Expose read models using existing `Arc` snapshots and small changes keyed by stable IDs. Avoid cloning whole profiles for log or latency updates.

### Delivery and lifetime

Keep one app-owned controller per instance and a long-lived Tokio context for service work. Inject the runtime handle into the runner. During extraction preserve the GTK runtime arrangement where required by Relm4. Do not block a UI callback, create runtimes per operation or send widgets across threads. Start consumers before producers, stop new actions during shutdown, drain accepted writes and cleanup, then shut down tray listeners and the runtime.

| Traffic | Delivery contract |
| --- | --- |
| Commands, save receipts, state transitions, cleanup, quit | Serialize decisions independently of painting. Drain the existing session stream continuously. Retain control completions until handled. Bound admission of new work, report saturation for rejectable actions and reserve stop/quit delivery. |
| View or tray state | Replace obsolete snapshots using latest-value delivery. Generate notifications from accepted transitions before coalescing. Keep the existing `TraySnapshot` consumer. |
| Logs and probe samples | Keep a 10,000-line UI tail and batch paint work. Coalesce probe values by source and node identity. Continue persistent logging separately. A slow view must never accumulate one callback per line. |
| Deferred work | Attach session or job generation and identity. Invalidate reconnect/debounce timers on supersession. An ignored stale UI result never cancels the owner's obligation to finish cleanup or account for a submitted write. |

### Preserve failure semantics

`SettingsBaseline` captures the committed state used by an editor. Compare it at commit, preserve service-owned fields such as `last_success` and track which successful edit supersedes an earlier failure. Wait for in-flight receipts as well as a flush barrier. A rejected edit must surface at its originating view or the main window if the view has gone. Do not roll back a newer editor using an older failure.

Keep retryable cleanup distinct from unverifiable ownership requiring operator recovery. Retain the journal and block connect until existing recovery rules permit it. Preserve quit priority over restart, the explicit repeated-signal force path and non-blocking repeated stop. Keep the normal exit decision outside widget destructors.

## Risks / Trade-offs

- A wholesale refactor risks an unreviewable state machine. Extract small transitions behind tests, then delete each old decision branch as it moves.
- Headless tests alone miss event loop starvation. Keep all 12 joined cases in `app/tests/lifecycle_recovery.rs` running under a required display alongside deterministic event-order tests.
- A new shared crate would change the canonical nine-crate dependency table and packaging. Private modules are sufficient for two adapters in one package.

## Migration Plan

Characterize the current GTK build, introduce the pure decisions incrementally, then drive the GTK shell exclusively through them. Compare synthetic event traces and persisted fixtures before and after each slice. On divergence revert that slice. No profile conversion or rollback writer is needed.

## GTK reference

The stage 1 hold applies to adopting GPUI and changing releases. Controller extraction proceeds separately on GTK with the existing compiler and nine-crate graph.

### Input inventory

| Source | Input and ownership |
| --- | --- |
| Window and tray | Connect by plan or node, toggle, disconnect, apply and restart, retry cleanup, recover TUN, ordinary quit. Close hides only with a registered tray and the minimize setting. Show window, preferences, config preview, view selection, confirmation and toast rendering stay with GTK. |
| Signals | SIGTERM, SIGINT and SIGHUP request quit. A repeated signal while exiting can force termination. |
| Session | State and metadata, health, DNS, grant, cleanup failure or operator recovery, degradation, pins and log batches belong to a connection generation. Toast and refresh offers originally arrived without that identity. TUN release and operator recovery complete separately. |
| Timers | Reconnect after five seconds with a generation and three-attempt budget. Flush a draft after 300 ms with dialog ID and revision. Closing preferences submits the pending edit. |
| Writer | Onboarding, preference edits, last success and reset carry a submission sequence. A barrier covers prior receipts and a pending draft. Routing writes and resets, subscriptions and manual nodes update the committed snapshots. |
| Other jobs | Active nodes, subscription refresh, probe results, geodata and config regeneration update their own views. A config completion can trigger one coalesced follow-up. |

### Joined cases

The required-display fixture in `app/tests/lifecycle_recovery.rs` uses temporary profiles, stub executables, a loopback listener, the real supervisor and the serialized writer. The tray watch exposes state. The fixture sends actions through the app and does not require a live desktop tray.

| Test | Boundary and observable result |
| --- | --- |
| `inline_domains_persist_and_apply_on_restart_alongside_hostlist` | GTK validates and reloads the field. The edit persists before restart. The session ID changes and the hostlist survives. |
| `malformed_inline_domains_require_confirmation_to_replace` | Cancel preserves malformed bytes. Confirm repairs the field and retains the hostlist. |
| `removing_last_inline_domain_restarts_without_domain_arguments` | Existing arguments survive until restart. The next session omits the removed domain. |
| `disconnect_cleanup_pending_retry_restores_then_quit_closes` | Cleanup blocks connect. Retry uses the same session and restores admission. |
| `quit_during_pending_cleanup_waits_for_the_same_retry` | Ordinary quit waits without a second cleanup attempt. |
| `quit_from_running_fail_once_keeps_the_window_until_retry` | Stop once, present recovery and close only after retry. |
| `a_held_quit_barrier_keeps_the_gtk_loop_responsive` | GTK processes an idle callback while the writer is paused. |
| `startup_error_after_successful_cleanup_stays_an_error` | A failed start with clean teardown retains the error without a recovery banner. |
| `rejected_keepalive_save_restores_network_row_and_allows_retry` | The row returns to the committed value and retry persists. |
| `stale_reopened_preferences_preserve_the_first_save_and_allow_retry` | A conflicting second baseline loses no committed edit. The row reconciles and retry succeeds. |
| `held_save_failure_during_quit_reports_unsaved_edits_and_keeps_the_window` | The late failure reports once and keeps the editor reachable. A later ordinary quit can close. |
| `stale_save_failure_does_not_roll_back_the_reopened_dialog` | Equal revisions from distinct dialogs cannot restore the wrong field. |

### Verification

The GTK baseline at `f09e961` passed the 12 cases above. The same 12 passed after extraction. The added `tray_stop_parks_cleanup_while_the_gtk_loop_is_paused` hides the window and stops GTK iteration after reaching Running. Tray Stop reaches the supervisor, the first removal fails and Connect stays blocked before the next GTK iteration. Once GTK resumes, quit shows the retry control. Retry closes the same session after the second removal.

The two reference cases in `app/tests/desktop_reference.rs` passed before and after rewiring. The direct-target trace checks the five-second timer, supersession, cleanup retry and exit. The delayed writer trace observes a barrier before a stale preference failure, verifies the concurrent subscription update and compares the saved settings bytes to the accepted edit in a second temporary profile.

| Check on Rust 1.93.1 | Result |
| --- | --- |
| `cargo test --locked -p v2ray-rs-ui -- desktop` without display variables | 33 passed, including reordered receipts, stale timers and suspended consumers. |
| `cargo test --locked -p v2ray-rs-process` without display variables | 417 passed, including repeated Stop and durable log capture under load. |
| `V2RAY_RS_REQUIRE_DISPLAY=1 xvfb-run -a dbus-run-session -- cargo test --locked -p v2ray-rs-ui` | 330 passed with the disposable GTK fixtures. |
| `cargo metadata --locked --no-deps --format-version 1` and the normal process dependency tree | Nine workspace members. No GTK, GPUI, HTTP client or gRPC client added to the process graph. |

The GTK adapter still delivers ordinary inputs on its event loop. The service runner drains the session stream and retains cleanup admission there even if GTK is paused. It can deliver an unambiguous tray Stop immediately. An older queued action or unobserved control event defers that Stop to preserve order. The tray inbox reserves Stop and Quit alongside eight ordinary requests. Probe admission allows 32 active or completed jobs until the view takes the results. Background probes continue in batches as slots become available.
