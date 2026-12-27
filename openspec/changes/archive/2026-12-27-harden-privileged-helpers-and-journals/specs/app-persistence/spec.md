## MODIFIED Requirements

### Requirement: Versioned TUN ownership journal
The system SHALL write `tun_session.v1.json` atomically through a pinned, verified owner-only `0700` parent directory (`O_DIRECTORY | O_NOFOLLOW` + `openat`/`renameat`, rejecting empty/relative parents). It SHALL record version, session identity, boot, network-namespace, and PID-namespace identity, controller process identity (`pid > 1 && pid <= i32::MAX` and `ppid > 1` for `parent()`), device and reservation indices, phase, observed route/rule objects, and pending addition intent. A different application run SHALL NOT resume unfinished state without recovery.

#### Scenario: Mutation is interrupted
- **WHEN** the application or helper exits after recording intent
- **THEN** pending intent SHALL survive reload and SHALL NOT be assumed complete

#### Scenario: Shared netns with separate PID namespace refuses cleanup
- **WHEN** a container shares `/proc/self/ns/net` with a different `/proc/self/ns/pid`
- **THEN** automatic cleanup SHALL refuse instead of treating the foreign PID-namespace controller as dead

#### Scenario: Controller identity changed
- **WHEN** a different application process tries to reuse unfinished recovery state
- **THEN** preparation SHALL refuse without replacing the prior journal

### Requirement: Unsafe journal reads fail closed
Journal reads SHALL be bounded, check `metadata.uid() == libc::geteuid()`, and refuse symlinks, nonregular files, permissive modes, and ownership mismatches. `controller_is_foreign_and_alive` SHALL confirm `/proc/<pid>/stat` `NotFound` via `kill(pid, 0) == ESRCH` and fail closed on ambiguous probes (such as `hidepid=2`). Unsupported versions, malformed records, epoch/PID-namespace mismatches with outstanding ownership, and failed recovery SHALL retain the original journal and refuse automatic mutation.

#### Scenario: Boot or namespace differs
- **WHEN** outstanding ownership or pending intent belongs to another boot, network namespace, or PID namespace
- **THEN** automatic mutation SHALL be refused and the journal SHALL remain intact

#### Scenario: Hidden proc entry does not mark live controller dead
- **WHEN** `/proc/<pid>/stat` returns `NotFound` while `kill(pid, 0)` does not return `ESRCH`
- **THEN** `controller_is_foreign_and_alive` SHALL return an error instead of `Ok(false)`

#### Scenario: Fresh start after a finished session from another epoch
- **WHEN** a valid journal from another boot or namespace records Complete with no resources or pending intent
- **THEN** session preparation SHALL replace the journal with a fresh session identity without changing kernel state

#### Scenario: Fresh start after an unstarted sing-box session
- **WHEN** a valid sing-box Prepared journal has no device index, reservation index, resources, or pending intent
- **THEN** session preparation SHALL replace that journal without kernel cleanup, even after a boot or namespace change

#### Scenario: Journal cannot be safely interpreted
- **WHEN** a journal is malformed or from an unsupported version
- **THEN** the system SHALL report pending recovery without deleting or overwriting it
