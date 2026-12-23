## MODIFIED Requirements

### Requirement: Observatory polling is bounded and non-blocking
The system SHALL poll Xray and V2Fly asynchronously within one absolute deadline derived from `RealDelaySettings::timeout_ms`. The deadline SHALL cover channel readiness, each RPC, and retries. Sleeps SHALL NOT extend beyond the remaining time. The subscriptions UI SHALL remain responsive. The system SHALL stop the ephemeral backend after success, timeout, or error.

#### Scenario: API port accepts TCP before gRPC service is ready
- **WHEN** the API port accepts TCP before the service can answer
- **THEN** polling SHALL retry only within the same deadline

#### Scenario: observatory polling times out
- **WHEN** an RPC or retries consume the remaining polling time
- **THEN** polling SHALL end by that deadline
- **AND** the system SHALL stop the ephemeral backend, leave unfinished nodes unknown, and report the timeout

#### Scenario: user-facing connection is running during observatory probe
- **WHEN** the user starts an observatory probe while connected
- **THEN** it SHALL use a separate probe backend without modifying the active session
