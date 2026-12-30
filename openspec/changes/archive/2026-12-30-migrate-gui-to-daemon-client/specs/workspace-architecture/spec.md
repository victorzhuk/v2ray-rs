## RENAMED Requirements

- FROM: `### Requirement: Eleven-crate workspace DAG and pure core state types`
- TO: `### Requirement: Workspace crate DAG and pure core state types`

## MODIFIED Requirements

### Requirement: Workspace crate DAG and pure core state types
The workspace SHALL maintain twelve crates: `core`, `tun-session`, `netctl`, `run`, `antidpi`, `subscription`, `process`, `tray`, `protocol`, `daemon`, `cli`, and `ui`. Direct normal Cargo dependencies SHALL match the table below. Executing a helper SHALL NOT imply a Cargo dependency on it. `netctl` SHALL depend on `core` only for tests, `ui` SHALL talk to `daemon` solely via `protocol` without `process` or `subscription` deps, and minimal crates SHALL avoid `tokio` `full`.

#### Scenario: Direct workspace dependencies match the graph
- **WHEN** the workspace Cargo dependencies are inspected
- **THEN** the direct normal dependencies SHALL match this graph:

| Crate | Direct normal workspace dependencies |
|---|---|
| `ui` | `core`, `protocol`, `tray` |
| `cli` | `core`, `protocol` |
| `daemon` | `core`, `process`, `subscription`, `protocol` |
| `subscription` | `core`, `process` |
| `process`, `tray`, `protocol` | `core` |
| `core`, `netctl`, `antidpi` | `tun-session` |
| `run`, `tun-session` | none |

#### Scenario: UI crate compiles without process or subscription runtime dependencies
- **WHEN** `cargo metadata --no-deps` is inspected for `v2ray-rs-ui`
- **THEN** `v2ray-rs-ui` SHALL depend on `v2ray-rs-core`, `v2ray-rs-protocol`, and `v2ray-rs-tray`
- **AND** it SHALL NOT list `v2ray-rs-process` or `v2ray-rs-subscription` as normal dependencies

#### Scenario: Feature isolation survives the daemon migration
- **WHEN** CI checks default, GTK-only and headless builds
- **THEN** it SHALL run locked Clippy and all-target checks for each selection
- **AND** GTK-only and headless tests SHALL exclude GPUI development dependencies
- **AND** only GTK builds SHALL enable the direct UI dependency on `ipnet`
- **AND** process and subscription manifests SHALL omit unused and duplicate dependencies

#### Scenario: Core integration tests execute without test-utils
- **WHEN** `cargo test -p v2ray-rs-core` runs
- **THEN** `dns_suffix_heal` and `routing_rules_wildcard_roundtrip` SHALL compile and execute their tests instead of reporting 0 tests

#### Scenario: Privileged netctl avoids tokio full features
- **WHEN** Cargo resolves features for `v2ray-rs-netctl`
- **THEN** only required `tokio` features (`rt`, `macros`, `net`) SHALL be enabled, excluding `rt-multi-thread`, `fs`, `process`, and `signal`

#### Scenario: Tray crate compiles without process crate dependency
- **WHEN** the workspace dependency graph is inspected via `cargo metadata --no-deps`
- **THEN** `v2ray-rs-tray` SHALL depend on `v2ray-rs-core` and SHALL NOT list `v2ray-rs-process` as a dependency

#### Scenario: Antidpi crate stays an external binary with no reverse Cargo dependents
- **WHEN** `cargo metadata --no-deps` is inspected
- **THEN** no workspace crate SHALL list `v2ray-rs-antidpi` as a Cargo dependency

#### Scenario: Existing process imports remain compatible
- **WHEN** a downstream crate imports previously public process state or log types from `v2ray-rs-process`
- **THEN** those paths SHALL resolve to the corresponding core types without caller changes

### Requirement: One desktop decision owner per running instance
One ordered controller in `v2ray-rsd` SHALL own workspace, session, probe, timer, and recovery decisions across GPUI, GTK4, and CLI clients, while one thin UI adapter in `v2ray-rs` SHALL project daemon snapshots and own local window, tray, theme, and activation inputs. Stale events SHALL be rejected, startup recovery SHALL gate connects, and logs, probes, and queued activation SHALL stay bounded.

#### Scenario: GPUI node switch stops the running session before spawning a replacement
- **WHEN** the user clicks Connect on another node while a session is active in `v2ray-rsd`
- **THEN** `v2ray-rsd` SHALL stop the active session first and spawn the replacement only after the active session reports a terminal state
- **AND** dropping a `SessionHandle` without sending `Stop` SHALL NOT occur

#### Scenario: Queued connect during Stopping clears stale targets and cancels on Disconnect
- **WHEN** a user switches to node A (entering `Stopping`), queues node B, and then clicks Disconnect
- **THEN** storing node B SHALL clear the stale pending target for node A
- **AND** Disconnect SHALL clear the queued node B connect so no reconnect occurs on `Stopped`

#### Scenario: Superseded session reports a late failure
- **WHEN** an older session reports a late failure, reconnect timeout, or terminal event
- **THEN** the current target and budget SHALL remain unchanged and no side effect SHALL run

#### Scenario: Tray stop obeys the same gate as desktop stop
- **WHEN** a tray Disconnect arrives during a restart flush, pending cleanup, or pending target switch
- **THEN** the client SHALL forward Disconnect under the same daemon gate and refuse premature stop
- **AND** `TraySnapshot` SHALL mark `cleanup_pending` whenever a foreign TUN owner blocks start

#### Scenario: Panicked or aborted probe releases its slot
- **WHEN** a probe job admitted under `ProbeResults` in `v2ray-rsd` panics or is cancelled before calling `finish`
- **THEN** its slot and `(source, kind)` lock SHALL be released so future probes are not wedged

#### Scenario: Recovery is pending before the first input
- **WHEN** a window, tray, CLI, deferred, or direct start arrives during daemon startup recovery
- **THEN** `v2ray-rsd` SHALL NOT start a session
- **AND** live-owner and failure outcomes SHALL remain visible with recovery access

#### Scenario: Both frontends evaluate a connection
- **WHEN** GTK and GPUI connect to `v2ray-rsd` with the same committed inputs
- **THEN** both SHALL render the same prerequisites decision reported by the daemon

#### Scenario: A view is slow or closed
- **WHEN** a hidden or slow GUI client falls behind and a cleanup failure arrives
- **THEN** `v2ray-rsd` and the client SHALL retain cleanup state and bounded log tail without queuing an unbounded log history
- **AND** saturation SHALL NOT block control events

#### Scenario: Notifications survive coalesced snapshots
- **WHEN** several accepted transitions and activation requests arrive before view refresh
- **THEN** each eligible notification SHALL issue once and the tray SHALL converge to current state
- **AND** redundant activation requests SHALL NOT accumulate

#### Scenario: The desktop shuts down
- **WHEN** GUI shutdown begins
- **THEN** the GUI SHALL detach from `v2ray-rsd` and shut down local tray/window tasks without stopping the daemon's background subscription ticker or active tunnel

#### Scenario: Shared platform bootstrap covers icon installation and SNW lookup
- **WHEN** GTK or GPUI installs icons for a non-production profile or probes `StatusNotifierWatcher`
- **THEN** both SHALL call `platform.rs` helpers using the queried bus name as the D-Bus interface and reaping spawned `gtk-update-icon-cache` children

### Requirement: Durable edits precede restart and ordinary exit
Connect and Apply & Restart SHALL await earlier accepted edits inside `v2ray-rsd` and verify teardown before relaunch. Ordinary GUI exit SHALL flush pending client edits to `v2ray-rsd` before detaching, while daemon shutdown SHALL drain writes and verify stop or journal release before exiting. Failed edits SHALL stay visible and stale completions SHALL NOT overwrite newer state.

#### Scenario: Ordinary exit uses the controller action
- **WHEN** `v2ray-rsd` receives a shutdown signal or `daemon stop` RPC
- **THEN** the daemon controller SHALL drain accepted writes and await verified stop or journal release before exiting

#### Scenario: Ordinary GUI exit flushes pending edits and detaches
- **WHEN** the user quits the GUI with a pending debounced preference edit while a tunnel is running
- **THEN** the GUI SHALL submit and await the edit receipt from `v2ray-rsd` before detaching
- **AND** `v2ray-rsd` SHALL keep the active tunnel running

#### Scenario: Quit preserves an unsaved routing error
- **WHEN** GUI quit runs while a client-side routing save failure is unresolved
- **THEN** exit SHALL report the unsaved routing failure instead of silently discarding it

#### Scenario: A barrier completes before a failed receipt
- **WHEN** a quit barrier completes before the client handles an earlier save failure
- **THEN** the client SHALL report the failure and stay responsive with editing and retry available

#### Scenario: Connect follows an accepted edit
- **WHEN** GTK, GPUI, or CLI Connect arrives while an accepted edit is pending in `v2ray-rsd`
- **THEN** `v2ray-rsd` SHALL wait for the edit and plan again from committed inputs before launch

#### Scenario: Preferences is closed and reopened
- **WHEN** a reopened dialog submits a change that conflicts with a prior dialog's or CLI's commit
- **THEN** `v2ray-rsd` SHALL preserve the committed edit, return `settings_conflict`, and the GUI SHALL reconcile the stale draft visibly and permit retry

#### Scenario: Quit overtakes a restart
- **WHEN** daemon shutdown arrives during a restart flush and cleanup fails
- **THEN** no reconnect SHALL start and recovery SHALL remain actionable
- **AND** session admission SHALL stay closed until cleanup succeeds

#### Scenario: Retry fails and later succeeds
- **WHEN** cleanup fails during a pending daemon shutdown and a later retry succeeds
- **THEN** each failed retry SHALL restore retry access without allowing Connect
- **AND** the successful retry SHALL resume shutdown after accepted edits are reconciled
