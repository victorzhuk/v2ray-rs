# Spec: Runtime Profiles

## Purpose

Support selectable runtime profiles with isolated directories, App ID/qualifier, per-directory overrides, and non-production icon install opt-out.

## Requirements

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

### Requirement: Profile-scoped App ID and qualifier
The system SHALL derive both on-disk directory qualifier and desktop App ID from active profile so that different profiles never share storage or tray entries.

#### Scenario: Production qualifier
- **WHEN** active profile is `Production`
- **THEN** storage qualifier SHALL be `v2ray-rs` and App ID SHALL be `com.github.v2ray-rs`

#### Scenario: Development qualifier
- **WHEN** active profile is `Development`
- **THEN** storage qualifier SHALL be `v2ray-rs-dev` and App ID SHALL be `com.github.v2ray-rs.dev`

#### Scenario: Custom profile qualifier
- **WHEN** active profile is `Custom("qa")`
- **THEN** storage qualifier SHALL be `v2ray-rs-qa` and App ID SHALL be `com.github.v2ray-rs.qa`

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

### Requirement: Profile-scoped daemon socket path and system socket bypass
Each user runtime profile SHALL place its daemon socket at `<runtime_dir>/v2ray-rsd.sock`. When any non-production profile (`Development`, `Test`, `Custom`) or any per-directory path override is active and no explicit `--socket`/`V2RAY_RS_SOCKET` is supplied, both `v2ray-rs` and `v2ray-rsctl` SHALL bypass `/run/v2ray-rs/v2ray-rsd.sock` and connect exclusively to that profile's `<runtime_dir>/v2ray-rsd.sock`.

#### Scenario: Development profile isolates from running system daemon
- **WHEN** a system `v2ray-rsd` is listening at `/run/v2ray-rs/v2ray-rsd.sock` and a user runs `v2ray-rs --profile dev`
- **THEN** `v2ray-rs` SHALL ignore the system socket and connect to (or auto-spawn) the development profile daemon at `<dev_runtime_dir>/v2ray-rsd.sock`

#### Scenario: Directory overrides isolate from system daemon
- **WHEN** a system `v2ray-rsd` is listening and a test launches `v2ray-rs --runtime-dir /var/tmp/iso-run ...`
- **THEN** `v2ray-rs` SHALL bypass `/run/v2ray-rs/v2ray-rsd.sock` and target `/var/tmp/iso-run/v2ray-rsd.sock`

### Requirement: Tray and icon install opt-out for non-production
The system SHALL NOT install icons into user's shared `XDG_DATA_HOME/icons/hicolor` for non-production profiles unless `--install-icons` or `V2RAY_RS_INSTALL_ICONS=1` is set.

#### Scenario: Development build does not pollute shared icon theme
- **WHEN** active profile is `Development` and no install-icons flag is set
- **THEN** system SHALL NOT write any files under `XDG_DATA_HOME/icons/`

#### Scenario: Development build with explicit opt-in
- **WHEN** active profile is `Development` and `--install-icons` is set
- **THEN** system SHALL install icons under App ID `com.github.v2ray-rs.dev`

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

### Requirement: Directory-overridden instances bypass session-bus uniqueness
When any per-directory path override is active, the desktop application SHALL register without session-bus application uniqueness so an isolated directory-override instance starts its own window alongside a running default instance of the same profile while still enforcing the per-directory instance lock.

#### Scenario: Overridden directories launch alongside running default instance
- **WHEN** a default `production` instance already owns `com.github.v2ray-rs` on the session bus and a second process starts with `--config-dir`, `--data-dir`, `--cache-dir`, `--runtime-dir`, and `--state-dir` pointing to an isolated directory set
- **THEN** the second process SHALL open its own application window bound to the overridden directories instead of activating the primary instance and exiting

#### Scenario: Duplicate launch on the same overridden runtime directory still locks
- **WHEN** a second process starts with the same `--runtime-dir` already locked by a running overridden instance
- **THEN** startup SHALL refuse with exit code 75 naming the holding PID

### Requirement: Desktop activation preserves profile ownership across builds
Installed and development renderers SHALL share profile identity and `runtime_dir/v2ray-rs-ui.lock` independently of `v2ray-rsd`'s `v2ray-rs.lock`. Only `v2ray-rsd` SHALL own workspace persistence, migrations, recovery, and background services. Directory overrides SHALL bypass session-bus uniqueness while keeping per-directory locks. Reset commands SHALL NOT be handed off.

#### Scenario: A second renderer launches on default paths
- **WHEN** the UI lock is held but an ordinary launch initially finds no registered primary
- **THEN** it SHALL retry within the deadline
- **AND** if accepted, it SHALL forward the token, restore the existing window, and exit with code `0` without changing profile data

#### Scenario: No accepting primary
- **WHEN** activation times out or is bypassed and the UI lock is held
- **THEN** the caller SHALL exit with code `75` and report the holder PID or an unknown holder without changing the stamp

#### Scenario: Isolated profile and icon installation
- **WHEN** two launches use isolated directory sets for the same profile
- **THEN** they SHALL open independently with distinct tray identities, distinct user daemons, and their own icon and storage settings

#### Scenario: Reset races with daemon startup
- **WHEN** a confirmed offline reset competes for the same profile with daemon startup
- **THEN** reset SHALL hold both profile locks through completion or refuse before modifying profile files
- **AND** the GUI SHALL NOT reset a system daemon workspace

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
