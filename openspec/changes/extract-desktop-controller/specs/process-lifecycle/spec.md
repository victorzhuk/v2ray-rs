# Spec Delta

## MODIFIED Requirements

### Requirement: Session stop is non-blocking and PID file writes are race-free
`SessionHandle::stop` SHALL never block the calling thread or panic inside a Tokio runtime, `PidFile::write` SHALL use a unique temp file per write, and blocking NSS or `fsync` operations in async paths SHALL run via `spawn_blocking`.

#### Scenario: Repeated stop calls never block or panic
- **WHEN** `SessionHandle::stop` is invoked more than 4 times from a Tokio worker or any desktop UI thread while teardown is in flight
- **THEN** every call SHALL return immediately without blocking or panicking

#### Scenario: Concurrent PID writes never delete each other's temp file
- **WHEN** two tasks in the same process invoke `PidFile::write` concurrently
- **THEN** each writer SHALL use a distinct temp file via `NamedTempFile::new_in` and leave a valid 0600 PID file
