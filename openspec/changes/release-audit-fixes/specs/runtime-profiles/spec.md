## MODIFIED Requirements

### Requirement: Per-directory path overrides
The system SHALL allow independent overrides for `config_dir`, `data_dir`, `cache_dir`, `runtime_dir`, and `state_dir`. CLI flags SHALL take precedence over environment overrides, then profile-derived defaults. Unspecified paths SHALL keep their defaults. Overrides SHALL resolve to absolute paths. Validation SHALL reject the filesystem root, empty values, NUL, existing non-directory targets, and colliding directory roles, including aliases.

#### Scenario: Override only runtime directory
- **WHEN** a valid runtime override is supplied
- **THEN** the other four roles SHALL retain their defaults

#### Scenario: Env var overrides default but loses to CLI flag
- **WHEN** the CLI and environment supply different valid data directories
- **THEN** the CLI path SHALL take precedence

#### Scenario: Reject relative override paths
- **WHEN** an override is relative after expansion, resolves to `/`, is invalid, or collides with another role
- **THEN** startup SHALL refuse it before migration and explain the invalid path or role collision

### Requirement: Instance stamp stays accurate and legacy files are cleaned up
Each successful start SHALL refresh `build_version`. The app SHALL create missing destinations and atomically migrate legacy configs, geodata, PID files, and snapshots from `data_dir` one file at a time. It SHALL skip legacy paths equal to or inside the destination. It SHALL remove a source only after its destination commits or a verified current file supersedes it. Relocated generated configs SHALL be owner-only.

#### Scenario: Stamp reflects the running build
- **WHEN** startup succeeds with an older stamp
- **THEN** the app SHALL update `build_version` to the running build

#### Scenario: Relocation into a missing destination directory
- **WHEN** a legacy generated directory exists without a current destination
- **THEN** startup SHALL create the destination and migrate each file
- **AND** it SHALL remove the old directory only if empty

#### Scenario: Populated destination still clears legacy copies
- **WHEN** the destination already contains a current counterpart for a legacy file
- **THEN** the legacy counterpart MAY be removed without replacing current data
- **AND** unrelated legacy files SHALL remain until migrated

#### Scenario: Aliased or failed relocation
- **WHEN** the legacy directory equals or lies within the destination, or a file does not commit
- **THEN** relocation SHALL preserve the destination and every unmigrated source

### Requirement: Desktop activation preserves profile ownership across builds
Installed and development renderers SHALL use the same profile identity and lock policy. Only the owner SHALL initialize the workspace, migrate files, recover sessions, or start background services. Directory overrides SHALL bypass session-bus uniqueness while keeping the runtime lock. On default-path contention, ordinary graphical activation SHALL retry within a bounded registration window and forward the compositor activation token when supplied. Reset commands SHALL NOT be handed off.

#### Scenario: A second renderer launches on default paths
- **WHEN** the runtime lock is held but an ordinary launch initially finds no registered primary
- **THEN** it SHALL retry within the deadline
- **AND** if accepted, it SHALL forward the token, restore the existing window, and exit with code `0` without changing profile data

#### Scenario: No accepting primary
- **WHEN** activation times out or is bypassed and the runtime lock is held
- **THEN** the caller SHALL exit with code `75` and report the holder PID or an unknown holder without changing the stamp

#### Scenario: Isolated profile and icon installation
- **WHEN** two launches use isolated directory sets for the same profile
- **THEN** they SHALL open independently with distinct tray identities and their own icon and storage settings

### Requirement: Non-graphical command paths
Help, version, and supported reset operations SHALL retain their headless output, exit, locking, and confirmation semantics. Reset SHALL reject overlapping roots before deleting anything. Every reset pass SHALL preserve the acquired lock path and its ancestors.

#### Scenario: Help on a headless host
- **WHEN** the installed command receives `--help` or `--version` headlessly
- **THEN** it SHALL print the requested output and exit successfully without launching a frontend or backend

#### Scenario: Reset without confirmation
- **WHEN** acknowledgement is missing or reset roots overlap
- **THEN** reset SHALL refuse without modifying profile contents or opening a window

#### Scenario: Reset traverses the runtime directory
- **WHEN** a confirmed reset reaches the acquired lock or an ancestor
- **THEN** reset SHALL preserve the lock and all ancestors needed to reach it
