## ADDED Requirements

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

## MODIFIED Requirements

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

### Requirement: Log capture
The system SHALL capture backend stdout and stderr. It SHALL deliver live view records through a bounded lossy log lane with drop accounting. It SHALL NOT place log batches on the reliable control lane. Without saturation, each line SHALL be available to the UI within 100 ms. The view buffer SHALL retain at most 10,000 lines.

#### Scenario: Live log streaming
- **WHEN** backend output fits the log lane's capacity
- **THEN** each line SHALL become available to the UI within 100 ms

#### Scenario: Log flood overlaps control input
- **WHEN** the log consumer falls behind and a session update or cleanup error arrives
- **THEN** log memory SHALL remain bounded and discarded records SHALL be counted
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
The app SHALL hold an exclusive advisory lock on `runtime_dir/v2ray-rs.lock` through runtime and writer shutdown. It SHALL verify or create an owned `0700` runtime directory first. It SHALL open an owned regular `0600` lock without following symlinks and verify the opened file. It SHALL NOT truncate the lock or stamp before acquiring the lock. It SHALL atomically write the PID sidecar and expose the acquired path to reset.

#### Scenario: Second instance on default paths focuses primary window
- **WHEN** a second ordinary graphical launch targets the same default profile
- **THEN** it SHALL activate the primary, leave the stamp untouched, and exit with code `0`

#### Scenario: Second instance of the same profile is refused
- **WHEN** the runtime lock is held, activation is unavailable or bypassed, and the stamp is readable
- **THEN** the caller SHALL exit with code `75`, report the holder PID from `instance.json`, and leave the stamp unchanged

#### Scenario: Lock contention without readable stamp does not report caller PID
- **WHEN** activation cannot proceed and the contended lock has no readable stamp
- **THEN** the caller SHALL exit with code `75` and report an unknown holder, not its own PID
- **AND** it SHALL leave the stamp unchanged

#### Scenario: Unsafe runtime directory or lock
- **WHEN** the runtime directory fails ownership or mode checks, or the lock is a symlink or unsafe file
- **THEN** acquisition SHALL fail without replacing the lock or PID sidecar

#### Scenario: Different profiles run side-by-side
- **WHEN** profiles use distinct runtime directories
- **THEN** they SHALL lock independently

#### Scenario: Lock is released on shutdown
- **WHEN** the runtime and writer stop or the process exits
- **THEN** the lock SHALL become available to the next launch, but not before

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

### Requirement: Orphan PID verification handles setcap procfs restrictions and atomic writes
`PidFile` SHALL atomically write `runtime_dir/backend.pid` with mode `0600`, start ticks, binary, and config path. The reader SHALL refuse symlinks and verify the file's type, mode, and owner. Orphan cleanup SHALL verify the owner of `/proc/<pid>` and process identity before signaling. Managed children SHALL use null stdin and kill-on-drop. A departing manager SHALL remove only its own PID record.

#### Scenario: Orphaned setcap backend under suid_dumpable=2 is terminated
- **WHEN** `/proc/<pid>/exe` returns `EACCES` for a capability-bearing binary
- **THEN** cleanup SHALL verify the expected UID, PID, start ticks, config argument in `cmdline`, and `comm` before signaling

#### Scenario: Process identity cannot be confirmed
- **WHEN** the file is unsafe or the UID or required identity fields cannot be verified
- **THEN** cleanup SHALL send no signal

#### Scenario: Replacement has written its record
- **WHEN** the prior candidate stops after the replacement publishes its PID record
- **THEN** the prior candidate SHALL leave the replacement record intact
