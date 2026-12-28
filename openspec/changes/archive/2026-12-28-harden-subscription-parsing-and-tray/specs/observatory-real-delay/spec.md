## MODIFIED Requirements

### Requirement: Observatory polling reuses channel and finishes when observations settle
Observatory Real Delay polling SHALL reuse a single loopback gRPC channel across poll iterations, await channel readiness before issuing `GetOutboundStatus`, pre-mark omitted batch indices (absent from generated `outbounds`) as settled, and return early once every eligible probed outbound tag has reported an observation instead of waiting until the full timeout on dead or omitted nodes.

#### Scenario: Batch with dead node finishes once observatory reports all tags
- **WHEN** an xray or v2ray Observatory probe runs with a 5000 ms timeout, an omitted unsupported node, a live node, and a dead node
- **THEN** polling SHALL return immediately once the live and dead eligible tags report without waiting the remaining timeout for the omitted index
