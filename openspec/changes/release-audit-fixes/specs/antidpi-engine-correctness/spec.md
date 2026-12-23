## MODIFIED Requirements

### Requirement: NFQUEUE loop is poll-driven, fail-open, protocol-scoped, and strictly parsed
The engine SHALL `poll` `queue.as_raw_fd()` and require `NFQA_CFG_F_FAIL_OPEN` before readiness. It SHALL split TCP and UDP chains in configured order, starting each list at its first chain. It SHALL reject unknown strategy keys and unsafe values. It SHALL bound flow memory with LRU and TTL eviction and match hostlists in O(labels). Unknown inbound packets SHALL NOT create or evict flows. Capacity eviction SHALL use at most one pass without sorting.

#### Scenario: Default chains select each protocol independently
- **WHEN** the engine starts with `DEFAULT_CHAINS` and receives eligible TCP and UDP traffic
- **THEN** it SHALL use each protocol's own first chain

#### Scenario: TCP failures reach the rotation threshold
- **WHEN** first-reply RSTs on fired TCP flows reach the failure threshold within the rotation window
- **THEN** the engine SHALL advance only the TCP list

#### Scenario: UDP traffic has no automatic rotation signal
- **WHEN** the engine processes UDP traffic
- **THEN** it SHALL retain the first UDP chain

#### Scenario: Unknown strategy key is rejected before kernel mutation
- **WHEN** a strategy contains an unknown key, malformed blob, or unsafe repeat count
- **THEN** parsing SHALL fail without panicking or installing rules

#### Scenario: Unknown inbound flow at capacity
- **WHEN** an inbound packet does not belong to a tracked flow and the flow table is full
- **THEN** the engine SHALL pass it without inserting or evicting a flow
