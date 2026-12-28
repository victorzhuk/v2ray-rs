## MODIFIED Requirements

### Requirement: Log capture
The system SHALL capture backend stdout and stderr. It SHALL deliver live view records through a bounded lossy log lane with drop accounting, including `RecvError::Lagged` counts from the broadcast receiver. It SHALL NOT place log batches on the reliable control lane. Without saturation, each line SHALL be available to the UI within 100 ms. The view buffer SHALL retain at most 10,000 lines.

#### Scenario: Live log streaming
- **WHEN** backend output fits the log lane's capacity
- **THEN** each line SHALL become available to the UI within 100 ms

#### Scenario: Log flood overlaps control input
- **WHEN** the log consumer falls behind and a session update or cleanup error arrives
- **THEN** log memory SHALL remain bounded and discarded records (including broadcast lag) SHALL be counted
- **AND** the control event SHALL remain deliverable

#### Scenario: Log buffer limit
- **WHEN** the view receives more than 10,000 lines
- **THEN** it SHALL discard the oldest lines

### Requirement: Orphan PID verification handles setcap procfs restrictions and atomic writes
`PidFile` SHALL atomically write `runtime_dir/backend.pid` with mode `0600`, start ticks, binary, and config path. The reader SHALL refuse symlinks and verify the file's type, mode (`0600`), and owner (`uid == getuid()`). Orphan cleanup SHALL verify the owner of `/proc/<pid>` and process identity (stripping trailing `" (deleted)"` from `/proc/<pid>/exe` when the upgraded binary path no longer exists) before signaling. `PinnedProcess::wait_exit` SHALL clamp poll timeout within `1..=i32::MAX`. Managed children SHALL use null stdin and kill-on-drop. A departing manager SHALL remove only its own PID record and `ProcessManager::drop` SHALL NOT remove the PID file before confirmed exit.

#### Scenario: Orphaned setcap backend under suid_dumpable=2 is terminated
- **WHEN** `/proc/<pid>/exe` returns `EACCES` for a capability-bearing binary
- **THEN** cleanup SHALL verify the expected UID, PID, start ticks, config argument in `cmdline`, and `comm` before signaling

#### Scenario: Upgraded binary marked deleted is still reaped
- **WHEN** an orphaned backend's `/proc/<pid>/exe` reads `"/usr/bin/xray (deleted)"` after a package upgrade
- **THEN** orphan cleanup SHALL match against `record.binary_path` and terminate the verified orphan

#### Scenario: Process identity cannot be confirmed
- **WHEN** the file is unsafe or the UID or required identity fields cannot be verified
- **THEN** cleanup SHALL send no signal

#### Scenario: Replacement has written its record
- **WHEN** the prior candidate stops after the replacement publishes its PID record
- **THEN** the prior candidate SHALL leave the replacement record intact

### Requirement: Session stop is non-blocking and PID file writes are race-free
`SessionHandle::stop` SHALL never block the calling thread or panic inside a Tokio runtime, dropping all `SessionHandle` clones (`cmd_rx.recv() == None`) SHALL trigger session shutdown as defense-in-depth, `PidFile::write` SHALL use a unique temp file per write, and blocking NSS or `fsync` operations in async paths SHALL run via `spawn_blocking` (or isolated threads for blocking `getaddrinfo`).

#### Scenario: Dropped SessionHandle stops the supervisor
- **WHEN** every `SessionHandle` clone is dropped without sending `SessionCmd::Stop`
- **THEN** the supervisor SHALL observe channel closure and run teardown instead of holding `tun_lifecycle` indefinitely

#### Scenario: Repeated stop calls never block or panic
- **WHEN** `SessionHandle::stop` is invoked more than 4 times from a Tokio worker or any desktop UI thread while teardown is in flight
- **THEN** every call SHALL return immediately without blocking or panicking

#### Scenario: Concurrent PID writes never delete each other's temp file
- **WHEN** two tasks in the same process invoke `PidFile::write` concurrently
- **THEN** each writer SHALL use a distinct temp file via `NamedTempFile::new_in` and leave a valid 0600 PID file

### Requirement: TUN-aware connection start and stop
The system SHALL make connection start and stop TUN-aware. For xray with TUN enabled, after spawning the backend the system SHALL wait for the TUN device to appear (retrying transient `ifindex` misses until the deadline and failing immediately with `ExitedBeforeReady` if the backend exits), then invoke the route helper to program the address and routes before reporting `Running`; if the device does not appear or the helper fails, the system SHALL stop the backend and transition to `Error`. For sing-box with TUN enabled, the backend programs its own routes via `auto_route` and the system SHALL NOT run the route helper; the attached-network prefixes sing-box must not capture are merged into the generated config as `route_exclude_address` before the backend is spawned, so no privileged helper is introduced for them and a sing-box TUN start still succeeds without any route helper installed. Stop SHALL remain SIGTERM-first so the backend can tear down its own routes before any SIGKILL. Every route-helper invocation SHALL be bounded by a timeout, abort its pipe readers on cancellation, and terminate on timeout, and its output SHALL reach the process log stream. The TUN recovery marker SHALL be persisted before the route helper first changes routes, naming the backend and the interface the session actually uses. Version checks SHALL accept prerelease semver suffixes on the first stdout line only.

#### Scenario: xray TUN start programs routes
- **WHEN** the user connects with xray and TUN enabled
- **THEN** the system SHALL spawn xray, wait for the TUN device, invoke the route helper to add the split routes, and only then report `Running`

#### Scenario: xray exits early while waiting for TUN device
- **WHEN** xray crashes immediately after spawn in TUN mode
- **THEN** `launch()` SHALL detect the exited child immediately and report `ExitedBeforeReady` instead of stalling for 10 seconds

#### Scenario: xray TUN device never appears
- **WHEN** xray is spawned in TUN mode but the device does not appear within the timeout
- **THEN** the system SHALL stop the backend and transition to `Error`

#### Scenario: sing-box TUN start needs no helper
- **WHEN** the user connects with sing-box and TUN enabled
- **THEN** the system SHALL spawn sing-box and rely on its `auto_route` to program routes, without invoking the route helper, and SHALL NOT fail the start because the route helper is missing, unenrolled, or unexecutable

#### Scenario: Graceful stop preserves teardown
- **WHEN** the user disconnects from a TUN session
- **THEN** the system SHALL send SIGTERM first so the backend can remove its own routes (sing-box) or close its TUN fd so the kernel drops the routes (xray), escalating to SIGKILL only after the timeout, and for xray SHALL invoke the route-helper teardown as a safeguard

#### Scenario: Route helper hangs
- **WHEN** a route-helper invocation does not finish within its timeout
- **THEN** the helper process SHALL be killed, the invocation SHALL be treated as failed, and the failure SHALL appear in the process log stream

#### Scenario: Route helper output is visible
- **WHEN** the route helper writes to stdout or stderr, or a teardown invocation fails
- **THEN** that output or failure SHALL appear in the process log stream

#### Scenario: Marker precedes route changes
- **WHEN** an xray TUN connection starts
- **THEN** the TUN recovery marker SHALL be persisted, with the runtime's interface name, before the route helper is first invoked
