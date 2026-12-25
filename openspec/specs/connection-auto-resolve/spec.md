## Purpose
Define how available nodes are resolved and used for connection attempts.

## Requirements

### Requirement: Build ordered connection candidates
The system SHALL build an ordered list of connection candidates from enabled subscription nodes and enabled manual nodes according to the selected strategy. The Lowest Latency strategy SHALL be configurable via the `use_real_delay_for_lowest_latency` app setting: when the setting is true and a node has a recorded `last_real_delay_ms`, the system SHALL rank by Real Delay; otherwise it SHALL fall back to `last_latency_ms` (TCP). Nodes with neither sample SHALL be placed last.

#### Scenario: List order
- **WHEN** the strategy is set to list order
- **THEN** candidates SHALL follow subscription order, then node order within each subscription

#### Scenario: Lowest latency by TCP (default)
- **WHEN** the strategy is set to lowest latency and `use_real_delay_for_lowest_latency` is false
- **THEN** candidates SHALL be ordered by ascending `last_latency_ms` with unknown values placed last

#### Scenario: Lowest latency by Real Delay
- **WHEN** the strategy is set to lowest latency and `use_real_delay_for_lowest_latency` is true
- **THEN** candidates SHALL be ordered by ascending `last_real_delay_ms` for nodes that have a sample, then by ascending `last_latency_ms` for nodes that lack a Real Delay sample, then by remaining order with unknown values placed last

#### Scenario: Random
- **WHEN** the strategy is set to random
- **THEN** candidates SHALL be shuffled for each connection attempt

#### Scenario: Last successful
- **WHEN** the strategy is set to last successful
- **THEN** the last successful node (if available and enabled) SHALL be first, followed by remaining candidates in list order

#### Scenario: Manual node included in candidate list
- **WHEN** a manual node is enabled
- **THEN** it appears in the candidate list alongside enabled subscription nodes

#### Scenario: Last successful manual node remains stable
- **WHEN** the last successful candidate was a manual node and another manual node is inserted or deleted
- **THEN** the stored last-success reference still points to the same manual node by ID

#### Scenario: Last successful subscription node remains stable
- **WHEN** the last successful candidate was a subscription node and subscriptions are reordered or refreshed
- **THEN** the stored last-success reference still points to the same subscription node by stable node ID

### Requirement: Direct connection to a chosen node
The system SHALL let the user connect directly to a specific enabled node, using that node as the only connection candidate for the attempt. The action SHALL NOT change the configured auto-resolve strategy, and subsequent ordinary connects SHALL use the configured strategy unchanged. Reconnects the system starts on the user's behalf for that session — applying pending changes and automatic reconnects after a failure — SHALL target the same node as the sole candidate.

#### Scenario: Connect to a specific node
- **WHEN** the user invokes Connect on a specific enabled node
- **THEN** the system SHALL attempt the connection with that node as the sole candidate, without falling back to other nodes on failure

#### Scenario: Direct connect while already connected
- **WHEN** the user invokes Connect on a node while a connection is active
- **THEN** the system SHALL stop the current session and connect to the chosen node

#### Scenario: Direct connect failure surfaces immediately
- **WHEN** the directly chosen node fails to connect
- **THEN** the system SHALL surface the error without trying any other candidate

#### Scenario: Direct connect updates last-success metadata
- **WHEN** a direct connection succeeds
- **THEN** the system SHALL record it as the last successful node, the same as any other successful connection

#### Scenario: Automatic reconnect keeps the chosen node
- **WHEN** a session started by a direct connection gives up after crashes and an automatic reconnect runs
- **THEN** the reconnect SHALL target the directly chosen node as the sole candidate

### Requirement: Strategy changes take effect on the next connection
A change to the auto-resolve strategy SHALL take effect at the next connection attempt. While a connection is active, the system SHALL NOT automatically disconnect to apply a strategy change; the running session continues under the strategy it was started with until the user explicitly applies the change or reconnects.

#### Scenario: Active session keeps its strategy
- **WHEN** the user changes the strategy while connected and does not apply the restart
- **THEN** the active session SHALL continue unchanged and its displayed connection metadata SHALL keep reporting the strategy it was started with

#### Scenario: Next connect uses the new strategy
- **WHEN** a new connection starts after a strategy change (explicit apply, manual reconnect, or a later connect)
- **THEN** candidate ordering SHALL follow the new strategy

### Requirement: Last-success metadata is owned by connection outcomes
The last-success record SHALL change only when a connection succeeds, meaning the connection is reported `Running` after its backend became ready. A connection that reaches only `Starting`, or whose backend exits or times out before it is ready, SHALL NOT change it. Saving settings from the preferences dialog SHALL NOT modify it.

#### Scenario: Preferences opened before a connect
- **WHEN** the preferences dialog is open, a connection to node B succeeds, and the user then changes any preference
- **THEN** the persisted last-success record SHALL still name node B

#### Scenario: Backend dies before ready
- **WHEN** the last-success record names node A and a connection to node B starts but B's backend exits before it is ready
- **THEN** the persisted last-success record SHALL still name node A

#### Scenario: Respawn transitions do not rewrite it
- **WHEN** a running session on node B crashes and is respawned
- **THEN** the last-success record SHALL change only when the respawned backend is reported `Running`, and SHALL NOT change on the intermediate `Starting`

### Requirement: Automatic reconnect yields to the user
A pending automatic reconnect SHALL be cancelled by any user-initiated Connect, direct connect, or Disconnect, so user retries neither trigger an extra immediate attempt nor consume the automatic-reconnect budget.

#### Scenario: Manual connect during the reconnect delay
- **WHEN** an automatic reconnect is scheduled and the user invokes Connect before it fires
- **THEN** the scheduled reconnect SHALL NOT fire, and only the user's attempt SHALL run

#### Scenario: Disconnect during the reconnect delay
- **WHEN** an automatic reconnect is scheduled and the user invokes Disconnect
- **THEN** the scheduled reconnect SHALL NOT fire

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

### Requirement: Disabled subscriptions cannot supply detour nodes
When resolving a node's `via_node` detour reference during connection planning or config generation, the system SHALL consider only enabled manual nodes and enabled nodes belonging to enabled subscriptions; a target inside a disabled subscription SHALL fail detour resolution.

#### Scenario: Detour target in a disabled subscription is skipped
- **WHEN** an enabled node sets `via_node` to a node inside a subscription with `enabled = false`
- **THEN** detour resolution SHALL treat that target as unavailable and SHALL NOT emit an outbound using the disabled subscription's node
