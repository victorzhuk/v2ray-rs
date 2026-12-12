# Tasks

## 1. Capture the reference

- [x] 1.1 Record the approved GTK extraction during the qualification hold and inventory `AppMsg`, tray, timer and writer inputs. Map the 12 joined lifecycle tests to the decision or adapter each exercises and run them under a required display.
- [x] 1.2 Add synthetic session, timer and delayed writer fixtures. Verify the reference sequences for direct connect, failed cleanup, stale save, reconnect and quit without real profiles or privileged commands.

## 2. Extract by decision family

- [x] 2.1 Move state projection, health, notifications and identity checks behind plain desktop inputs. Replay coalesced snapshots and obsolete session events and assert exact notifications, state and tray actions.
- [x] 2.2 Move connect, stop, direct-target selection, restart and reconnect decisions from `app/session_bridge.rs` and `app/mod.rs`. Test cancellation during Starting, stale timers and the existing retry budget with a fake clock.
- [x] 2.3 Extract commit sequencing, debounce and snapshot reconciliation while retaining the single `WorkspaceStore` writer. Test concurrent refresh, previous success metadata, corrupt-store resets and out-of-order receipts from reopened dialogs.
- [x] 2.4 Move quit, pending cleanup and recovery decisions behind the same inputs. Inject late save failures, quit during restart and repeated stop requests. Assert a live retry path, retained evidence, no unintended reconnect and one terminal shutdown.
- [x] 2.5 Wire the service runner through the existing GTK adapter, independently of paint scheduling. Stress a suspended view with log and probe bursts. Check bounded view work, prompt stop acknowledgement, durable logs and complete receipt delivery.

## 3. Prove equivalence

- [x] 3.1 Document ownership and runtime lifetime in `docs/ARCHITECTURE.md`. Check `cargo metadata --no-deps` against the nine-crate graph and confirm the decision modules contain no toolkit imports.
- [x] 3.2 Run `cargo test --locked -p v2ray-rs-ui -- desktop` with no display and `cargo test --locked -p v2ray-rs-process`. Assert the new transition tests actually ran and the headless process graph remains GUI-free.
- [x] 3.3 Run `V2RAY_RS_REQUIRE_DISPLAY=1 xvfb-run -a dbus-run-session -- cargo test --locked -p v2ray-rs-ui` with the CI fixtures. Compare the joined cases, fixture bytes and event traces against the reference before removing superseded branches.
