## MODIFIED Requirements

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
