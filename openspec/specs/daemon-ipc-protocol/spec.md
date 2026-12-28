# daemon-ipc-protocol Specification

## Purpose

Defines the versioned Unix domain socket JSON RPC and streaming protocol, peer authorization contract, and socket discovery rules shared by `v2ray-rsd`, `v2ray-rsctl`, and `v2ray-rs`.

## Requirements

### Requirement: Versioned framed JSON protocol over Unix domain sockets
The protocol crate SHALL define version 1 newline-delimited UTF-8 JSON (4 MiB per frame, 64 KiB per log batch, including LF) framing over Unix domain sockets with an explicit `hello` handshake that negotiates `protocol_version` and capabilities before any stateful RPC runs. Oversized frames and malformed payloads SHALL fail closed without crashing the peer.

#### Scenario: Compatible client completes handshake
- **WHEN** a client opens the daemon socket and sends `hello` with a supported `protocol_version`
- **THEN** the daemon SHALL reply with its server version, negotiated `protocol_version`, runtime mode (`system` or `user`), and profile qualifier plus resolved directory identities for user mode

#### Scenario: Incompatible protocol version is rejected
- **WHEN** a client sends `hello` with an unsupported `protocol_version`
- **THEN** the daemon SHALL return a structured `version_mismatch` error naming the supported range and close the connection

#### Scenario: Oversized frame is rejected
- **WHEN** a peer sends a frame exceeding the protocol's maximum frame byte limit
- **THEN** the receiver SHALL reject the frame with a `payload_too_large` error and close the connection without unbounded allocation

### Requirement: Typed RPC coverage for authoritative daemon operations
The protocol SHALL expose typed request and response envelopes covering workspace snapshots, conflict-checked settings edits, routing/preset/subscription/manual-node mutations, geodata status and refresh, probe actions (TCP ping, Real Delay, Observatory, Geo availability), prerequisite and privilege checks (`probe_privileges`), redacted config preview, session lifecycle (`connect`, `connect_node`, `disconnect`, `apply_and_restart`), TUN/anti-DPI recovery, and daemon status/shutdown.

#### Scenario: Conflict-checked settings mutation carries expected baseline
- **WHEN** a client submits a settings update carrying an expected settings baseline that no longer matches committed daemon state
- **THEN** the daemon SHALL reject the mutation with a `settings_conflict` error containing the latest committed settings snapshot and revision sequence

#### Scenario: Initial snapshot overlaps a commit
- **WHEN** a workspace mutation commits while a client subscribes
- **THEN** the client SHALL receive the commit in its revisioned snapshot or as a subsequent ordered event
- **AND** snapshots larger than one frame SHALL transfer in bounded parts from one revision and become visible only when complete

#### Scenario: Unknown method returns structured error
- **WHEN** a client invokes an unrecognized RPC method name
- **THEN** the daemon SHALL reply with a structured `unknown_method` error carrying the request ID while keeping the connection usable

### Requirement: Dual-lane event and bounded lossy log streaming
The protocol SHALL deliver asynchronous daemon updates over two logically separated lanes: a reliable control lane for state transitions, health updates, DNS pins, workspace snapshots, probe results, and advisories, and a bounded lossy log lane that carries explicit dropped-line counts. Slow log readers SHALL NOT delay or block control-lane events.

#### Scenario: Log burst overlaps state transition
- **WHEN** a client subscribes to both control events and backend logs while backend output exceeds the subscriber's log buffer
- **THEN** the daemon SHALL drop oldest excess log entries for that subscriber, report the exact dropped count on the log lane, and deliver every control event without loss

#### Scenario: A control subscriber stalls
- **WHEN** a subscriber exhausts its bounded control queue
- **THEN** the daemon SHALL close that subscription without blocking other clients
- **AND** the client SHALL resynchronize from a fresh snapshot before applying further events

#### Scenario: Unsubscribed client receives no stream traffic
- **WHEN** a short-lived client performs request/response RPCs without subscribing to event or log streams
- **THEN** the daemon SHALL send only replies matching that client's request IDs

### Requirement: Peer authorization via socket permissions and SO_PEERCRED
Every daemon connection SHALL verify OS-enforced peer credentials via `SO_PEERCRED` in addition to filesystem permissions on the socket and its parent directory. System-mode sockets SHALL permit UID `0`, the daemon service UID, or peers belonging to the `v2ray-rs` group; user-mode sockets SHALL permit only peers with the daemon's own effective UID.

#### Scenario: Unauthorized local user connects to system socket
- **WHEN** a process whose UID is neither `0` nor the daemon UID and whose primary and supplementary groups exclude `v2ray-rs` connects to a system-mode socket
- **THEN** the daemon SHALL refuse the connection before processing any RPC and close the stream

#### Scenario: Authorized v2ray-rs group member connects to system socket
- **WHEN** a non-root user enrolled in the `v2ray-rs` group connects to a system-mode socket
- **THEN** the daemon SHALL accept the connection and proceed to the `hello` handshake

#### Scenario: Different user connects to user-mode socket
- **WHEN** a process with a different effective UID connects to a user-mode socket
- **THEN** the daemon SHALL reject the connection before processing any RPC

### Requirement: Deterministic client socket discovery
The protocol crate SHALL provide one shared socket-resolution rule for CLI and GUI clients: explicit `--socket` flag wins over `V2RAY_RS_SOCKET`, then the system socket `/run/v2ray-rs/v2ray-rsd.sock` when present unless a non-production `--profile` or any directory override is active, and finally the active profile's user socket `<runtime_dir>/v2ray-rsd.sock`.

#### Scenario: Explicit socket override wins
- **WHEN** both `/run/v2ray-rs/v2ray-rsd.sock` and `--socket /var/tmp/custom.sock` are available
- **THEN** discovery SHALL select `/var/tmp/custom.sock`

#### Scenario: Non-production profile skips system socket
- **WHEN** `/run/v2ray-rs/v2ray-rsd.sock` exists and the caller specifies `--profile dev` or a `--runtime-dir` override without either explicit socket setting
- **THEN** discovery SHALL bypass the system socket and target the profile's `<runtime_dir>/v2ray-rsd.sock`

#### Scenario: Default production launch prefers active system socket
- **WHEN** no `--socket`, `V2RAY_RS_SOCKET`, non-production profile, or directory override is set and `/run/v2ray-rs/v2ray-rsd.sock` is present
- **THEN** discovery SHALL target `/run/v2ray-rs/v2ray-rsd.sock`

#### Scenario: Selected endpoint denies access
- **WHEN** an explicit or system endpoint denies access or fails negotiation
- **THEN** the client SHALL report that endpoint and SHALL NOT retry against a different daemon

#### Scenario: User endpoint belongs to another workspace
- **WHEN** automatic discovery reaches a daemon with a different profile or resolved directory set
- **THEN** the client SHALL reject the mismatch before sending workspace requests or starting another daemon
