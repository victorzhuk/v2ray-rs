## MODIFIED Requirements

### Requirement: Profile selection
The system SHALL select an `AppProfile` (`Production`, `Development`, `Test`, or `Custom(name)`) at startup using resolution order: `--profile` CLI flag > `V2RAY_RS_PROFILE` env > legacy `V2RAY_RS_DEV` env > compile-time default (`Development` for debug builds, `Production` for release builds). Custom profile names SHALL start with an ASCII lowercase letter (`[a-z]`) so derived D-Bus/GLib IDs remain valid, and SHALL reject reserved names including `"dev"` so custom profiles cannot collide with `Development`.

#### Scenario: Default release build
- **WHEN** binary is built in release mode and started with no CLI flags or env overrides
- **THEN** system SHALL resolve profile to `Production`

#### Scenario: Default debug build
- **WHEN** binary is built in debug mode and started with no CLI flags or env overrides
- **THEN** system SHALL resolve profile to `Development`

#### Scenario: CLI flag wins over env
- **WHEN** binary is started with `--profile test` and `V2RAY_RS_PROFILE=production`
- **THEN** system SHALL resolve profile to `Test`

#### Scenario: Legacy env still maps to development
- **WHEN** binary is started with `V2RAY_RS_DEV=1` and no other profile signal
- **THEN** system SHALL resolve profile to `Development` and SHALL log a deprecation warning naming replacement env var

#### Scenario: Invalid custom profile name is rejected
- **WHEN** binary is started with `--profile "Bad Name!"`, `--profile "9app"`, or `--profile "dev"` (as a custom profile)
- **THEN** system SHALL refuse to start (or prevent collision with `Development`) and print a message naming allowed character set

### Requirement: XDG runtime and state directory fallback
The system SHALL resolve the runtime and state directories through an injectable environment source. When `XDG_RUNTIME_DIR` is present, non-empty, and absolute, `runtime_dir` SHALL be that directory joined with the active profile's qualifier; otherwise, `runtime_dir` SHALL fall back to `data_dir/runtime`. When `XDG_STATE_HOME` is present, non-empty, and absolute, `state_dir` SHALL be that directory joined with the qualifier; otherwise, `state_dir` SHALL fall back to `data_dir/state`. Because resolution reads through the injected source rather than the process environment directly, the fallback SHALL be verifiable without mutating process-global environment variables.

#### Scenario: XDG_RUNTIME_DIR present
- **WHEN** the environment source reports an absolute non-empty value for `XDG_RUNTIME_DIR`
- **THEN** `runtime_dir` SHALL be that value joined with the active profile's qualifier

#### Scenario: XDG_RUNTIME_DIR absent
- **WHEN** the environment source omits `XDG_RUNTIME_DIR` or reports `""` or a relative path
- **THEN** `runtime_dir` SHALL fall back to `data_dir/runtime`

#### Scenario: XDG_STATE_HOME present
- **WHEN** the environment source reports an absolute non-empty value for `XDG_STATE_HOME`
- **THEN** `state_dir` SHALL be that value joined with the active profile's qualifier

#### Scenario: XDG_STATE_HOME absent
- **WHEN** the environment source omits `XDG_STATE_HOME` or reports `""` or a relative path
- **THEN** `state_dir` SHALL fall back to `data_dir/state`

#### Scenario: Fallback verified without touching process environment
- **WHEN** a test supplies an environment source that omits `XDG_RUNTIME_DIR` and `XDG_STATE_HOME`
- **THEN** the resolver SHALL return the `data_dir` fallbacks without reading or mutating the real process environment

### Requirement: Instance stamp stays accurate and legacy files are cleaned up
Each successful start SHALL refresh `build_version`. The app SHALL create missing destinations and atomically migrate legacy configs, geodata (including subdirectories such as `rule-sets/`), PID files, and snapshots from `data_dir` without following symlinks. It SHALL skip legacy paths equal to or inside the destination. It SHALL remove a source only after its destination commits or a verified current file supersedes it. Relocated generated configs SHALL be owner-only.

#### Scenario: Stamp reflects the running build
- **WHEN** startup succeeds with an older stamp
- **THEN** the app SHALL update `build_version` to the running build

#### Scenario: Relocation skips symlinks and preserves subdirectories
- **WHEN** a legacy directory contains a symlink or a `rule-sets/` subdirectory
- **THEN** relocation SHALL NOT follow or `chmod` the symlink target and SHALL preserve/migrate `rule-sets/` contents instead of deleting them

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
