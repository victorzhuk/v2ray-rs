## Purpose

Provide on-demand end-to-end HTTP delay probes through an ephemeral backend instance and persist per-node results.

## Requirements

### Requirement: On-demand real-delay probe per node
The system SHALL provide a user-triggered "Real Delay" latency probe that measures the end-to-end wall-clock time of an HTTP request issued through each tested proxy node, including the proxy protocol handshake, TLS negotiation, and HTTP round trip. The system SHALL NOT implement any proxy protocol in v2ray-rs itself; it SHALL delegate the dial through the installed backend binary.

#### Scenario: User runs Real Delay on a selection of nodes
- **WHEN** the user invokes the "Test Real Delay" action on one or more enabled subscription nodes or manual nodes
- **THEN** the system SHALL produce, for each tested node, either a duration in milliseconds or a failure indicator, and SHALL surface the result to the UI without blocking other user actions

#### Scenario: Real Delay does not disturb the active connection
- **WHEN** the user invokes "Test Real Delay" while the user-facing backend process is running
- **THEN** the system SHALL NOT stop, restart, or reconfigure the user-facing backend process, and the active connection SHALL remain established

### Requirement: Ephemeral isolated backend for probes
Real Delay SHALL use a short-lived backend separate from the user session. Its API SHALL bind only to a port assigned by binding `127.0.0.1:0`. It SHALL expose no user inbound, persist no PID file, and send no state to the tray or main log buffer. The runner SHALL continuously drain the backend's `stderr` into a bounded ring buffer (at most 64 KiB) from `start()` until exit/stop so verbose backends cannot deadlock on a full pipe, and SHALL bound API readiness `TcpStream::connect` calls by the startup deadline. Unexpected exits SHALL be reported without restart. The runner SHALL retain the single-backend slot, temporary config, and child until bounded stop confirms reap, including after cancellation.

#### Scenario: Verbose stderr does not deadlock a probe batch
- **WHEN** an ephemeral probe backend emits more than 64 KiB on `stderr` during a batch
- **THEN** `ProbeRunner` SHALL keep draining into a bounded buffer and finish the batch without deadlocking

#### Scenario: Probe session lifecycle
- **WHEN** the probe starts
- **THEN** it SHALL use a temporary config and wait at most two seconds for loopback API readiness
- **AND** on completion it SHALL send SIGTERM, escalate to SIGKILL after five seconds if needed, and remove the config after reap

#### Scenario: Drop kills orphan probe
- **WHEN** the probe is cancelled, panics, or shuts down with a live child
- **THEN** the runner SHALL terminate the child and retain its slot and config until reap is confirmed

#### Scenario: Crash recovery is disabled for probes
- **WHEN** the isolated backend exits unexpectedly
- **THEN** unfinished probes SHALL report failure without a backend restart

#### Scenario: API bound only to loopback
- **WHEN** an ephemeral probe backend starts
- **THEN** its API SHALL listen only on `127.0.0.1`

### Requirement: Bulk probe per session
The system SHALL test all selected nodes through a single ephemeral backend instance per session. The system SHALL NOT spawn one backend per node.

#### Scenario: Multiple nodes in one session
- **WHEN** the user selects N enabled nodes for Real Delay testing
- **THEN** the system SHALL include all N nodes as outbounds in one generated probe config, start one ephemeral backend, drive N parallel HTTP delay queries via the backend's API, and collect all results before terminating the backend

#### Scenario: Single-session concurrency limit
- **WHEN** a Real Delay session is already running and the user invokes "Test Real Delay" again
- **THEN** the system SHALL either queue the new request behind the in-flight session or reject it with a user-visible toast; it SHALL NOT spawn a second ephemeral backend in parallel

### Requirement: Backend-specific probe transport
The system SHALL use the installed backend's native delay-test surface to perform the HTTP probe:
- For `sing-box` it SHALL use the Clash-compatible API (`GET /proxies/{tag}/delay?url=<test_url>&timeout=<ms>`), skip issuing API requests for omitted outbound indices, surface diagnostic text when client creation or all API requests fail, and require the binary to expose `clash_api`.
- For `xray` (and v2ray-core ≥ 5) it SHALL use `burstObservatory` (or `observatory` as a fallback) declared in the probe config and read results from the backend's API.

#### Scenario: sing-box probe round trip
- **WHEN** the installed backend is sing-box with `clash_api` available and a probe session runs against a node tagged `node-3`
- **THEN** the system SHALL issue `GET http://127.0.0.1:<port>/proxies/node-3/delay?url=<configured_url>&timeout=<configured_ms>` and SHALL parse the returned `delay` field (in ms) as the result

#### Scenario: sing-box skips omitted indices and surfaces total API failure
- **WHEN** a sing-box probe batch omits index 0 or fails Clash API client initialization
- **THEN** no request SHALL be sent for `probe-0` and total API failure SHALL produce a non-empty diagnostic

#### Scenario: xray probe round trip
- **WHEN** the installed backend is xray and a probe session runs
- **THEN** the system SHALL declare `burstObservatory` (or `observatory`) referencing the probed outbound tags with `probeUrl` set to the configured URL, wait at least one probe interval plus the configured timeout, then fetch the observation report from the backend's API and map each tag's recorded delay to the corresponding node

### Requirement: Graceful degradation when backend lacks support
The system SHALL detect whether the installed backend exposes the required delay-test surface and SHALL disable the Real Delay action with a user-visible explanation when it does not.

#### Scenario: sing-box without clash_api
- **WHEN** the installed sing-box binary is built without the `with_clash_api` tag and the user invokes "Test Real Delay"
- **THEN** the system SHALL surface a toast explaining that the binary lacks Clash API support and SHALL link to documentation, and SHALL keep the TCP-ping action available

#### Scenario: v2ray-core legacy without observatory
- **WHEN** the installed backend is a v2ray-core build without observatory support
- **THEN** the system SHALL hide or disable the Real Delay action for that backend and SHALL show "Real Delay not supported by this backend" in the affected menus

### Requirement: Probe test URL and timeout are configurable
Real Delay SHALL accept a configured HTTP or HTTPS test URL and timeout. Defaults SHALL be `https://www.gstatic.com/generate_204` and 5000 ms. URL validation SHALL require a valid host and refuse credentials, fragments, and malformed or control-containing input. Preferences SHALL apply that validation before saving and SHALL reject timeouts below 500 ms.

#### Scenario: Default Real Delay settings
- **WHEN** the user has no saved Real Delay settings
- **THEN** the probe SHALL use `https://www.gstatic.com/generate_204` and 5000 ms

#### Scenario: User changes test URL
- **WHEN** a valid URL and timeout commit
- **THEN** subsequent probes SHALL use the exact saved values

#### Scenario: Invalid URL rejected
- **WHEN** a user enters an invalid URL or a timeout below 500 ms
- **THEN** Preferences SHALL report validation failure without persisting the edit

### Requirement: Per-node Real Delay result persistence
The system SHALL persist the most recent Real Delay sample per subscription node and per manual node in the latency snapshot file alongside the existing TCP sample, keyed by stable node identity. A missing or stale sample SHALL be representable as "unknown" without conflating it with a successful zero-ms result.

#### Scenario: Sample is written after a successful probe
- **WHEN** a Real Delay probe returns a duration for a given node
- **THEN** the system SHALL update that node's `last_real_delay_ms` to the duration and SHALL persist the change atomically to the latency snapshot file

#### Scenario: Sample is cleared on probe failure
- **WHEN** a Real Delay probe times out or the backend reports an error for a given node
- **THEN** the system SHALL record the failure (either by clearing `last_real_delay_ms` to `None` or by leaving the previous successful sample intact, per implementation choice documented in the design), and SHALL NOT record a misleading zero-ms result

#### Scenario: Startup hydration of Real Delay
- **WHEN** the app launches and the latency snapshot file contains `last_real_delay_ms` values
- **THEN** each affected node SHALL display its previously recorded Real Delay value in the subscriptions UI without requiring a fresh probe

### Requirement: Egress address is detected during probe sessions
A Real Delay probe session SHALL additionally determine, for each tested node, the public egress address and location code observed by that node, by issuing one HTTP request through a per-node loopback inbound routed exclusively to that node's outbound and parsing the reply of a built-in IP-echo endpoint. The egress result SHALL be reported alongside the node's delay result, SHALL be recorded as unknown when the request fails, and SHALL NOT affect the node's delay measurement.

#### Scenario: Egress parsed from the echo endpoint
- **WHEN** a probe session tests a node and the egress request through that node returns a 200 reply containing `ip=2001:db8::1` and `loc=AT`
- **THEN** the node's probe result SHALL carry egress address `2001:db8::1` and location `AT`

#### Scenario: Failed egress request leaves the sample unknown
- **WHEN** the egress request for a node times out or returns a non-200 or unparseable reply
- **THEN** that node's egress SHALL be reported as unknown and its delay result SHALL be unaffected

#### Scenario: One inbound per tested node bound to loopback
- **WHEN** the probe config is generated for N tested nodes
- **THEN** it SHALL contain N HTTP inbounds bound to `127.0.0.1` on distinct OS-assigned ports, each routed by inbound tag to exactly its node's outbound tag, and no inbound SHALL be reachable from a non-loopback interface

#### Scenario: No extra backend instance for egress
- **WHEN** a probe session runs with egress detection
- **THEN** the session SHALL use the same single ephemeral backend instance as the delay probes and SHALL NOT spawn additional processes

### Requirement: Per-node egress persistence
The system SHALL persist the most recent egress sample per subscription node and per manual node in the latency snapshot file alongside the delay samples, keyed by stable node identity. A missing or stale sample SHALL be representable as unknown without conflating it with a successful result.

#### Scenario: Sample is written after a successful probe
- **WHEN** a probe session records egress address and location for a node
- **THEN** the node's egress sample SHALL be persisted atomically to the latency snapshot file with the checked-at timestamp

#### Scenario: Failed detection keeps the previous sample
- **WHEN** a probe session cannot determine a node's egress and the node has a previously persisted sample
- **THEN** the previous sample SHALL remain intact and SHALL NOT be overwritten as a successful result

#### Scenario: Startup hydration of egress
- **WHEN** the app launches and the latency snapshot contains egress samples
- **THEN** each affected node SHALL expose its last recorded egress without requiring a fresh probe

### Requirement: Node loopback proxy client tunnels all schemes and ignores host proxy env
Egress detection requests SHALL route both HTTP and HTTPS traffic through the tested node's loopback proxy inbound and SHALL ignore ambient `HTTP_PROXY`, `HTTPS_PROXY`, `ALL_PROXY`, and `NO_PROXY` environment variables. Nodes whose delay probe failed or produced no measurement SHALL skip egress detection instead of sending requests to a dead outbound.

#### Scenario: HTTPS echo endpoint tunnels through node loopback inbound
- **WHEN** a probe session requests an `https://` IP-echo endpoint for a node whose loopback inbound listens on `127.0.0.1:<port>`
- **THEN** the HTTP client SHALL connect via `http://127.0.0.1:<port>` using `CONNECT` rather than dialing the echo host directly from the host network

#### Scenario: Ambient NO_PROXY wildcard cannot bypass the node inbound
- **WHEN** the process environment sets `NO_PROXY=*` or `HTTPS_PROXY=http://127.0.0.1:9999` during a Real Delay probe
- **THEN** egress detection SHALL still tunnel exclusively through the node's own loopback inbound

#### Scenario: Failed delay node skips egress probe
- **WHEN** a tested node's Real Delay measurement fails or times out
- **THEN** the session SHALL skip the egress HTTP request for that node and leave its egress sample unknown

#### Scenario: The node proxy cannot reach a reachable endpoint
- **WHEN** egress detection targets a reachable endpoint and the node's loopback proxy refuses the request
- **THEN** the probe SHALL report no successful result and the endpoint SHALL receive no direct request

### Requirement: Ephemeral probes pause during active TUN and bound batch resources
Manual and background `Test Real Delay` and `Check Availability` runs SHALL be blocked with an explanatory toast while a TUN session is active, `REAL_DELAY_LOCK` SHALL remain held until `ProbeRunner` finishes stopping, probe runs SHALL partition nodes into batches of at most 64 loopback inbounds with caller deadlines scaled by batch count, and Clash API responses SHALL enforce a bounded body read.

#### Scenario: Real Delay and Availability actions blocked during active TUN
- **WHEN** a TUN session is active (`Starting` or `Running`) and the user invokes `Test Real Delay` or `Check Availability`
- **THEN** the system SHALL refuse to start an unmarked ephemeral probe backend and SHALL display a toast explaining that probes require disconnecting TUN first

#### Scenario: Large subscription probes run in bounded batches
- **WHEN** the user runs `Test Real Delay` on 150 enabled nodes while non-TUN
- **THEN** the session SHALL execute in batches of at most 64 loopback inbounds without exhausting file descriptors or timing out after a single-batch deadline

#### Scenario: A second probe starts during teardown
- **WHEN** a probe is cancelled and another probe requests the shared lock while the first backend is stopping
- **THEN** the second probe SHALL wait until the first backend finishes stopping before it starts its own backend

### Requirement: Sing-box probe controller requires per-session bearer authentication
Each ephemeral `sing-box` probe configuration SHALL configure a fresh cryptographic random secret on its loopback Clash-compatible API controller, and all delay queries in that probe batch SHALL authenticate with `Authorization: Bearer <secret>`.

#### Scenario: Unauthenticated local request to probe controller is rejected
- **WHEN** an ephemeral `sing-box` probe batch is running and a local caller requests `/proxies` or `/configs` on the loopback controller port without the batch bearer token
- **THEN** the `sing-box` controller SHALL reject the unauthenticated request while the probe runner's authenticated delay queries succeed

### Requirement: Ephemeral probe child lifecycle avoids thread-bound death signals
Ephemeral probe child processes SHALL NOT configure Linux thread-scoped parent-death signals from worker threads of a multi-threaded async runtime. Termination on completion, cancellation, or drop SHALL rely on explicit graceful stop (`SIGTERM` then `SIGKILL`) and child drop-kill semantics.

#### Scenario: Worker thread retirement does not kill active probe backend
- **WHEN** an ephemeral probe backend is spawned from a multi-threaded async worker thread that exits while the probe batch is still running
- **THEN** the probe backend SHALL remain alive until the probe batch completes or is cancelled
