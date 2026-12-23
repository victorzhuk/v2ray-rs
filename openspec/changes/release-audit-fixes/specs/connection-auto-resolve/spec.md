## MODIFIED Requirements

### Requirement: Opt-in failover of an unhealthy session
Health failover SHALL be optional and off by default. An unhealthy strategy-planned session SHALL reconnect through the configured strategy without the unhealthy node when failover is enabled. Direct sessions SHALL NOT fail over. At most three consecutive health failovers SHALL occur without proven health. The count SHALL survive replacements and local readiness. A successful health probe SHALL reset it. User Connect, direct connect, or Disconnect SHALL reset it and cancel pending failover.

#### Scenario: Failover off by default
- **WHEN** a session becomes unhealthy with automatic failover disabled
- **THEN** the app SHALL NOT start a replacement session

#### Scenario: Direct connection never fails over
- **WHEN** a directly selected node becomes unhealthy
- **THEN** the app SHALL NOT substitute a different node

#### Scenario: Failover excludes the dead node
- **WHEN** an eligible strategy-planned session becomes unhealthy
- **THEN** reconnect SHALL exclude that session's node from the new plan

#### Scenario: Budget bounds repeated failovers
- **WHEN** three consecutive replacements become unhealthy without a successful health probe
- **THEN** no further health failover SHALL start
- **AND** the last session SHALL remain running with unhealthy status
