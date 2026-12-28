# diagnostic-logs Specification

## Purpose
Keeps a durable, bounded, private record of what the application and its backend did, so failures such as backend crashes can be diagnosed after the fact, and makes background failures visible to the user.

## Requirements

### Requirement: Application log records are persisted
The system SHALL write application records at `info` and above to standard error and the active profile's state log, starting before persistence initialization. An environment variable MAY override the level at launch. File records SHALL use the same 16 KiB per-record cap as backend file records.

#### Scenario: Warning reaches the file
- **WHEN** a component logs a warning
- **THEN** `<state_dir>/logs/v2ray-rs.log` SHALL include its timestamp, level, and source within the record cap

#### Scenario: Profiles keep separate logs
- **WHEN** the development profile logs
- **THEN** its records SHALL appear under development state, not production state

### Requirement: Backend output survives the application
The system SHALL persist backend stdout, stderr, and route-helper output in the active profile's state directory. A blocking writer SHALL use bounded batches and preserve order, rotation, and the recent tail independently of view delivery. It SHALL record session metadata before launch and an exit summary afterward. Startup SHALL record whether it killed an orphan after an unclean run. Recovery SHALL record helper output and its success, exit status, or timeout.

#### Scenario: Crash reason is readable after restart
- **WHEN** a backend crashes and the app restarts
- **THEN** `backend.log` SHALL retain its recent output and an unrequested `crash` exit record

#### Scenario: Lines are not lost under load
- **WHEN** backend output outruns the UI
- **THEN** the file writer SHALL keep draining bounded batches in order without dropping records because of UI lag

#### Scenario: Recovery output is kept
- **WHEN** a startup or later TUN recovery invokes the route helper
- **THEN** helper output and recovery outcome SHALL be in `backend.log`, not only on stderr

#### Scenario: Stop reasons are distinguished
- **WHEN** the backend is stopped by disconnect, node switch, restart, or quit
- **THEN** the exit record SHALL mark the exit requested and name its `user-stop`, `node-switch`, `apply-restart`, or `app-quit` reason

#### Scenario: Health failover is not a user stop
- **WHEN** health monitoring replaces an unhealthy session
- **THEN** the exit record SHALL record a requested stop with reason `health-failover`

#### Scenario: Failed start is not a user stop
- **WHEN** setup aborts a launch and stops the backend
- **THEN** the exit record SHALL identify the stop as `start-failed`

#### Scenario: Backend that exits before ready is a failed start
- **WHEN** the backend exits on its own before readiness
- **THEN** the exit record SHALL report `start-failed`, `requested=false`, and zero crashes

#### Scenario: Last error survives access noise
- **WHEN** recent output ends in access lines after a warning
- **THEN** the exit record SHALL preserve that warning as `last_error` and the last access line as `last_output`

#### Scenario: Exit summary records diagnostic context
- **WHEN** a backend exits
- **THEN** the writer SHALL record exit status or signal, requested status, reason, crash count, and last output
- **AND** it SHALL record the latest retained warning, error, or fatal line, or `none`

#### Scenario: Session record carries TUN DNS decisions
- **WHEN** an Xray TUN session starts with hijack enabled, all names pinned, and app DNS and routing
- **THEN** the session record SHALL include `hijack=hijack`, `capture_dns=true`, `nodes_pinned=true`, and `profile=app`

#### Scenario: Every launch record identifies its session
- **WHEN** the writer records a launch
- **THEN** it SHALL identify backend, version, node, and TUN state
- **AND** it SHALL record DNS hijack mode, port-53 capture, strict routing, hostname pinning, and settings or imported-profile source

#### Scenario: Unclean previous run is recorded
- **WHEN** the active profile has a leftover backend PID file
- **THEN** the writer SHALL record the unclean run and orphan outcome before the new session record

### Requirement: Log files are bounded and private
Each log SHALL rotate at 5 MiB and keep at most three archived files. App-owned active and archived logs SHALL be opened with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`, verified as owner-owned regular files, and set to mode `0600`. The log directory SHALL have mode `0700`. `LogBuffer::with_capacity(0)` SHALL retain zero lines. Application logs SHALL NOT contain subscription URLs or node credentials.

#### Scenario: Rotation
- **WHEN** the next write reaches the rotation limit
- **THEN** the writer SHALL advance the archive sequence, retain at most three archives, and continue in a new file

#### Scenario: Active log symlink or FIFO refused
- **WHEN** the active log file path is a symlink or FIFO
- **THEN** `RotatingFileWriter::open_file` SHALL refuse to open or `chmod` the target

#### Scenario: Permissions
- **WHEN** the app opens an existing app-owned regular log
- **THEN** it SHALL set mode `0600` before appending

#### Scenario: Zero-capacity LogBuffer retains nothing
- **WHEN** a `LogBuffer` is constructed with capacity `0` and lines are pushed
- **THEN** the buffer SHALL remain empty

#### Scenario: No credentials in application records
- **WHEN** an update or connection attempt is logged
- **THEN** the record SHALL identify it by name without its URL, UUID, or password

### Requirement: Background failures are visible
The system SHALL notify the user with a toast when a geodata refresh fails or a subscription auto-update fails, once per failure streak, and SHALL log every such failure.

#### Scenario: First failure toasts
- **WHEN** a scheduled subscription auto-update fails after the previous attempt succeeded
- **THEN** a toast SHALL name the subscription and the failure

#### Scenario: Repeated failure stays quiet
- **WHEN** the next scheduled attempt fails again
- **THEN** no new toast SHALL be shown, and the failure SHALL still be logged

#### Scenario: Recovery resets the streak
- **WHEN** an attempt succeeds after failures and a later attempt fails
- **THEN** that later failure SHALL toast again

### Requirement: Connection decisions are logged
At `info` or above, the app SHALL record connection origin, resolve strategy, candidate count, and imported-profile use. It SHALL log candidate positions and failures before advancing. It SHALL log reconnect attempts and limits, state transitions, crash respawns with crash counts, and quit requests. Candidate labels SHALL use the remark or a placeholder, not the server address. Addresses MAY appear at debug level. No level SHALL expose credentials.

#### Scenario: Failover is traceable
- **WHEN** the first of three candidates fails and the second succeeds
- **THEN** info logs SHALL record the plan, first failure, and second start in order, without candidate addresses

#### Scenario: Auto-reconnect is traceable
- **WHEN** an error schedules a reconnect
- **THEN** logs SHALL include attempt and limit of three, followed by the `auto-reconnect` origin when it starts

#### Scenario: Crash respawn is traceable
- **WHEN** an unexpected exit triggers a respawn
- **THEN** logs SHALL record status or signal, crash count, and the `Running` to `Starting` to `Running` transitions

### Requirement: Backend log verbosity is user-controlled
The System page of Preferences SHALL offer a backend log level selector (`error`, `warning`, `info`, `debug`) and a connection log switch. The connection log switch SHALL be insensitive while the selected backend is sing-box, with a note that sing-box logs connections at the `info` and `debug` levels.

#### Scenario: Controls shown
- **WHEN** the user opens the System page with the xray backend selected
- **THEN** a backend log level selector showing `warning` and an off connection log switch SHALL be visible and sensitive

#### Scenario: sing-box note
- **WHEN** the selected backend is sing-box
- **THEN** the connection log switch SHALL be insensitive and its note SHALL say connection lines appear at `info` and `debug`

### Requirement: Backend lines are written without terminal escapes
The system SHALL remove ANSI escapes and replace embedded CR and LF before storing backend or route-helper output in the file or in-memory tail. It SHALL cap each record at 16 KiB without splitting multi-byte UTF-8 sequences or leaking credentials split across 16 KiB chunk boundaries (`StreamRedactor` SHALL sanitize the combined buffer before retaining a redacted tail on a floor UTF-8 boundary). It SHALL preserve backend timestamps and include the local UTC offset in each session record.

#### Scenario: Credential crossing chunk boundary stays masked
- **WHEN** a backend writes a line longer than 16 KiB with a secret straddling `16384 - hold` or byte `16384`
- **THEN** neither fragment of the secret SHALL appear unmasked in `LogBuffer`, UI logs, `backend.log`, or exit summaries

#### Scenario: Multi-byte UTF-8 at 16 KiB boundary stays intact
- **WHEN** `read_bounded_line` reaches `max_bytes` inside a multi-byte UTF-8 sequence
- **THEN** it SHALL back up to the preceding char boundary instead of emitting replacement characters

#### Scenario: sing-box color codes
- **WHEN** a backend record contains terminal escapes, embedded line breaks, or oversized content
- **THEN** the file and view SHALL contain bounded single-line records without escape bytes

#### Scenario: UTC offset recorded
- **WHEN** a session starts on a host at UTC+03:00
- **THEN** the session record SHALL contain `utc_offset=+03:00`

### Requirement: Backend deprecation and security warnings are surfaced
The system SHALL show a non-blocking toast for the first backend line in a connection that matches a known deprecation or security warning pattern, quoting the matched warning. Each pattern SHALL toast at most once per connection. The patterns SHALL include, for xray, lines reporting a deprecated feature and the REALITY `received real certificate (potential MITM or redirection)` error, and for sing-box, `WARN` lines reporting a deprecated feature.

#### Scenario: xray WebSocket deprecation
- **WHEN** xray writes `[Warning] common/errors: The feature WebSocket transport (with ALPN http/1.1, etc.) is deprecated, not recommended for using and might be removed. Please migrate to XHTTP H2 & H3 as soon as possible.` during a connection
- **THEN** one toast SHALL quote that the WebSocket transport is deprecated

#### Scenario: Repeated REALITY warning
- **WHEN** xray writes the REALITY `potential MITM or redirection` error three times within one connection
- **THEN** exactly one toast SHALL be shown for it

#### Scenario: Warnings are never access noise
- **WHEN** the connection log is off
- **THEN** warning and error lines SHALL still reach `backend.log` and the logs page

### Requirement: Effective DNS is recorded per launch
Each backend launch, including a crash respawn, SHALL be followed in the backend log file, directly after its session record, by one record per effective resolver stating its address, path, source, and scope, computed from the settings actually used for that launch, including an imported profile and connect-time host overrides. When the connection's resolvers include fallback resolvers, the system SHALL write one notice line per connection to the process log stream stating that fallback resolvers are in use and which setting changes that.

#### Scenario: Records follow the session record
- **WHEN** an xray TUN connection starts with DNS disabled
- **THEN** `backend.log` SHALL contain, after the `session` record, records naming `https://1.1.1.1/dns-query` and `https://8.8.8.8/dns-query` with path `proxy` and source `fallback`

#### Scenario: Fallback notice once per connection
- **WHEN** such a connection fails over across two candidates
- **THEN** the fallback notice SHALL appear exactly once in the process log stream

#### Scenario: No notice with user resolvers
- **WHEN** DNS is enabled with at least one unscoped server
- **THEN** no fallback notice SHALL be written

### Requirement: Connect-candidate failures are classified from backend signatures
When a connect candidate fails and its captured backend output contains a known failure signature, the failure SHALL be reported to the user with the signature's classified cause instead of the generic failure text. The signature set SHALL include, for xray, the REALITY `received real certificate (potential MITM or redirection)` line, classified as "server rejected REALITY authentication; the subscription's REALITY keys may be stale". Failures whose output matches no signature SHALL keep the existing generic report. Each candidate SHALL be classified at most once.

#### Scenario: REALITY auth rejection is classified
- **WHEN** a connect candidate fails and its captured backend output contains the REALITY `received real certificate` line
- **THEN** the failure report SHALL name the rejected REALITY authentication cause and the stale-keys advice instead of the generic failure text

#### Scenario: Classified once per candidate
- **WHEN** the signature appears three times in one candidate's captured output before the candidate fails
- **THEN** the failure report SHALL contain the classification exactly once

#### Scenario: Unmatched failure keeps the generic report
- **WHEN** a connect candidate fails with no captured line matching any signature
- **THEN** the failure report SHALL be the existing generic failure text and SHALL NOT mention REALITY

### Requirement: Classified failures carry no retry or order changes
Classification SHALL be a reporting-only change: the candidate order, retry behavior, failover flow, and stop conditions SHALL be identical for classified and unclassified failures.

#### Scenario: Failover is unaffected by classification
- **WHEN** a classified candidate fails and further candidates remain
- **THEN** the connection SHALL proceed to the next candidate exactly as it does for unclassified failures
