# antidpi-integration Specification

## Purpose

Defines the session-scoped lifecycle, write-ahead rule ownership journal, helper resolution and `pkexec` elevation, restart relevance, and combined inline/file domain filtering for the external `v2ray-rs-antidpi` NFQUEUE helper.

## Requirements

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

### Requirement: Rule ownership is journaled and session-scoped
The system SHALL record every installed nftables table in a write-ahead ownership journal keyed by session id, boot id, network-namespace identity, PID-namespace identity, controller process identity (pid and start time), queue, fwmark, and the families installed. Installation SHALL write the journal before the first mutation, SHALL require both owned family table names to be absent before recording fresh intent, SHALL create tables exclusively (never adopting or replacing a same-named table, whatever marker it carries), and SHALL update the journal after each family installs. A verified same-owner reinstall SHALL perform no kernel mutation and SHALL repair only a family flag the journal failed to record, persisted atomically; a confirmed creation conflict SHALL drop only the attempted family's unacquired obligation, and ambiguous replies SHALL keep every obligation. Removal SHALL verify the journal's PID namespace, epoch, and controller identity before touching any table, SHALL refuse a journal without matching PID-namespace evidence, SHALL keep the journal on any removal failure or exhausted exchange budget, and SHALL clear it only after every recorded family is confirmed gone. Transactions SHALL serialize on one per-effective-UID, per-network-namespace lock independent of any journal path override, failing closed when that runtime directory is unusable, and readiness verification SHALL hold the lock through queue bind and teardown. A same-epoch journal whose controller is provably dead SHALL be recovered before a new install; a journal from another boot SHALL be handled only by `remove-rules --sweep`, which retires the stale local record once both owned table names are confirmed absent in the current namespace, refuses while either name exists, refuses a same-boot foreign network namespace while naming it, and preserves records without PID-namespace evidence for operator inspection; cross-epoch table deletion SHALL stay forbidden. `remove-rules --sweep` SHALL refuse while the recorded controller is alive (a live controller never sweeps after engine death) and SHALL refuse a `v2ray_rs_<euid>` table that has no journal instead of guessing ownership. No automatic path SHALL delete a table it cannot attribute to a dead same-boot, same-namespace session. Because the table name carries the effective UID, one account's table is never visible to, or removable by, another account's helper.

#### Scenario: Another account's rules are untouched
- **WHEN** two local accounts each run a session with anti-DPI enabled
- **THEN** each helper installs and removes only its own `v2ray_rs_<euid>` table, and neither sweep can observe or delete the other's rules

#### Scenario: Foreign owner is refused
- **WHEN** `remove-rules` or a second install runs in the same boot and namespace while the recorded controller is alive and different
- **THEN** the helper SHALL refuse without mutating any table and report the ownership conflict

#### Scenario: Dead owner is recovered
- **WHEN** a journal records a controller whose pid no longer exists or whose start time no longer matches, in the same boot and namespace
- **THEN** the next install SHALL remove only the recorded families, clear the journal, and then install fresh rules

#### Scenario: Unowned table is not deleted
- **WHEN** a `v2ray_rs_<euid>` table exists but no journal is present
- **THEN** `remove-rules --sweep` SHALL report the unowned table and return an error without deleting it

#### Scenario: Partial removal is retried
- **WHEN** one family is removed and the other fails
- **THEN** the journal SHALL retain both the phase and the recorded families, and a later stop with the same controller identity SHALL retry the remaining family

#### Scenario: Prior-boot record is retired only when its tables are absent
- **WHEN** `remove-rules --sweep` runs on a journal whose boot id differs from the current boot
- **THEN** the helper SHALL delete only the stale local journal once both owned table names are confirmed absent in the current namespace, SHALL refuse while either name still exists, and SHALL never delete a table recorded under another boot

#### Scenario: Same-boot foreign namespace is refused with guidance
- **WHEN** a journal matches the current boot but records a different network namespace
- **THEN** install, removal, and sweep SHALL refuse without mutating any table and SHALL name the recorded namespace so the operator can act there

#### Scenario: Records without PID-namespace evidence stay preserved
- **WHEN** a same-boot journal lacks PID-namespace evidence or records a different PID namespace
- **THEN** no automatic ownership or liveness decision SHALL run on it, the record SHALL stay on disk for operator inspection, and `remove-rules --sweep` SHALL refuse to retire it

### Requirement: Anti-DPI settings are restart-relevant
The system SHALL treat the anti-DPI settings as restart-relevant: the runtime snapshot SHALL capture the anti-DPI configuration actually used for the current connection attempt, SHALL report divergence when the edited settings differ from the snapshot, and SHALL restore the snapshot's anti-DPI configuration on apply-and-restart. While connected, a session launched without the engine SHALL keep running without it — indicators follow the running session — until the session is restarted with the new settings.

#### Scenario: Toggling the engine while connected raises the restart banner
- **WHEN** the user enables or disables anti-DPI, changes the queue, or edits the strategy list while connected
- **THEN** the restart-required banner SHALL appear, and "Apply & Restart" SHALL reconnect with the new engine arguments captured in the new snapshot

#### Scenario: Indicators follow the running session
- **WHEN** anti-DPI is enabled in settings while a session launched without the engine is running
- **THEN** the app SHALL keep treating the session as engine-less until it is restarted with the new settings

### Requirement: Anti-DPI helper resolution and access classification
The system SHALL resolve the anti-DPI helper binary with the same ordering as the route helper — a capability-capable bundled copy beside the running executable, else the relocated copy under `/usr/local/lib/v2ray-rs`, else the bundled copy, else the first executable of that name on `$PATH` — and SHALL classify its access with the same shared classifier used for the route helper (ready, missing, enrollment required, re-login required, wrong ownership or mode, noexec mount, failed probe). A `$PATH` result SHALL be converted to an absolute path before classification, execution, or grant planning; a bare name SHALL never be classified or spawned. The connection preflight and the preferences page SHALL use the same classifier and the same resolved absolute path. The system SHALL verify, before spawning anything, that the resolved helper holds both `CAP_NET_ADMIN` and `CAP_NET_RAW` as effective and permitted file capabilities; a permitted-only file SHALL NOT pass. When the application runs with effective user ID 0, capability checks SHALL be skipped. Any non-ready classification or missing capability SHALL end the connection attempt with an error naming the classification or the missing capability and pointing at the shared grant action, without trying further candidates.

#### Scenario: Missing capabilities block the start
- **WHEN** anti-DPI is enabled but the helper binary lacks `cap_net_admin` or `cap_net_raw`
- **THEN** the connection SHALL fail without spawning the backend, with an error naming the missing capability and surfacing the "Grant TUN privileges" action

#### Scenario: Helper not executable yet
- **WHEN** the resolved helper requires group enrollment or a re-login
- **THEN** the connection SHALL fail without spawning, with the classifier's message (enrollment or log-out instruction) and SHALL NOT report a different cause

#### Scenario: Relocated copy is used on a nosuid mount
- **WHEN** the bundled helper sits on a mount that ignores file capabilities and a relocated copy exists
- **THEN** the system SHALL execute the relocated copy, matching the route-helper resolution order

#### Scenario: Root skips capability probes
- **WHEN** the application runs with effective user ID 0 and anti-DPI is enabled
- **THEN** the system SHALL NOT read file capabilities and SHALL proceed to start

#### Scenario: Startup classification uses the shared classifier and path
- **WHEN** the connection preflight classifies the anti-DPI helper
- **THEN** it SHALL use the same shared classifier and the same absolute resolved path the grant provisions, and a non-ready classification SHALL fail the start with that classification's error; the anti-DPI page shows the hint, and the TUN page's shared capability row reports the anti-DPI helper so the grant action is visible

### Requirement: Anti-DPI privileges are granted once via pkexec
The system SHALL extend the one-time `pkexec` privilege grant to cover the anti-DPI helper: a single elevation SHALL apply `cap_net_admin,cap_net_bind_service,cap_net_raw+ep` to the backend binary, `cap_net_admin+ep` to the route helper, and `cap_net_admin,cap_net_raw+ep` to the anti-DPI helper, enroll the invoking account in the `v2ray-rs` group, and set `root:v2ray-rs` mode `0750` on the anti-DPI helper with ownership changes preceding mode changes preceding capability changes. The antidpi target SHALL be optional: when the binary is absent, the grant SHALL proceed for the remaining targets. The elevated script SHALL re-validate the antidpi target (non-symlink regular file, root-owned, not world/group-writable, recorded `device:inode` identity, protected parents, ACL check) exactly like the route helper. A relocating grant SHALL verify both destinations' prior identities before any mutation, stage each payload into a fresh protected temp file in the destination directory, verify each staged length against the declared size, publish each with an atomic rename, and emit the helper identity receipt first and the anti-DPI identity receipt second only after both publishes succeed; any failure SHALL unlink the staged files and leave the existing privileged binaries unchanged. Every target's filesystem SHALL be preflighted for file-capability support before the polkit prompt.

#### Scenario: Grant covers all privileged binaries in one prompt
- **WHEN** the user invokes the grant action with the backend, route helper, and anti-DPI helper all needing capabilities
- **THEN** the system SHALL run exactly one `pkexec` elevation applying each target's capability set and the group enrollment, and SHALL verify each installed result by identity rather than trusting the exit status

#### Scenario: Grant proceeds without the antidpi binary
- **WHEN** the anti-DPI binary is not present on the system and a TUN grant is invoked
- **THEN** the grant SHALL complete for the backend and route helper without touching the antidpi target

#### Scenario: Antidpi target on a nosuid mount refuses before elevation
- **WHEN** the anti-DPI helper resides on a filesystem that does not honor file capabilities
- **THEN** the grant SHALL fail before the polkit prompt, naming the path and the manual `setcap` command

#### Scenario: Capabilities lost after upgrade are re-detected
- **WHEN** the anti-DPI binary is replaced by a package upgrade and loses its capabilities
- **THEN** the next anti-DPI start attempt SHALL detect the missing capability and re-offer the grant

### Requirement: Anti-DPI combines inline and file domains
The system SHALL filter eligible traffic against the union of inline and file domains. A match in either source SHALL suffice, using existing case-insensitive exact and subdomain matching. Any configured domain source SHALL exclude QUIC. Without either source, eligible traffic SHALL remain unfiltered.

#### Scenario: Each source contributes matches
- **WHEN** the file lists `example.com` and inline settings include `example.org`
- **THEN** eligible TLS traffic for `www.example.com` and `www.example.org` SHALL match, unrelated names SHALL not match, and QUIC SHALL pass through unchanged

#### Scenario: An inline domain works without a file
- **WHEN** an inline domain is set and no hostlist file is configured
- **THEN** the engine SHALL filter eligible traffic using only the inline list

#### Scenario: Existing file-only and unfiltered settings retain their behavior
- **WHEN** saved settings lack an inline list
- **THEN** the system SHALL treat that list as empty, preserve any file-only filter, and leave eligible traffic unfiltered if no file is configured

#### Scenario: Empty file remains a configured filter
- **WHEN** the configured file is empty and there are no inline domains
- **THEN** no domains SHALL match

### Requirement: Inline domains are validated before firewall setup
The helper SHALL validate inline and file domain sources consistently before installing rules, stripping one trailing dot before checking `HOSTLIST_MAX_LINE_BYTES` (253) so `--hosts` matches `--host`. It SHALL enforce finite hostlist entry-count and line-byte limits. Every non-ignored file line SHALL be a valid domain. An unreadable file or invalid entry SHALL fail startup before firewall installation or backend spawn. Apply & Restart SHALL use the updated inline list.

#### Scenario: 253-byte FQDN with trailing dot accepted in both --host and --hosts
- **WHEN** a 253-byte FQDN with one trailing dot (254 bytes raw) is passed via `--hosts` or `--host`
- **THEN** both sources SHALL accept it consistently

#### Scenario: An unreadable file is not ignored
- **WHEN** a configured domain file is unreadable, exceeds a hostlist limit, or contains an invalid domain
- **THEN** setup SHALL report the offending source without installing rules or starting the backend

#### Scenario: Invalid inline input does not install rules
- **WHEN** an inline domain is invalid
- **THEN** setup SHALL report the invalid input without installing rules or starting the backend

#### Scenario: Apply & Restart uses the edited list
- **WHEN** the user removes the last inline domain and restarts a session with no file configured
- **THEN** the new session SHALL process eligible traffic without a domain filter
