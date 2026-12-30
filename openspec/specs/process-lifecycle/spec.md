# Spec: Process Lifecycle

## Purpose

Defines how the application manages the lifecycle of the backend proxy process: starting and stopping it with graceful signal handling, supervising it for crashes with bounded automatic restart, capturing its logs, reporting state changes, and cleaning up on exit including TUN route recovery.

## Requirements

### Requirement: Start backend process
The manager SHALL accept ordinary Start only while idle and without an owned child. Internal crash recovery SHALL use its own admission path. A pre-launch validation failure after admission SHALL emit `Starting` followed by `Error` and return the validation error.

#### Scenario: Binary not found
- **WHEN** an admitted start references a missing binary
- **THEN** it SHALL publish `Starting`, then `Error`, and return the validation failure

#### Scenario: Config file missing
- **WHEN** an admitted start references a missing config file
- **THEN** it SHALL publish `Starting`, then `Error`, and return the validation failure

#### Scenario: Start while already running
- **WHEN** an ordinary start reaches a non-idle manager or one that still owns a child
- **THEN** it SHALL be rejected without replacing the child or starting another

### Requirement: Stop backend process
Stop SHALL work in every process state and take precedence over respawn and final give-up. It SHALL send SIGTERM first and bound reap after SIGKILL. The system SHALL keep the child and its PID record until exit is confirmed. If exit cannot be confirmed, Stop SHALL report cleanup failure without tearing down routes or publishing `Stopped`. Otherwise, Stop SHALL release required routes before publishing `Stopped`.

#### Scenario: Graceful stop
- **WHEN** the user disconnects from a running backend
- **THEN** the system SHALL send SIGTERM and wait up to five seconds before escalating to SIGKILL if needed
- **AND** it SHALL verify exit before route teardown

#### Scenario: Exit cannot be confirmed
- **WHEN** the reap deadline expires after escalation
- **THEN** stop SHALL report failure, retain child and PID ownership, and leave route teardown pending

#### Scenario: Already stopped
- **WHEN** Stop reaches an already stopped manager
- **THEN** it SHALL return `Ok(())` silently and remain `Stopped`

#### Scenario: Stop while in Error with no child
- **WHEN** Stop or shutdown reaches an `Error` manager with no child or remaining cleanup
- **THEN** it SHALL return `Ok(())` and transition to `Stopped`

#### Scenario: Stop during a crash respawn
- **WHEN** Stop arrives while respawn is pending or starting, including before final give-up
- **THEN** the manager SHALL abandon respawn and stop any backend it spawned
- **AND** it SHALL report `Stopped` only after verified cleanup

#### Scenario: Stop during start
- **WHEN** Stop arrives during initial startup
- **THEN** the manager SHALL cancel an in-flight route helper and stop any owned backend
- **AND** it SHALL report `Stopped` only after verified cleanup

#### Scenario: Quit during a stop
- **WHEN** ordinary quit arrives during stop
- **THEN** exit SHALL wait for successful cleanup or keep recovery available on failure

### Requirement: Restart backend process
The system SHALL support restarting the backend process (stop then start) on explicit user request (`Apply & Restart`). Configuration edits while a session is running SHALL preserve the active launch config and raise the restart-required banner rather than restarting automatically.

#### Scenario: Config-triggered restart
- **WHEN** the user edits configuration while connected and activates Apply & Restart
- **THEN** the system SHALL drain edits, stop the current process, and start a new one with the updated config (never auto-restarting without explicit Apply & Restart)

#### Scenario: Manual restart
- **WHEN** the user requests a restart
- **THEN** the system SHALL perform a graceful stop followed by a start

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

### Requirement: Crash detection and recovery
Unexpected exit after `Running` SHALL start bounded in-place recovery. Exit before first readiness SHALL fail startup without crash accounting or respawn. A failed respawn SHALL count as a crash. Three crashes in a sliding minute or the fixed consecutive relaunch failure cap SHALL exhaust recovery. Recovery SHALL reuse the validated binary and config. Xray TUN routes SHALL remain installed during respawn.

#### Scenario: Single crash
- **WHEN** a running backend exits unexpectedly
- **THEN** the system SHALL wait two seconds and attempt a respawn

#### Scenario: Repeated crashes
- **WHEN** three crashes occur within one minute or consecutive relaunch failures reach the episode cap
- **THEN** the system SHALL stop respawning and report `Error` unless Stop takes precedence

#### Scenario: Exit during initial start is not a crash
- **WHEN** the initial candidate exits before readiness
- **THEN** startup SHALL fail with the exit reason without delay, crash accounting, or in-place restart

#### Scenario: Failed respawn is retried
- **WHEN** a respawn fails and both budgets permit another attempt
- **THEN** it SHALL count as a crash and the system SHALL wait and respawn again

#### Scenario: Respawn skips redundant preflight
- **WHEN** any backend respawns after an unexpected exit
- **THEN** it SHALL reuse the validated binary and config without repeating version, capability, or config checks

#### Scenario: xray TUN routing state survives a respawn
- **WHEN** Xray TUN respawns after an unexpected exit
- **THEN** the routing state SHALL remain until the replacement is programmed

### Requirement: Process state reporting
The system SHALL expose current process state and active connection metadata to other components via events.

#### Scenario: State change notification
- **WHEN** the process state changes
- **THEN** the system SHALL emit an event that includes connection metadata for the UI and tray to update their display

### Requirement: Cleanup on app exit
`v2ray-rsd` SHALL terminate the backend on daemon exit using `runtime_dir/backend.pid`, escalating from SIGTERM to SIGKILL if needed. It SHALL run automatic journaled recovery for verified xray TUN sessions and retain unverified sing-box or legacy markers for operator recovery. Exiting `v2ray-rs` GUI SHALL detach without stopping the daemon or backend.

#### Scenario: Normal app exit
- **WHEN** `v2ray-rsd` exits via `SIGTERM` or `daemon stop` while a backend is running
- **THEN** `v2ray-rsd` SHALL send SIGTERM to the backend process and wait for verified exit and route teardown before completing shutdown

#### Scenario: Normal GUI exit leaves daemon and backend running
- **WHEN** the user quits the `v2ray-rs` GUI while connected
- **THEN** the GUI SHALL close its IPC connection and exit without sending SIGTERM to the backend process

#### Scenario: PID file for crash recovery
- **WHEN** `v2ray-rsd` starts and finds a PID file from a previous run at `runtime_dir/backend.pid`
- **THEN** `v2ray-rsd` SHALL verify the recorded backend identity and signal only the pinned matching process, escalating from SIGTERM to SIGKILL if it does not exit within the timeout

#### Scenario: PID file does not leak across profiles
- **WHEN** `v2ray-rsd` launches with one profile while a backend from a different profile is running
- **THEN** it SHALL only inspect the PID file under the active profile's `runtime_dir` and SHALL NOT touch other profiles' processes

#### Scenario: TUN route recovery after unclean shutdown
- **WHEN** `v2ray-rsd` starts and the versioned journal shows a dead prior xray TUN session with verified ownership
- **THEN** `v2ray-rsd` SHALL run automatic journaled recovery for xray, while refusing automatic destructive cleanup for unverified sing-box or legacy markers

### Requirement: Capture launched runtime snapshot
The system SHALL capture an immutable snapshot of the restart-relevant settings and routing rules that were actually used for the current connection attempt. Restart-relevant settings SHALL include every setting that changes the generated backend config or the session's helper processes, including the TUN settings, the anti-DPI settings, and the connection idle-timeout and WebSocket-heartbeat settings. While connected, UI state derived from those settings SHALL follow the snapshot rather than the edited settings.

#### Scenario: Snapshot captured before launch
- **WHEN** the app prepares the config inputs for `Connect`
- **THEN** it stores the exact settings and routing rules passed to config generation before backend start begins

#### Scenario: TUN indicators follow the running session
- **WHEN** TUN is enabled in settings while a session launched without TUN is running
- **THEN** the app SHALL keep treating the session as non-TUN — background latency probes continue and no TUN recovery marker is written — until the session is restarted with the new settings

#### Scenario: Anti-DPI indicators follow the running session
- **WHEN** anti-DPI is enabled in settings while a session launched without the engine is running
- **THEN** the app SHALL keep treating the session as engine-less until the session is restarted with the new settings

### Requirement: Apply pending runtime changes by restart
Apply & Restart SHALL drain earlier accepted writes and reconcile their receipts before stopping the current generation. It SHALL start a replacement only after verified teardown. A stale terminal event SHALL NOT start, stop, or replace another generation. A directly chosen node SHALL remain the sole target when still enabled and available. Otherwise, the app SHALL notify the user and use the configured strategy.

#### Scenario: Apply and restart while connected
- **WHEN** the user selects Apply & Restart and persistence and teardown succeed
- **THEN** the system SHALL start from committed settings and capture the new launched snapshot

#### Scenario: Flush or teardown fails
- **WHEN** an accepted save fails or teardown is unverified
- **THEN** no replacement SHALL start and the failed edit or cleanup SHALL remain actionable

#### Scenario: Apply and restart keeps a directly chosen node
- **WHEN** the user restarts a direct connection and the target remains enabled
- **THEN** that node SHALL remain the only candidate

#### Scenario: Directly chosen node no longer available
- **WHEN** the user restarts a direct connection whose target is removed or disabled
- **THEN** the app SHALL notify the user and fall back to the configured strategy

#### Scenario: TUN edit raises the restart banner
- **WHEN** an active session's TUN, anti-DPI, idle-timeout, or WebSocket heartbeat setting changes
- **THEN** the restart-required banner SHALL appear

### Requirement: Single-instance lock per profile
`v2ray-rsd` SHALL hold an exclusive advisory lock on `runtime_dir/v2ray-rs.lock` (owned `0700` dir, regular `0600` non-symlink file, atomic PID sidecar) through daemon shutdown. `v2ray-rs` GUI SHALL use a separate `runtime_dir/v2ray-rs-ui.lock` and session D-Bus activation so GUI launches never contend with `v2ray-rsd`'s runtime lock.

#### Scenario: GUI launch coexists with running daemon lock
- **WHEN** `v2ray-rsd` already holds `runtime_dir/v2ray-rs.lock` and the user launches `v2ray-rs` GUI
- **THEN** `v2ray-rs` SHALL connect to `v2ray-rsd` without contending on `v2ray-rs.lock`

#### Scenario: Second instance on default paths focuses primary window
- **WHEN** a second ordinary graphical launch targets the same default profile while the first GUI window is open
- **THEN** it SHALL activate the primary window, leave the stamp untouched, and exit with code `0`

#### Scenario: Second instance of the same profile is refused
- **WHEN** the daemon runtime lock or GUI lock is held, activation is unavailable or bypassed, and the holder PID is readable
- **THEN** the caller SHALL exit with code `75`, report the holder PID, and leave the stamp unchanged

#### Scenario: Lock contention without readable stamp does not report caller PID
- **WHEN** activation cannot proceed and the contended lock has no readable holder PID or stamp
- **THEN** the caller SHALL exit with code `75` and report an unknown holder, not its own PID
- **AND** it SHALL leave the stamp unchanged

#### Scenario: Unsafe runtime directory or lock
- **WHEN** the runtime directory fails ownership or mode checks, or the lock is a symlink or unsafe file
- **THEN** acquisition SHALL fail without replacing the lock or PID sidecar

#### Scenario: Different profiles run side-by-side
- **WHEN** profiles use distinct runtime directories
- **THEN** their daemons and GUIs SHALL lock independently

#### Scenario: Lock is released on shutdown
- **WHEN** `v2ray-rsd` or `v2ray-rs` stops or exits
- **THEN** its respective lock SHALL become available to the next launch, but not before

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

### Requirement: Connection terminal state has a single source
Only the connection supervisor SHALL publish terminal `Stopped` or `Error`. Candidate failure SHALL NOT publish a connection stop. The supervisor SHALL try remaining candidates unless Stop intervenes, cleanup blocks progress, or the cause is classified as affecting the host rather than the candidate. Matching failure text alone SHALL NOT establish a host-wide cause. User-facing failure text SHALL exclude terminal escapes.

#### Scenario: Failover is not reported as a stop
- **WHEN** a candidate exhausts its recovery budget and another candidate is eligible
- **THEN** the connection SHALL retain its handle and TUN recovery marker without publishing `Stopped`

#### Scenario: Disconnect works after failover
- **WHEN** the replacement reaches `Running` and the user disconnects
- **THEN** the supervisor SHALL stop that backend and report `Stopped` after verified cleanup

#### Scenario: Node-specific failures keep failing over
- **WHEN** two candidates fail for node-specific reasons, even with identical text
- **THEN** the supervisor SHALL try the next candidate

#### Scenario: Same failure on consecutive candidates stops failover
- **WHEN** consecutive candidates report the same TUN route setup failure and it is classified as host-wide
- **THEN** the supervisor SHALL stop failover and report one terminal error naming the shared reason once without terminal escapes

#### Scenario: Last candidate fails
- **WHEN** the last candidate fails without an earlier host-wide failure
- **THEN** the supervisor SHALL report one terminal error summarizing the failures without terminal escapes

#### Scenario: First candidate fails for a host-wide reason
- **WHEN** the first candidate reports a classified host-wide failure
- **THEN** the supervisor SHALL report one terminal error without launching another candidate

### Requirement: In-flight connection can be cancelled
A starting connection, including an in-place respawn, SHALL accept cancellation from the window and tray. Startup hostname lookup SHALL have a deadline. The supervisor SHALL remain able to receive Stop during lookup.

#### Scenario: Cancel a slow connect
- **WHEN** the user invokes Disconnect from the window or tray while the connection is starting
- **THEN** the attempt SHALL be abandoned and report `Stopped` after verified cleanup

#### Scenario: Stop during hostname lookup
- **WHEN** startup waits for DNS and the user disconnects
- **THEN** the attempt SHALL abandon the lookup without waiting for resolution
- **AND** it SHALL report `Stopped` after verified cleanup

### Requirement: sing-box minimum version is checked before spawn
The system SHALL require sing-box 1.13.0 or newer, the oldest version the generated config targets. Starting a sing-box connection with an older installed version SHALL fail before the backend is spawned, with an error naming the installed and required versions, and SHALL end the connection attempt without trying further candidates. When the installed version cannot be read, the start SHALL proceed and a warning SHALL be written to the process log stream stating that the version could not be read and the minimum-version check was skipped.

#### Scenario: Old sing-box blocked
- **WHEN** the selected backend is sing-box and its reported version is 1.12.4
- **THEN** Connect SHALL fail without spawning a backend, and the error SHALL name 1.12.4 and 1.13.0

#### Scenario: Supported sing-box starts
- **WHEN** the selected backend is sing-box and its reported version is 1.13.0 or newer
- **THEN** the start SHALL proceed to the config check

#### Scenario: Unreadable sing-box version
- **WHEN** the sing-box `version` output cannot be read or parsed
- **THEN** the start SHALL proceed and the process log SHALL contain a warning that the minimum-version check was skipped

### Requirement: Route recovery failures are visible
When a TUN route-recovery pass fails or times out, the system SHALL notify the user with the manual recovery command for the recorded backend and interface, and SHALL log the failure. The recovery pass SHALL be bounded by the same timeout as other route-helper invocations.

#### Scenario: Recovery helper fails at startup
- **WHEN** the application starts with a TUN recovery marker and the route helper's recovery exits with a non-zero status
- **THEN** the user SHALL see a notification containing the manual recovery command naming the backend flag and the interface

#### Scenario: Recovery helper hangs
- **WHEN** the recovery helper does not finish within the route-helper timeout
- **THEN** it SHALL be killed and the user SHALL see the same notification stating that recovery timed out

### Requirement: Running is reported only once the backend is ready
`Running` SHALL require the local SOCKS or mixed inbound to accept TCP and the owned child to survive at least one second after spawn. The manager SHALL recheck the child after readiness and before publishing `Running`. Xray TUN readiness SHALL follow device discovery and `xray-up`. The manager SHALL stop the child if readiness times out. An initial exit before readiness SHALL fail without crash accounting or respawn.

#### Scenario: Listener survives but the owned child does not
- **WHEN** a listener is reachable after `xray-up` but the owned child has exited
- **THEN** the app SHALL NOT publish `Running`
- **AND** the candidate SHALL fail with the owned child's exit reason

#### Scenario: Healthy start
- **WHEN** the listener accepts TCP and the owned backend passes the survival and final liveness checks
- **THEN** the app SHALL report `Running` with connection metadata

#### Scenario: Backend that FATALs after binding its inbound
- **WHEN** the owned backend binds its inbound but exits before readiness
- **THEN** startup SHALL report the exit code or signal and last output without publishing `Running` or respawning

#### Scenario: Backend never listens
- **WHEN** the owned backend stays alive without accepting connections before the readiness deadline
- **THEN** the manager SHALL stop it at the 15-second deadline and report the address and timeout

#### Scenario: Startup failure fails over
- **WHEN** a candidate exits before readiness and another candidate is eligible
- **THEN** the next candidate SHALL start without a crash-recovery delay

#### Scenario: xray TUN readiness follows route setup
- **WHEN** Xray starts in TUN mode
- **THEN** the manager SHALL wait for the device and `xray-up` before checking readiness

#### Scenario: Readiness uses an unspecified listen address
- **WHEN** the listener is configured with an unspecified address
- **THEN** readiness SHALL probe the same address family's loopback

#### Scenario: Disconnect while waiting for readiness
- **WHEN** the user disconnects while readiness is pending
- **THEN** the system SHALL stop the backend and report `Stopped` only after routing cleanup succeeds

### Requirement: Termination signals and panics leave a record
`v2ray-rsd` SHALL handle SIGTERM, SIGINT, and SIGHUP by gracefully stopping any running backend (`app-quit` log record) and releasing TUN state before exiting. `v2ray-rs` GUI SHALL handle those signals by flushing client edits and detaching without stopping `v2ray-rsd`. Panics in either binary SHALL log message and location before continuing.

#### Scenario: SIGTERM while connected
- **WHEN** `v2ray-rsd` receives SIGTERM while a backend is running
- **THEN** the daemon log SHALL record the signal, the backend SHALL be stopped gracefully, and `backend.log` SHALL contain an exit record with reason `app-quit`

#### Scenario: SIGTERM to GUI while connected
- **WHEN** `v2ray-rs` GUI receives SIGTERM while a backend is running under `v2ray-rsd`
- **THEN** the GUI SHALL detach cleanly without stopping the backend or tearing down TUN routes

#### Scenario: Panic is logged
- **WHEN** code on any thread in `v2ray-rsd` or `v2ray-rs` panics
- **THEN** the process log file SHALL contain an `error` record with the panic message and source location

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

### Requirement: Runtime snapshot tracks imported profile state and output directory
The launched `RuntimeSnapshot` SHALL capture the active subscription's `imported_profile` and `use_imported_profile` state alongside `backend.config_output_dir`, and `ConfigWriter` SHALL NOT alter permissions on a user-configured external `config_output_dir`.

#### Scenario: Toggling imported profile while connected triggers restart banner
- **WHEN** a session is connected using a subscription node and the user toggles `use_imported_profile` on that subscription
- **THEN** the active session SHALL report pending restart changes until "Apply & Restart" or reconnect

#### Scenario: Custom config_output_dir permissions are preserved
- **WHEN** `backend.config_output_dir` points to a user-specified directory outside `runtime_dir`
- **THEN** writing the generated config SHALL create the file atomically without calling `chmod 0700` on the parent directory

### Requirement: Stopping transitions serialize connect and disconnect commands
While a session is in `ProcessState::Stopping`, new `Connect`, `ConnectToNode`, and `Disconnect` actions SHALL wait for `Stopped` (or coerce cleanly without starting a parallel session), and stopping SHALL clear any stale `pending_direct_target`.

#### Scenario: Connect requested while previous session is Stopping
- **WHEN** the user triggers `Connect` or `ConnectToNode` while an active stop is still in `ProcessState::Stopping`
- **THEN** the new connection attempt SHALL NOT spawn until the stopping session finishes reporting `Stopped`

### Requirement: Subprocess log capture bounds line allocation and helper output
Backend stdout/stderr readers and route-helper output readers SHALL cap per-line byte allocation at 16 KiB, splitting or truncating newline-free output streams before allocation grows further, and route-helper runs SHALL bound total captured lines in memory.

#### Scenario: Newline-free backend output does not grow heap unboundedly
- **WHEN** a spawned backend or route helper writes a continuous 1 MiB stream of bytes with no newline character
- **THEN** the reader SHALL emit bounded segments of at most 16 KiB each without allocating a single multi-megabyte line buffer

### Requirement: Lossless advisory channel compiles and delivers to subscribers
`ProcessManager::subscribe_advisories` SHALL return a lossless `mpsc::UnboundedReceiver<ProcessAdvisory>` backed by multi-subscriber fan-out, delivering engine degradation notices even when the log broadcast lags.

#### Scenario: Advisory arrives while log broadcast lags
- **WHEN** rapid backend output causes `subscribe_logs()` to return `Lagged` and the anti-DPI engine exits unexpectedly
- **THEN** every active `subscribe_advisories()` receiver SHALL receive `ProcessAdvisory::AntidpiDegraded` exactly once

### Requirement: Failover preserves parked TUN managers and drains orphaned cleanups
On candidate failure, crash give-up, `Stop`, or `prepare_tun_session` error, the session supervisor SHALL keep the active `parked` manager until superseded or stopped and SHALL always drain `orphaned` managers before reporting `Stopped` or terminal `Error`.

#### Scenario: Candidate 1 stays parked across candidate 2 failover
- **WHEN** candidate 1 fails with an active TUN kill-switch and candidate 2 begins starting
- **THEN** candidate 1 SHALL remain in `parked` (`probe_allowed` stays `false`) until candidate 2 adopts the same TUN identity or teardown releases candidate 1

#### Scenario: Orphaned cleanup failure blocks Stopped even when active manager stops cleanly
- **WHEN** a superseded manager sits in `orphaned` and the user clicks Stop while the active manager stops cleanly
- **THEN** the supervisor SHALL drain `orphaned` into `retry_cleanup` rather than emitting `ProcessState::Stopped`

#### Scenario: Preflight cancellation cleans up a prepared Xray TUN journal
- **WHEN** `Stop` cancels a start after `prepare_tun_session` wrote `Phase::Prepared`
- **THEN** teardown SHALL clear or complete the prepared journal so later connections and backend switches are not blocked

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

### Requirement: Xray minimum version is checked before spawn
An xray start without TUN SHALL require Xray-core 25.10.15 or newer. An xray start with TUN SHALL require 26.1.13. Each start SHALL read the installed version once, before the backend is spawned. An older version SHALL fail the start before spawn with an error naming the installed and required versions. An unreadable version SHALL let the start proceed. The process log stream SHALL carry a warning that the version could not be read and the minimum-version check was skipped.

#### Scenario: Old xray blocked without TUN
- **WHEN** the selected backend is xray, TUN is disabled, and its reported version is 25.10.14
- **THEN** the start SHALL fail without spawning a backend or running the config check, and the error SHALL name 25.10.14 and 25.10.15

#### Scenario: Supported xray starts without TUN
- **WHEN** the selected backend is xray, TUN is disabled, and its reported version is 25.10.15 or newer
- **THEN** the start SHALL proceed to the config check

#### Scenario: TUN keeps the higher xray minimum
- **WHEN** the selected backend is xray, TUN is enabled, and its reported version is 25.12.8
- **THEN** the start SHALL fail without spawning a backend, and the error SHALL name 25.12.8 and 26.1.13
