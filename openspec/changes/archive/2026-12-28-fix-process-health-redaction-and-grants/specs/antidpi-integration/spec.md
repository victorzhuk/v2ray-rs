## MODIFIED Requirements

### Requirement: Anti-DPI engine lifecycle is session-scoped
Anti-DPI SHALL run for every backend only when enabled, with or without TUN. A one-shot helper SHALL validate input and install owned rules before backend spawn. The process crate SHALL pass `--strategy=`, `--host=`, and `--hosts=` as single `=`-joined `OsString` arguments so values starting with `-` (including `--help` and `-h`) cannot be parsed as `clap` flags. The managed engine SHALL report readiness before connection success; post-exit pipe draining inside `wait_engine_ready` SHALL honor its deadline. Teardown SHALL remove only owned rules, drain `antidpi_log_handles` unconditionally on failure/cancel/stop, handle `antidpi_exit_unverified` even when `antidpi_rules_installed` is false, and retain unverified cleanup. All helper calls SHALL have deadlines, terminate on cancellation, and send output and failures to the process log.

#### Scenario: Hyphen-prefixed strategy or hostlist cannot trigger clap help
- **WHEN** `strategies` contains `"--help"` or `hostlist_path` is `"-hosts.txt"`
- **THEN** `v2ray-rs-antidpi` SHALL receive `--strategy=--help` or `--hosts=-hosts.txt` as a literal value rather than exiting 0 with help output

#### Scenario: Post-exit open pipe cannot hang wait_engine_ready
- **WHEN** the anti-DPI engine exits while a descendant keeps stdout or stderr open
- **THEN** `wait_engine_ready` SHALL exit its drain loop at the deadline and drain `antidpi_log_handles`

#### Scenario: Rule installation failure blocks the start
- **WHEN** strategy, hostlist, helper, capability, or netlink validation prevents rule installation
- **THEN** no backend or further candidate SHALL start
- **AND** the system SHALL report the failure and retain any unresolved cleanup state

#### Scenario: Rules are installed before any backend traffic
- **WHEN** the user connects with anti-DPI enabled
- **THEN** the one-shot helper SHALL install owned rules before backend spawn
- **AND** the helper SHALL parse strategies and validate domains before installing NFQUEUE rules through netlink without firewall commands

#### Scenario: Ready state follows the queue bind
- **WHEN** the managed engine has not reported readiness after queue bind
- **THEN** the connection SHALL remain starting
- **AND** an exit or timeout before readiness SHALL fail startup and stop the backend
- **AND** readiness SHALL arrive on stdout only after queue bind and successful fail-open setup

#### Scenario: Managed engine arguments reflect session settings
- **WHEN** the manager starts the engine child
- **THEN** it SHALL pass `run`, the selected queue, `--no-fw`, and the session's strategy and domain inputs
- **AND** an empty strategy list SHALL select helper defaults

#### Scenario: Post-readiness engine death is distinct from startup failure
- **WHEN** the managed engine exits after readiness
- **THEN** the app SHALL log an unexpected exit, not a startup failure

#### Scenario: Engine starts after route setup under xray TUN
- **WHEN** Xray TUN starts with anti-DPI enabled
- **THEN** engine spawn SHALL follow backend spawn, device discovery, and `xray-up`

#### Scenario: Engine starts after spawn when TUN is off
- **WHEN** a connection starts with anti-DPI enabled and TUN disabled
- **THEN** engine spawn SHALL follow backend spawn without a route helper between them

#### Scenario: Standalone signal handling precedes rules
- **WHEN** the standalone engine starts
- **THEN** it SHALL register SIGINT, SIGTERM, and SIGHUP handlers before installing rules

#### Scenario: Standalone teardown
- **WHEN** the standalone session returns, receives a handled shutdown signal, or unwinds after a panic
- **THEN** the engine SHALL attempt removal of its own rules without removing foreign rules

#### Scenario: Queue setup fails
- **WHEN** the engine binds the queue but cannot enable fail-open
- **THEN** it SHALL unbind and fail startup without publishing readiness

#### Scenario: Disconnect stops the engine and removes rules
- **WHEN** the user disconnects from a session with a live engine
- **THEN** the manager SHALL send SIGTERM first and escalate to SIGKILL only after its timeout
- **AND** it SHALL attempt same-owner removal even if engine exit is unverified

#### Scenario: Failed removal keeps the obligation
- **WHEN** same-owner removal fails or completes for only one family
- **THEN** the manager SHALL report the failure and retain the journal and retry obligation
- **AND** sweep SHALL be reserved for a verified dead controller

#### Scenario: Engine dies unexpectedly mid-session
- **WHEN** the engine exits without a stop request
- **THEN** stop SHALL remove the recorded rules under the live controller identity without sweeping
- **AND** a later launch SHALL release the stale handle and install and start again

#### Scenario: Crash respawn reuses the live engine
- **WHEN** the backend respawns while its engine is live
- **THEN** the manager SHALL reuse the engine without installing another set of rules

#### Scenario: A replacement adopts the rules
- **WHEN** a replacement manager adopts the current rules
- **THEN** the replaced manager SHALL NOT remove those rules on teardown

#### Scenario: No replacement adopts the rules
- **WHEN** the manager parks a failed candidate or abandons the connection without a replacement taking ownership
- **THEN** it SHALL release the engine and remove only its owned rules

#### Scenario: Disabled anti-DPI invokes nothing
- **WHEN** anti-DPI is disabled
- **THEN** no helper SHALL run and no engine process SHALL exist

#### Scenario: v2ray backend still gets the engine
- **WHEN** V2Fly connects with anti-DPI enabled
- **THEN** the engine SHALL start even without TUN
