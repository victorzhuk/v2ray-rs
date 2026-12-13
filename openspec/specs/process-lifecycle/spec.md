# Spec: Process Lifecycle

## Purpose

Defines how the application manages the lifecycle of the backend proxy process: starting and stopping it with graceful signal handling, supervising it for crashes with bounded automatic restart, capturing its logs, reporting state changes, and cleaning up on exit including TUN route recovery.

## Requirements

### Requirement: Start backend process
The system SHALL emit an `Error` process state when pre-launch validation fails.

#### Scenario: Binary not found
- **WHEN** the configured binary path does not exist
- **THEN** the process manager SHALL emit `Starting` followed by `Error`, then return the validation error

#### Scenario: Config file missing
- **WHEN** the config file does not exist
- **THEN** the process manager SHALL emit `Starting` followed by `Error`, then return the validation error

### Requirement: Stop backend process
The system SHALL gracefully stop the running backend process using SIGTERM, falling back to SIGKILL after a timeout. A stop request SHALL be honored from every process state — including while a crash respawn is waiting or starting, while a connection is starting, and while a route-helper call is in flight — and SHALL always end in a reported `Stopped` state with any TUN routing state released.

#### Scenario: Graceful stop
- **WHEN** the user disconnects
- **THEN** the system SHALL send SIGTERM, wait up to 5 seconds for exit, then send SIGKILL if still running

#### Scenario: Already stopped
- **WHEN** stop is requested but no process is running
- **THEN** the system SHALL return `Ok(())` silently and remain in Stopped state

#### Scenario: Stop while in Error with no child
- **WHEN** stop or shutdown is requested while the manager is in the `Error` state with no running child
- **THEN** the system SHALL transition to `Stopped` and return `Ok(())` instead of leaving the manager parked in `Error`

#### Scenario: Stop during a crash respawn
- **WHEN** the user disconnects while the backend has crashed and the system is waiting to respawn it or is respawning it
- **THEN** the respawn SHALL be abandoned, any backend it spawned SHALL be stopped, TUN routing state SHALL be released, and the system SHALL report `Stopped`

#### Scenario: Stop during start
- **WHEN** the user disconnects while the connection is in the `Starting` state
- **THEN** the system SHALL stop any spawned backend, cancel any in-flight route-helper call, release TUN routing state, and report `Stopped`

#### Scenario: Quit during a stop
- **WHEN** the user quits while a stop is still in progress
- **THEN** the application SHALL wait for the stop to report `Stopped` before exiting, so TUN teardown is not cut short

### Requirement: Restart backend process
The system SHALL support restarting the backend process (stop then start) when config is regenerated or the user requests it.

#### Scenario: Config-triggered restart
- **WHEN** the config file is regenerated
- **THEN** the system SHALL stop the current process and start a new one with the updated config

#### Scenario: Manual restart
- **WHEN** the user requests a restart
- **THEN** the system SHALL perform a graceful stop followed by a start

### Requirement: Log capture
The system SHALL capture stdout and stderr from the backend process and make log lines available to the UI in real-time.

#### Scenario: Live log streaming
- **WHEN** the backend process writes to stdout or stderr
- **THEN** the system SHALL capture each line and make it available to the UI within 100ms

#### Scenario: Log buffer limit
- **WHEN** the log buffer exceeds 10,000 lines
- **THEN** the oldest lines SHALL be discarded to maintain the buffer size

### Requirement: Crash detection and recovery
The system SHALL detect unexpected exits of a backend that has been reported `Running` and restart it automatically within a bounded budget. An exit before the backend was first ready is a startup failure, not a crash, and SHALL NOT be restarted in place. A respawn that fails to start, including one that exits or times out before it is ready, SHALL count as a crash and SHALL be retried while the budget allows. An in-place respawn SHALL reuse the pre-launch validation of the start it replaces, relaunching the same binary with the same config without re-probing the version, the capabilities, or the config. For xray in TUN mode the respawn SHALL NOT remove the session's routing state.

#### Scenario: Single crash
- **WHEN** the backend process exits unexpectedly after it was reported `Running`
- **THEN** the system SHALL wait 2 seconds and attempt to restart automatically

#### Scenario: Repeated crashes
- **WHEN** the backend process exits unexpectedly 3 or more times within a 1-minute sliding window
- **THEN** the system SHALL transition to Error state instead of restarting. Any exit while the backend is expected to be running counts as a crash, including a signal death (OOM, segfault, external kill); a requested stop moves the state to `Stopping` first and never reaches crash handling.

#### Scenario: Exit during initial start is not a crash
- **WHEN** the backend exits before it was ever ready during a candidate's initial start
- **THEN** the system SHALL NOT wait, SHALL NOT respawn, SHALL NOT count a crash, and SHALL fail the start with the exit reason

#### Scenario: Failed respawn is retried
- **WHEN** a respawn attempt fails to start (for example the TUN device does not appear, the route helper fails, or the respawned backend exits before it is ready) and fewer than 3 crashes are recorded in the window
- **THEN** the failure SHALL be recorded as a crash and the system SHALL wait and respawn again instead of transitioning to Error

#### Scenario: Respawn skips redundant preflight
- **WHEN** the system respawns the backend after an unexpected exit
- **THEN** it SHALL relaunch without re-running the backend version probe, the capability probe, or the backend's config check

#### Scenario: xray TUN routing state survives a respawn
- **WHEN** an xray TUN backend exits unexpectedly and is respawned
- **THEN** the policy rules installed for the session SHALL remain in place from the exit until the respawned backend's routes are programmed

### Requirement: Process state reporting
The system SHALL expose current process state and active connection metadata to other components via events.

#### Scenario: State change notification
- **WHEN** the process state changes
- **THEN** the system SHALL emit an event that includes connection metadata for the UI and tray to update their display

### Requirement: Cleanup on app exit
The system SHALL ensure the backend process is terminated when the application exits, using a profile-scoped PID file. When an orphaned process does not exit after SIGTERM, the system SHALL escalate to SIGKILL. When the prior run used TUN mode, the system SHALL additionally run a route-recovery pass so that no TUN device or stale routes remain.

#### Scenario: Normal app exit
- **WHEN** the user quits the application
- **THEN** the system SHALL send SIGTERM to the backend process and wait for it to exit before completing shutdown

#### Scenario: PID file for crash recovery
- **WHEN** the app starts and finds a PID file from a previous run at `runtime_dir/backend.pid`
- **THEN** the system SHALL check if that process is still running and kill it if so, escalating from SIGTERM to SIGKILL if it does not exit within the timeout

#### Scenario: PID file does not leak across profiles
- **WHEN** the app launches with one profile while a backend from a different profile is running
- **THEN** the system SHALL only inspect the PID file under the active profile's `runtime_dir` and SHALL NOT touch other profiles' processes

#### Scenario: TUN route recovery after unclean shutdown
- **WHEN** the app starts and the persisted connection state shows the previous run was connected in TUN mode but exited uncleanly
- **THEN** the system SHALL run a route-recovery pass for the relevant backend that removes any leftover TUN device and flushes stale routing rules and tables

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
The system SHALL apply pending runtime configuration changes by reusing the normal disconnect/reconnect flow. When the running session was started by a direct connection to a chosen node, the reconnect SHALL target that node as the sole candidate.

#### Scenario: Apply and restart while connected
- **WHEN** the user chooses "Apply & Restart" from the restart-required banner
- **THEN** the system disconnects, reconnects with the already-persisted runtime config, and replaces the active runtime snapshot with the new launched snapshot

#### Scenario: Apply and restart keeps a directly chosen node
- **WHEN** the running session was started by a direct connection to a node and the user chooses "Apply & Restart"
- **THEN** the system SHALL reconnect to that same node as the sole candidate

#### Scenario: Directly chosen node no longer available
- **WHEN** the user chooses "Apply & Restart" and the directly chosen node has been removed or disabled
- **THEN** the system SHALL notify the user and reconnect using the configured strategy

#### Scenario: TUN edit raises the restart banner
- **WHEN** the user changes any TUN setting, any anti-DPI setting, the idle timeout, or the WebSocket heartbeat while connected
- **THEN** the restart-required banner SHALL appear

### Requirement: Single-instance lock per profile
The system SHALL ensure the lock parent directory exists with owner-only `0700` permissions and acquire an exclusive advisory lock on `runtime_dir/v2ray-rs.lock` without truncating existing lock/stamp files before lock acquisition, holding it for the lifetime of the process. On contention with default profile paths and an active session D-Bus primary application, a second invocation SHALL focus the primary window and exit with code 0; when per-directory overrides are active or D-Bus activation is unavailable, it SHALL report the holder PID from `instance.json` when readable -- or state that the holder PID is unknown rather than reporting the blocked caller's own PID -- without modifying `instance.json`, and exit with code 75.

#### Scenario: Second instance on default paths focuses primary window
- **WHEN** an instance is running for a profile with default paths (no `--*-dir` or `V2RAY_RS_*_DIR` overrides) and a second invocation targets the same profile in the same graphical session
- **THEN** the second invocation SHALL activate the running `com.github.v2ray-rs[.qualifier]` application window over session D-Bus, leave `instance.json` untouched, and exit with code 0

#### Scenario: Second instance of the same profile is refused
- **WHEN** an instance is already running for a given profile and a second invocation targets the same profile with `--*-dir` directory overrides or when session D-Bus activation is unavailable
- **THEN** the second invocation SHALL fail to acquire the lock, SHALL print the holder PID recorded in `instance.json` without overwriting `instance.json`, and SHALL exit with code 75

#### Scenario: Lock contention without readable stamp does not report caller PID
- **WHEN** an advisory lock on `v2ray-rs.lock` is held by another process while `instance.json` is missing or unreadable
- **THEN** lock acquisition SHALL report contention with an unknown holder PID rather than claiming the blocked process's own PID holds the lock

#### Scenario: Different profiles run side-by-side
- **WHEN** an instance is running with `--profile production` and another is started with `--profile development`
- **THEN** both instances SHALL run concurrently without contending for the same lock file

#### Scenario: Lock is released on shutdown
- **WHEN** an instance exits cleanly or is killed
- **THEN** the kernel SHALL release the advisory lock and a subsequent invocation of the same profile SHALL be able to acquire it

### Requirement: TUN-aware connection start and stop
The system SHALL make connection start and stop TUN-aware. For xray with TUN enabled, after spawning the backend the system SHALL wait for the TUN device to appear, bounded by a timeout, then invoke the route helper to program the address and routes before reporting `Running`; if the device does not appear or the helper fails, the system SHALL stop the backend and transition to `Error`. For sing-box with TUN enabled, the backend programs its own routes via `auto_route` and the system SHALL NOT run the route helper; the attached-network prefixes sing-box must not capture are merged into the generated config as `route_exclude_address` before the backend is spawned, so no privileged helper is introduced for them and a sing-box TUN start still succeeds without any route helper installed. Stop SHALL remain SIGTERM-first so the backend can tear down its own routes before any SIGKILL. Every route-helper invocation SHALL be bounded by a timeout and terminated if its caller is cancelled, and its output SHALL reach the process log stream. The TUN recovery marker SHALL be persisted before the route helper first changes routes, naming the backend and the interface the session actually uses.

#### Scenario: xray TUN start programs routes
- **WHEN** the user connects with xray and TUN enabled
- **THEN** the system SHALL spawn xray, wait for the TUN device, invoke the route helper to add the split routes, and only then report `Running`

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
The system SHALL report a connection's terminal state (`Stopped` or `Error`) only from the component supervising the whole connection attempt, never from an individual candidate's backend. A candidate given up during failover SHALL NOT be reported as the connection stopping. When two consecutive candidates of the same connection attempt fail with the same reason — compared after removing terminal color codes, timestamps and elapsed-time counters, and each candidate's own name, address, and port — the system SHALL stop failing over and report a single `Error` stating that the same error repeated on consecutive nodes and is not node-specific, followed by that reason. Failure text reported to the user SHALL NOT contain terminal color escape sequences.

#### Scenario: Failover is not reported as a stop
- **WHEN** a candidate exhausts its crash budget and the connection fails over to the next candidate
- **THEN** the app SHALL NOT receive `Stopped` for the connection, SHALL keep its connection handle, and SHALL keep the TUN recovery marker

#### Scenario: Disconnect works after failover
- **WHEN** the connection has failed over to another candidate and reached `Running`
- **THEN** Disconnect SHALL stop that backend and report `Stopped`

#### Scenario: Last candidate fails
- **WHEN** every candidate of a connection attempt has failed with differing reasons
- **THEN** the app SHALL receive exactly one terminal `Error` summarizing the failures

#### Scenario: Same failure on consecutive candidates stops failover
- **WHEN** a connection attempt has seven candidates and the first two both fail with `FATAL[0000] start service: post-start inbound/tun[tun-in]: starting TUN interface: set rules: add rule 0/9: address family not supported by protocol` (one printed as `[0001]`)
- **THEN** no third candidate SHALL be started, and the app SHALL receive exactly one terminal `Error` that names the shared reason once, says it is not node-specific, and contains no color escape sequences

#### Scenario: Node-specific failures keep failing over
- **WHEN** the first candidate fails with a TLS error naming its own server and the second fails with the same error naming a different server
- **THEN** the connection SHALL fail over to the third candidate

### Requirement: In-flight connection can be cancelled
The system SHALL let the user cancel a connection that is starting, including an in-place crash respawn, from the main window and from the tray.

#### Scenario: Cancel a slow connect
- **WHEN** the connection is in the `Starting` state and the user invokes Disconnect
- **THEN** the attempt SHALL be abandoned and the connection SHALL end in `Stopped`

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
The system SHALL report a backend start, and an in-place respawn, as `Running` only after the backend is ready: its local SOCKS (or mixed) inbound accepts a TCP connection and the process is still running at least one second after it was spawned. An unspecified listen address SHALL be probed on the loopback address of the same family. For xray in TUN mode, readiness SHALL be checked after the TUN device has appeared and the route helper has programmed the routes. When the backend does not become ready within 15 seconds, the system SHALL stop it and fail the start with an error naming the probed address and the timeout. When the backend exits before it is ready during the initial start of a candidate, the start SHALL fail with an error stating the exit code or signal and the backend's last output line; the system SHALL NOT respawn it and SHALL NOT record a crash.

#### Scenario: Backend that FATALs after binding its inbound
- **WHEN** a backend binds its inbound and exits with code 1 about 100 ms after spawn
- **THEN** the connection SHALL NOT be reported `Running`, no respawn SHALL be attempted for that candidate, and the start SHALL fail with a reason containing the exit code and the last output line

#### Scenario: Healthy start
- **WHEN** the backend's inbound accepts connections and the process is still running one second after spawn
- **THEN** the system SHALL report `Running` with the connection metadata

#### Scenario: Backend never listens
- **WHEN** the backend stays alive but its inbound does not accept connections within 15 seconds
- **THEN** the system SHALL stop the backend and fail the start with an error naming the address and the timeout

#### Scenario: Startup failure fails over
- **WHEN** a candidate's backend exits before it is ready and another candidate remains
- **THEN** the connection SHALL try the next candidate without waiting for a crash-restart delay

#### Scenario: xray TUN readiness follows route setup
- **WHEN** xray starts in TUN mode
- **THEN** the system SHALL wait for the TUN device and run the route helper before checking readiness, and SHALL report `Running` only after all three succeed

#### Scenario: Disconnect while waiting for readiness
- **WHEN** the user invokes Disconnect while the backend is spawned but not yet ready
- **THEN** the system SHALL stop the backend, release TUN routing state, and report `Stopped`

### Requirement: Termination signals and panics leave a record
The application SHALL handle SIGTERM, SIGINT, and SIGHUP by running the same quit path as a user quit, so a running backend is stopped, its exit record is written with reason `app-quit`, and TUN state is released before the process exits. A panic in the application SHALL be written to the application log with its message and location before the default panic behavior continues.

#### Scenario: SIGTERM while connected
- **WHEN** the application receives SIGTERM while a backend is running
- **THEN** the app log SHALL record the signal, the backend SHALL be stopped gracefully, and `backend.log` SHALL contain an exit record with reason `app-quit`

#### Scenario: Panic is logged
- **WHEN** code on any thread panics
- **THEN** the app log file SHALL contain an `error` record with the panic message and source location

### Requirement: Orphan PID verification handles setcap procfs restrictions and atomic writes
`PidFile` SHALL write `runtime_dir/backend.pid` atomically with `0600` permissions and record process start-time ticks, binary path, and config path. When `/proc/<pid>/exe` returns `EACCES` on a capability-bearing binary, orphan detection SHALL verify `(pid, start_time_ticks, /proc/<pid>/cmdline -c <config_path>, /proc/<pid>/comm)` before signaling, and spawned children SHALL set `stdin` to null and `kill_on_drop(true)`.

#### Scenario: Orphaned setcap backend under suid_dumpable=2 is terminated
- **WHEN** the app starts with a `backend.pid` from a crashed capability-bearing backend whose `/proc/<pid>/exe` returns `EACCES`, and the start ticks, config argument, and process name all match the recorded launch
- **THEN** orphan cleanup SHALL verify and terminate that backend process without signaling unrelated PIDs

#### Scenario: Process identity cannot be confirmed
- **WHEN** the executable link is inaccessible and any required fallback identity field differs or cannot be read
- **THEN** orphan cleanup SHALL send no signal to that PID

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
`SessionHandle::stop` SHALL never block the calling thread or panic inside a Tokio runtime, `PidFile::write` SHALL use a unique temp file per write, and blocking NSS or `fsync` operations in async paths SHALL run via `spawn_blocking`.

#### Scenario: Repeated stop calls never block or panic
- **WHEN** `SessionHandle::stop` is invoked more than 4 times from a Tokio worker or any desktop UI thread while teardown is in flight
- **THEN** every call SHALL return immediately without blocking or panicking

#### Scenario: Concurrent PID writes never delete each other's temp file
- **WHEN** two tasks in the same process invoke `PidFile::write` concurrently
- **THEN** each writer SHALL use a distinct temp file via `NamedTempFile::new_in` and leave a valid 0600 PID file
