## MODIFIED Requirements

### Requirement: Ephemeral isolated backend for probes
Real Delay SHALL use a short-lived backend separate from the user session. Its API SHALL bind only to a port assigned by binding `127.0.0.1:0`. It SHALL expose no user inbound, persist no PID file, and send no state to the tray or main log buffer. Unexpected exits SHALL be reported without restart. The runner SHALL retain the single-backend slot, temporary config, and child until bounded stop confirms reap, including after cancellation.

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
