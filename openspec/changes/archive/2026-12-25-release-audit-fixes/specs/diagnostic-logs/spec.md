## MODIFIED Requirements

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
Each log SHALL rotate at 5 MiB and keep at most three archived files. App-owned logs SHALL have mode `0600`, including existing files at open. The log directory SHALL have mode `0700`. Application logs SHALL NOT contain subscription URLs or node credentials.

#### Scenario: Rotation
- **WHEN** the next write reaches the rotation limit
- **THEN** the writer SHALL advance the archive sequence, retain at most three archives, and continue in a new file

#### Scenario: Permissions
- **WHEN** the app opens an existing app-owned log
- **THEN** it SHALL set mode `0600` before appending

#### Scenario: No credentials in application records
- **WHEN** an update or connection attempt is logged
- **THEN** the record SHALL identify it by name without its URL, UUID, or password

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

### Requirement: Backend lines are written without terminal escapes
The system SHALL remove ANSI escapes and replace embedded CR and LF before storing backend or route-helper output in the file or in-memory tail. It SHALL cap each record at 16 KiB. It SHALL preserve backend timestamps and include the local UTC offset in each session record.

#### Scenario: sing-box color codes
- **WHEN** a backend record contains terminal escapes, embedded line breaks, or oversized content
- **THEN** the file and view SHALL contain bounded single-line records without escape bytes

#### Scenario: UTC offset recorded
- **WHEN** a session starts on a host at UTC+03:00
- **THEN** the session record SHALL contain `utc_offset=+03:00`
