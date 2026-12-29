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

### Requirement: Explicit subscription refresh
The daemon SHALL accept `subscription_refresh` with one subscription ID. It SHALL reconcile the current source and return the committed revision and the node, added, removed, and unchanged counts.

#### Scenario: Explicit refresh commits one revision
- **WHEN** a client requests refresh of a known subscription whose source can be read
- **THEN** the daemon SHALL commit the reconciled subscription in one revision and return the committed counts
- **AND** it SHALL NOT replace a source that changed during the fetch

### Requirement: Manual node import by proxy URI
The daemon SHALL accept `manual_node_import` with a proxy URI and an optional remark. It SHALL validate the parsed node before storing it.

#### Scenario: Invalid URI is rejected without mutation
- **WHEN** a client submits an invalid proxy URI
- **THEN** the daemon SHALL return `validation_failed` without echoing the URI or changing the workspace

### Requirement: Add replies identify the committed item
The `subscription_add` and `manual_node_import` replies SHALL include the committed `revision` and item `id`. Clients SHALL use that `id` to identify the added item.

#### Scenario: Another client adds an item concurrently
- **WHEN** another mutation adds a different item before the caller reads the resulting workspace
- **THEN** the caller SHALL still identify its own added item

### Requirement: Recover the daemon's authoritative target
The daemon SHALL accept `recover_pending` with the expected recovery kind and the operator release decision. It SHALL check authorization, verify that the pending kind still matches, and resolve the target under the mutation lock. TUN recovery SHALL require explicit operator release and use the journal target, or the validated configured fallback when no authoritative journal target exists.

#### Scenario: TUN settings changed after journal creation
- **WHEN** an authorized client confirms TUN release and the configured target differs from the journal
- **THEN** the daemon SHALL validate and use the journal target rather than the configured target

#### Scenario: Recovery state changed before release
- **WHEN** the current pending kind differs from the requested expected kind
- **THEN** the daemon SHALL reject recovery without running a helper

### Requirement: Session health in daemon status
The `daemon_status` response SHALL expose optional session health with a boolean verdict and optional detail. Clients SHALL accept responses without the health field.

#### Scenario: Health verdict is available in status
- **WHEN** the current session reports a health verdict
- **THEN** `daemon_status` SHALL report that verdict and its detail for the same session

### Requirement: Client reports authorization on early hello closure
The shared daemon client SHALL classify a peer close before the hello response as an authorization failure naming the target socket.

#### Scenario: Unauthorized peer is closed before hello
- **WHEN** the daemon closes an unauthorized peer before sending a hello response
- **THEN** the client SHALL report the failure without trying another socket
