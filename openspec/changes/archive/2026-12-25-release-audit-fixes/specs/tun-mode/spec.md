## MODIFIED Requirements

### Requirement: Failed recovery remains pending
Cleanup failures, timeouts, and unverified ownership SHALL retain the journal and report failure. Cleanup SHALL propagate inspection and mutation errors while attempting independent owned operations. The journal SHALL record controller PID and start ticks. Desktop recovery, automatic `recover`, and `xray-down` SHALL refuse a live foreign controller. The desktop SHALL report that outcome before invoking the helper. Namespace snapshots SHALL reject mid-session IPv6 changes.

#### Scenario: Recovery retry
- **WHEN** cleanup fails and the app restarts after the recorded owner has exited
- **THEN** recovery SHALL retry and clear the marker only after verified success

#### Scenario: Live foreign controller
- **WHEN** another instance requests automatic cleanup while the recorded controller is alive
- **THEN** recovery SHALL preserve the journal and kernel state
- **AND** the desktop SHALL identify the live instance and keep Connect gated

#### Scenario: IPv6 state changes mid-session
- **WHEN** a snapshot observes IPv6 availability different from the session baseline
- **THEN** it SHALL fail without authorizing mutation from the changed snapshot

### Requirement: Journal identity gates helper commands
Automatic Xray helper operations SHALL require a versioned journal and a separately supplied matching UUID. The helper SHALL validate both and all arguments before opening netlink. It SHALL apply core TUN interface and family rules and reject zero-prefix, loopback, and multicast addresses. A supplied bypass UID SHALL match `v2ray-rs-bypass`. Only an explicit operator override SHALL permit legacy cleanup. The desktop SHALL NOT select it.

#### Scenario: Delayed stop observes a replacement journal
- **WHEN** the session ID does not match the journal or an argument fails validation
- **THEN** the helper SHALL refuse without opening netlink or changing the journal

### Requirement: Namespace reservation prevents session collisions
The helper SHALL serialize mutations per network namespace and reserve Xray routing state before backend spawn. It SHALL reject occupied tables, reserved rule priorities, or interface names. The journal SHALL record the reservation's kernel index and session alias. Adoption SHALL require live evidence tied to that reservation independently of journal contents. A device that existed before reservation SHALL NOT be adopted. Missing or mismatched evidence SHALL block automatic mutation.

#### Scenario: Another profile owns the routing namespace
- **WHEN** another session owns the kernel reservation
- **THEN** setup SHALL fail without changing that session's routes, rules, device, or journal

#### Scenario: Reservation tagging was interrupted
- **WHEN** a reservation exists without the recorded session alias
- **THEN** the helper SHALL refuse automatic mutation

#### Scenario: Journal alone cannot authorize adoption
- **WHEN** the named device predates reservation or the live reservation identity does not match
- **THEN** the helper SHALL refuse adoption and retain recovery evidence

### Requirement: Legacy helper override requires root
`--force-legacy` SHALL require effective UID zero. It SHALL limit deletion to app-owned names and routing state. A non-root capability holder SHALL be refused before opening netlink or changing kernel or journal state.

#### Scenario: Unprivileged group member rejected on force-legacy
- **WHEN** a non-root `v2ray-rs` group member requests `--force-legacy`
- **THEN** the helper SHALL report a permission error without opening netlink

#### Scenario: Root operator recovery allowed on force-legacy
- **WHEN** a root operator explicitly requests legacy recovery
- **THEN** cleanup SHALL leave resources outside app-owned names and routing state untouched

### Requirement: Startup preflight checks nosuid on canonical backend and helper paths
Preflight SHALL check file capability support on canonical backend, route helper, and anti-DPI helper paths. Helper search SHALL ignore relative directories and verify protected parents. Grant staging SHALL create parents under `umask 022`, pass `--` before `id` and `getcap` operands, and verify pinned source device and inode on open against prior inspection. Mount parsing SHALL skip malformed rows. ACL probes SHALL NOT deadlock on stderr.

#### Scenario: Symlinked backend pointing onto a nosuid mount is caught at preflight
- **WHEN** a backend path resolves through a symlink to a `nosuid` mount
- **THEN** preflight SHALL refuse before spawn and report the reason

#### Scenario: Helper on a nosuid mount fails preflight cleanly
- **WHEN** the canonical route helper or anti-DPI helper is on a `nosuid` mount
- **THEN** preflight SHALL refuse before spawn and report the reason

#### Scenario: Helper has unprotected parents
- **WHEN** a privileged helper has unprotected parent directories
- **THEN** preflight SHALL refuse before spawn and report the reason

#### Scenario: Relative helper entry or replaced grant source
- **WHEN** helper lookup encounters a relative search directory or grant staging observes an identity change on open
- **THEN** lookup SHALL ignore the relative directory and staging SHALL reject the replaced source

#### Scenario: Blank line in mount table does not abort parsing
- **WHEN** blank or short rows precede the target mount entry
- **THEN** mount inspection SHALL still find the target entry
