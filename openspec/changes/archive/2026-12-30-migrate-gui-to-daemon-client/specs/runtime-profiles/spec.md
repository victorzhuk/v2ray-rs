## ADDED Requirements

### Requirement: Profile-scoped daemon socket path and system socket bypass
Each user runtime profile SHALL place its daemon socket at `<runtime_dir>/v2ray-rsd.sock`. When any non-production profile (`Development`, `Test`, `Custom`) or any per-directory path override is active and no explicit `--socket`/`V2RAY_RS_SOCKET` is supplied, both `v2ray-rs` and `v2ray-rsctl` SHALL bypass `/run/v2ray-rs/v2ray-rsd.sock` and connect exclusively to that profile's `<runtime_dir>/v2ray-rsd.sock`.

#### Scenario: Development profile isolates from running system daemon
- **WHEN** a system `v2ray-rsd` is listening at `/run/v2ray-rs/v2ray-rsd.sock` and a user runs `v2ray-rs --profile dev`
- **THEN** `v2ray-rs` SHALL ignore the system socket and connect to (or auto-spawn) the development profile daemon at `<dev_runtime_dir>/v2ray-rsd.sock`

#### Scenario: Directory overrides isolate from system daemon
- **WHEN** a system `v2ray-rsd` is listening and a test launches `v2ray-rs --runtime-dir /var/tmp/iso-run ...`
- **THEN** `v2ray-rs` SHALL bypass `/run/v2ray-rs/v2ray-rsd.sock` and target `/var/tmp/iso-run/v2ray-rsd.sock`

## MODIFIED Requirements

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
