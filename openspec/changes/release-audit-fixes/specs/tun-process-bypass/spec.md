## MODIFIED Requirements

### Requirement: Dedicated bypass user and per-UID policy rule
The system SHALL provide an unprivileged `v2ray-rs-bypass` account. The app SHALL pass its UID when present. Before opening netlink, the route helper SHALL verify any supplied UID against that account. It SHALL route that UID to the main table before the unmarked-to-main rule for each applicable family and remove the bypass rule on down or recovery. An absent account without a supplied UID SHALL NOT block connection.

#### Scenario: Bypass rule installed on xray TUN up
- **WHEN** Xray TUN starts with the bypass account UID
- **THEN** the helper SHALL install the rule for IPv4 and for IPv6 when an IPv6 tunnel address is configured

#### Scenario: Incorrect bypass UID
- **WHEN** the helper receives a UID that is not the dedicated account
- **THEN** it SHALL reject the request before opening netlink

#### Scenario: Bypass user absent
- **WHEN** the dedicated account is absent and no bypass UID was supplied
- **THEN** TUN startup SHALL proceed without a bypass rule

#### Scenario: Bypass rule removed on down and recover
- **WHEN** the helper tears down owned Xray TUN routing
- **THEN** it SHALL remove the owned per-UID rule with the other owned rules

### Requirement: Launch tools outside the tunnel via a setuid wrapper
The setuid `v2ray-rs-run` wrapper SHALL require an absolute executable path. It SHALL change its working directory to `/` before `execvp`. It SHALL drop real, effective, and saved UID and GID to `v2ray-rs-bypass` and SHALL pass no elevated privileges. The target and its descendants SHALL inherit the bypass identity. Wrapper lookup SHALL prefer the executable sibling and otherwise use eligible absolute search directories.

#### Scenario: Wrapper drops privilege then executes
- **WHEN** the wrapper receives an absolute command and the privilege drop succeeds
- **THEN** it SHALL execute from `/` under the bypass account

#### Scenario: Children inherit the bypass identity
- **WHEN** the target creates a child process
- **THEN** the child SHALL inherit the bypass identity

#### Scenario: Relative command
- **WHEN** `command[0]` is relative or a bare name
- **THEN** the wrapper SHALL reject it without executing the target

### Requirement: Setuid wrapper verifies identity drop and sanitizes environment
The wrapper SHALL verify all real, effective, and saved IDs and cleared supplementary groups before executing the target. It SHALL preserve only allowlisted environment variables. The allowlist SHALL include `PATH`, `HOME`, `USER`, `LOGNAME`, `TERM`, `LANG`, valid `LC_*` names, `DISPLAY`, `WAYLAND_DISPLAY`, `XDG_RUNTIME_DIR`, `DBUS_SESSION_BUS_ADDRESS`, and `XAUTHORITY`. Identity-related values SHALL reflect the dropped context.

#### Scenario: Wrapper verifies UID and GID drop
- **WHEN** any required identity check fails
- **THEN** the wrapper SHALL refuse to execute the target

#### Scenario: Untrusted environment variables stripped
- **WHEN** the inherited environment includes unsafe variables
- **THEN** the wrapper SHALL drop them without removing allowed desktop session variables

### Requirement: Setuid wrapper closes inherited file descriptors before execution
Before `execvp`, the wrapper SHALL close inherited descriptors greater than two using `close_range` or its procfs fallback. If neither method succeeds, it SHALL abort without executing the target.

#### Scenario: Open caller descriptor >= 3 is closed across wrapper execution
- **WHEN** the caller supplies an open descriptor greater than two
- **THEN** the target SHALL inherit no such caller descriptor

#### Scenario: Both closure methods fail
- **WHEN** neither `close_range` nor the procfs fallback can close inherited descriptors
- **THEN** the wrapper SHALL report failure without executing the target
