# Spec Delta

## ADDED Requirements

### Requirement: Outbound TCP keepalive persistence
The system SHALL persist `tcp_keepalive_secs` (`u32`, default `30`) in `settings.toml` and track it in `RuntimeConfigSnapshot`. When absent from an existing `settings.toml`, it SHALL load as `30` without error. Changing `tcp_keepalive_secs` while connected SHALL mark the active runtime configuration as requiring restart.

#### Scenario: Legacy settings without tcp_keepalive_secs default to 30
- **WHEN** an existing `settings.toml` omits `tcp_keepalive_secs`
- **THEN** `AppSettings` SHALL load with `tcp_keepalive_secs = 30` without error

#### Scenario: Round-trip custom and disabled values
- **WHEN** the user persists `tcp_keepalive_secs = 0` or `tcp_keepalive_secs = 45` in `settings.toml` and reloads
- **THEN** the reloaded `AppSettings` SHALL preserve the exact persisted value

#### Scenario: Connected edit triggers restart-required divergence
- **WHEN** a connection is active and the user changes `tcp_keepalive_secs`
- **THEN** `RuntimeConfigSnapshot::diverges_from` SHALL return `true` and `restore_settings` SHALL restore the active session's `tcp_keepalive_secs`
