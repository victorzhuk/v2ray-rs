# daemon-cli Specification

## Purpose

Defines the headless `v2ray-rsctl` command-line client for operating and managing `v2ray-rsd` over Unix domain sockets with human-readable and `--json` output.

## Requirements

### Requirement: Headless daemon connection and socket discovery
`v2ray-rsctl` SHALL connect to `v2ray-rsd` using the shared socket discovery contract (`--socket` > `V2RAY_RS_SOCKET` > `/run/v2ray-rs/v2ray-rsd.sock` unless non-production `--profile` or directory overrides are supplied > `<runtime_dir>/v2ray-rsd.sock`) without requiring a display server or spawning a daemon implicitly. Unreachable sockets and peer-authorization denials SHALL print an actionable diagnostic naming the target socket path and exit non-zero.

#### Scenario: Daemon socket is unreachable
- **WHEN** `v2ray-rsctl status` targets a socket path where no `v2ray-rsd` is listening
- **THEN** it SHALL exit with a non-zero daemon-unreachable exit code and print the resolved socket path plus guidance to start `v2ray-rsd`

#### Scenario: Peer lacks group authorization on system socket
- **WHEN** an unauthorized user invokes `v2ray-rsctl status` against `/run/v2ray-rs/v2ray-rsd.sock`
- **THEN** it SHALL exit with a non-zero permission/auth exit code explaining `v2ray-rs` group membership

#### Scenario: Daemon hello claims a different UID
- **WHEN** the server identifies a different UID than the Unix socket peer credential
- **THEN** the CLI SHALL exit with code `4` naming the socket and SHALL NOT send the command request

### Requirement: Connection lifecycle, status, and log streaming commands
`v2ray-rsctl` SHALL provide `connect` (default strategy or explicit `--node <id-or-name>`), `disconnect`, `status`, `logs` (snapshot `--tail N` and live `--follow`), and `daemon status|stop`. Live `logs --follow` SHALL stream bounded lossy log batches from `v2ray-rsd`, surface dropped-line notices when backend output outpaces the client, and exit cleanly on `SIGINT`/`SIGTERM`.

#### Scenario: Connect and inspect active session status
- **WHEN** the user runs `v2ray-rsctl connect` followed by `v2ray-rsctl status` against a running `v2ray-rsd`
- **THEN** `status` SHALL report process state, active node/source, backend, strategy, health, and pending restart or cleanup flags

#### Scenario: Ambiguous selector
- **WHEN** a node name matches several nodes
- **THEN** the CLI SHALL exit with code 2, list safe disambiguating identifiers on stderr and leave the session unchanged

#### Scenario: Follow backend logs with drop accounting
- **WHEN** the user runs `v2ray-rsctl logs --follow` while the daemon reports dropped log lines
- **THEN** `v2ray-rsctl` SHALL print streamed lines and indicate the dropped line count without terminating the session

### Requirement: Headless node, subscription, probe, geodata, recovery, and settings commands
`v2ray-rsctl` SHALL provide `node list|add|rm|enable|disable|ping|real-delay`, `sub list|add|refresh|rm`, `geodata status|update`, `tun recover` (including explicit `--operator-release` escape hatch), `config preview` (redacted JSON), and `settings export|import`. `settings import` SHALL validate settings through `v2ray-rsd` before commit and SHALL refuse invalid files without mutating daemon state.

#### Scenario: Import subscription and refresh from headless CLI
- **WHEN** an operator runs `v2ray-rsctl sub add <name> <url>` or `v2ray-rsctl sub add <name> --file <absolute-path>`, then runs `v2ray-rsctl sub refresh`
- **THEN** `v2ray-rsd` SHALL persist the subscription and return the reconciled node count to `v2ray-rsctl`

#### Scenario: Invalid settings import is rejected safely
- **WHEN** an operator runs `v2ray-rsctl settings import <file>` containing an invalid port or TUN address
- **THEN** `v2ray-rsctl` SHALL exit non-zero with the daemon's validation error and existing committed settings SHALL remain unchanged

#### Scenario: Concurrent settings edit
- **WHEN** another client changes settings between baseline capture and import commit
- **THEN** import SHALL return a conflict with exit code 1 and preserve the newer settings unless explicitly forced
- **AND** `--force` SHALL NOT bypass validation or authorization

### Requirement: Bound CLI reads and protect exported settings
The CLI SHALL reject symlinks and non-regular files for settings import and local log tail. It SHALL bound both reads and write settings exports atomically with owner-only permissions.

#### Scenario: Settings file exceeds the input limit
- **WHEN** an import file exceeds the supported size
- **THEN** the CLI SHALL exit with code `2` before sending a settings update

#### Scenario: Follow cannot authenticate
- **WHEN** `logs --tail N --follow` cannot authenticate to the daemon
- **THEN** the CLI SHALL report the connection failure without printing local log contents

### Requirement: Structured JSON output and deterministic exit codes
Every `v2ray-rsctl` subcommand SHALL accept global `--json` and put successful JSON on stdout (NDJSON for `logs --follow`) and diagnostics on stderr. Exit codes SHALL be `0` for success, `2` for usage or validation, `3` for an unreachable socket, `4` for authorization or unsupported protocol version or method, and `1` for other failures, including identity mismatch, malformed replies, and timeouts.

#### Scenario: Machine-readable status output
- **WHEN** a script invokes `v2ray-rsctl --json status`
- **THEN** stdout SHALL contain one valid JSON object describing daemon and connection state with no extra prose mixed into stdout

#### Scenario: Validation failure returns exit code 2
- **WHEN** a caller supplies an invalid proxy URI to `v2ray-rsctl node add`
- **THEN** `v2ray-rsctl` SHALL print the validation error to stderr and exit with code `2`

#### Scenario: Failed JSON request
- **WHEN** a unary command with `--json` fails before producing a result
- **THEN** stdout SHALL remain empty and stderr SHALL exclude credentials and raw subscription URLs
