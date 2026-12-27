## MODIFIED Requirements

### Requirement: Proxy node enum
The system SHALL use one serde-tagged enum variant per proxy protocol. Connection and probe generation SHALL validate nodes before emitting outbounds. Validation SHALL reject controls in all strings, including map keys and values, empty `VlessConfig.encryption`, `host:port` non-IPv6 addresses, and check address, UUID, method, XHTTP mode, ALPN, fingerprint, and REALITY short ID as applicable. `ProxyNode::tls_verify_disabled()` SHALL return `false` for REALITY nodes. Errors SHALL name fields without values. Invalid candidates SHALL NOT prevent emission of valid probe peers.

#### Scenario: Exhaustive protocol matching
- **WHEN** a caller matches a proxy node without a catch-all
- **THEN** the compiler SHALL require exhaustive variant handling

#### Scenario: Serialization round-trip
- **WHEN** a node is round-tripped through JSON
- **THEN** serialization SHALL preserve the node's values

#### Scenario: Empty VLESS encryption or host-with-port rejected
- **WHEN** a node has `encryption = Some("")` or `address = "example.com:443"`
- **THEN** `ProxyNode::validate()` SHALL return a validation error naming the field without its value

#### Scenario: Invalid node in a mixed batch
- **WHEN** a candidate has a malformed UUID, control character, or invalid transport or TLS field
- **THEN** generation SHALL NOT emit that outbound
- **AND** the diagnostic SHALL identify the field without exposing its value
- **AND** valid batch peers SHALL retain their original indices

### Requirement: Subscription model
The system SHALL define a subscription type containing: unique ID, name, source URL or file path, list of parsed proxy nodes, last update timestamp, auto-update interval, and enabled/disabled status. `Subscription::runtime_state_eq` SHALL compare `self.id == other.id` alongside runtime fields.

#### Scenario: Subscription with multiple nodes
- **WHEN** a subscription is parsed
- **THEN** it SHALL contain zero or more proxy nodes, each individually enable-able/disable-able

#### Scenario: Subscription ID swap triggers runtime divergence
- **WHEN** two subscriptions hold identical nodes and flags but different `id` values
- **THEN** `Subscription::runtime_state_eq` SHALL return `false`
