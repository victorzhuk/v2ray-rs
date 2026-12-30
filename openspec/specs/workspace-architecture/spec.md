# workspace-architecture Specification

## Purpose
Defines crate dependency boundaries, headless session supervision ownership, shared DNS and node config contracts, and centralized state persistence across the twelve-crate workspace.

## Requirements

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

### Requirement: Anti-DPI helper owns its journal
The process crate SHALL invoke the anti-DPI helper as an external executable.
The helper SHALL own `antidpi.v1.json` independently of the TUN journal payload.
The two journals SHALL share identity types through `tun-session`.

#### Scenario: Live controller removes its own anti-DPI rules
- **WHEN** a live controller removes its anti-DPI rules
- **THEN** it SHALL use its owner and session identity without `--sweep`
- **AND** offline sweep SHALL refuse a live owner

### Requirement: Headless connection session supervisor lives in process crate
Headless connection session supervision -- candidate failover, TUN hostname pin resolution and probing, sing-box connected-subnet snapshot orchestration, connection health monitoring (delegating `https://` TLS+HTTP verification through an injectable `HealthProber` seam), log batching, and failure classification -- SHALL reside in `v2ray-rs-process` without adding HTTP, TLS, or gRPC dependencies to `v2ray-rs-process`, leaving `v2ray-rs-ui` to supply the prober adapter, translate events, and coordinate user actions independently of its renderer.

#### Scenario: Headless session failover tested without GTK initialization
- **WHEN** `cargo test -p v2ray-rs-process` runs in a headless environment with no display server
- **THEN** candidate failover, TUN pin caching, health probe state transitions, and failure classification SHALL execute directly inside `v2ray-rs-process` without linking GTK4, GPUI or `reqwest`/`tonic`

### Requirement: Client-only gRPC surface and opaque errors in subscription crate
`v2ray-rs-subscription` SHALL configure `tonic` with client-only features (omitting server and router features), reuse `futures.workspace = true` instead of a separate `futures-util` manifest entry, and keep `tonic` transport and status types private behind `ObservatoryError` (including removing public `From<tonic::transport::Error>` and `From<tonic::Status>` trait implementations).

#### Scenario: Subscription public API leaks no tonic types
- **WHEN** downstream crates (`v2ray-rs-ui`) match, convert, or format `ObservatoryError`
- **THEN** no public variant, trait impl, or method signature of `v2ray-rs-subscription` SHALL expose `tonic::Status` or `tonic::transport::Error`

#### Scenario: The subscription build enables only client transport
- **WHEN** Cargo resolves the normal dependency features for `v2ray-rs-subscription`
- **THEN** tonic's `channel` feature SHALL be enabled and its `server` and `router` features SHALL be disabled

### Requirement: Single-source DNS plan and typed node set in config generation
`v2ray-rs-core` SHALL compute one `ResolvedDnsPlan` shared by `v2ray`/`xray` config generation, `sing-box` config generation, and `Effective DNS` derivation, and `ConfigGenerator::generate` SHALL accept a typed `ResolvedNodeSet` (`primary` plus `detour_nodes`) rather than an implicit positional node slice.

#### Scenario: Generators and Effective DNS consume the same ResolvedDnsPlan
- **WHEN** DNS settings, TUN exclusions, and routing rules are evaluated for a backend
- **THEN** `v2ray`/`xray`, `sing-box`, and `effective_dns` SHALL all derive their emitted servers and scoping from the same `ResolvedDnsPlan` value, and `ConfigGenerator::generate` SHALL reject empty node sets at the type level

### Requirement: Authoritative WorkspaceStore owns state snapshots and async persistence
`WorkspaceStore` SHALL own `Arc`-shared committed settings, subscriptions, manual nodes, routing, and latency. It SHALL serialize writes and corrupt-store resets off the UI thread. The writer SHALL bound queued work and preserve receipt and barrier order when consolidating routing writes. Collection mutations SHALL submit in UI order. Successful receipts SHALL contain committed snapshots. Superseded receipts SHALL NOT regress the rollback baseline. `enqueue_preferences` SHALL snapshot the caller's expected baseline by value at submission time so a conflicting earlier edit cannot mutate a shared baseline before a queued sibling edit runs.

#### Scenario: Concurrent UI mutations serialize through WorkspaceStore without clobbering
- **WHEN** Preferences edits overlap a subscription refresh or onboarding write
- **THEN** the store SHALL serialize mutations in accepted order and broadcast committed snapshots without overwriting newer data

#### Scenario: Corrupt routing rules reset flows through WorkspaceStore
- **WHEN** a store cannot be loaded and the user attempts an ordinary edit
- **THEN** the app SHALL show the load failure and block replacement
- **AND** a confirmed reset SHALL preserve the original bytes and publish replacement state only after commit
- **AND** only a committed reset SHALL clear the error and publish settings defaults or an empty routing set

#### Scenario: Corrupt subscriptions or manual nodes reset preserves original bytes
- **WHEN** the user confirms resetting unreadable `subscriptions.json` or `custom_nodes.json`
- **THEN** the writer SHALL move the original file aside to a non-overwriting `.corrupt` backup before publishing an empty collection

#### Scenario: Older receipt arrives after a newer result
- **WHEN** the UI receives a superseded collection receipt
- **THEN** the rollback baseline SHALL stay at the latest committed revision

#### Scenario: Queued sibling preference edit sees conflict after external save
- **WHEN** two edits from the same dialog queue behind an external settings commit
- **THEN** the first edit SHALL fail without mutating the shared baseline seen by the second edit
- **AND** the second edit SHALL also fail conflict detection instead of overwriting the external change

#### Scenario: Routing writes are superseded
- **WHEN** pending routing snapshots can be consolidated without crossing a barrier
- **THEN** the writer SHALL persist the latest applicable state without reporting an uncommitted snapshot as committed
- **AND** the writer SHALL serialize snapshots by reference where possible

### Requirement: Focused UI module decomposition
Multi-concern UI god-modules (`crates/ui/src/app.rs`, `crates/ui/src/subscriptions.rs`, and `crates/ui/src/preferences/dns.rs`) SHALL be split into focused submodules separating CLI/app bootstrap, renderer-independent desktop decisions, session event delivery, list/row presentation, editor dialogs and probe actions.

#### Scenario: UI submodules isolate bootstrap, session bridge, lists, and editors
- **WHEN** `crates/ui/src/` is organized after decomposition
- **THEN** `app`, `subscriptions`, and `preferences/dns` SHALL each separate state/update orchestration from dialog builders and widget helpers with no behavioral regressions, and the decision layer SHALL be testable with no display or widget initialization

### Requirement: Focused process crate module decomposition
Monolithic modules in `crates/process/src/` (`session/mod.rs`, `manager.rs`, `privilege.rs`) SHALL be split into focused submodules separating lifecycle orchestration, privilege/mount probing, elevated script generation, and test fixtures while preserving public exports.

#### Scenario: Process submodules isolate responsibilities without API breaks
- **WHEN** `crates/process/src/` is organized into `session/`, `manager/`, and `privilege/` submodules
- **THEN** all existing public types and functions SHALL remain re-exported at their current crate paths and all process tests SHALL pass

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

### Requirement: Protocol and daemon crates extend the workspace without GUI dependencies
The workspace SHALL add `v2ray-rs-protocol` (`crates/protocol`) and `v2ray-rs-daemon` (`crates/daemon`, binary `v2ray-rsd`). `v2ray-rs-protocol` SHALL depend only on `v2ray-rs-core` among workspace crates. `v2ray-rs-daemon` SHALL depend only on `v2ray-rs-core`, `v2ray-rs-process`, `v2ray-rs-subscription`, and `v2ray-rs-protocol`. Neither crate SHALL depend on `v2ray-rs-tray`, `v2ray-rs-ui`, `gpui-kit`, `relm4`, `zbus`, or any privileged helper crate (`netctl`, `antidpi`, `run`).

#### Scenario: Protocol and daemon metadata contain zero GUI or helper Cargo dependencies
- **WHEN** `cargo metadata --locked --no-deps` and `cargo tree --locked -e normal` is inspected for `v2ray-rs-protocol` and `v2ray-rs-daemon`
- **THEN** `v2ray-rs-protocol` SHALL list only `v2ray-rs-core` as a workspace dependency
- **AND** `v2ray-rs-daemon` SHALL list only `v2ray-rs-core`, `v2ray-rs-process`, `v2ray-rs-subscription`, and `v2ray-rs-protocol` as workspace dependencies
- **AND** neither crate SHALL transitively pull `gpui-kit`, `relm4`, `zbus`, or `v2ray-rs-tray`

#### Scenario: Shared toolkit-free workspace store serves daemon without breaking UI
- **WHEN** `v2ray-rs-daemon` and `v2ray-rs-ui` are both compiled during the staged migration
- **THEN** `v2ray-rs-daemon` SHALL compile and pass tests in a headless environment with no display libraries
- **AND** `v2ray-rs-ui` SHALL continue compiling and passing existing tests until migrated to the daemon client

### Requirement: Headless CLI crate depends only on core and protocol
The workspace SHALL add `v2ray-rs-cli` (`crates/cli`, binary `v2ray-rsctl`) depending only on `v2ray-rs-core` and `v2ray-rs-protocol` among workspace crates. `v2ray-rs-cli` SHALL NOT depend on `v2ray-rs-process`, `v2ray-rs-subscription`, `v2ray-rs-tray`, `v2ray-rs-ui`, `v2ray-rs-daemon`, `gpui-kit`, `relm4`, or `zbus`.

#### Scenario: CLI binary builds with zero GUI or supervision dependencies
- **WHEN** `cargo metadata --no-deps` is inspected for `v2ray-rs-cli`
- **THEN** its direct workspace dependencies SHALL be strictly `v2ray-rs-core` and `v2ray-rs-protocol`
- **AND** it SHALL compile and pass tests on a headless Linux host with no X11, Wayland, fontconfig, or GTK libraries installed
