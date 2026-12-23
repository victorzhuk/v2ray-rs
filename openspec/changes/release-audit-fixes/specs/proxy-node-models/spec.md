## MODIFIED Requirements

### Requirement: Proxy node enum
The system SHALL use one serde-tagged enum variant per proxy protocol. Connection and probe generation SHALL validate nodes before emitting outbounds. Validation SHALL reject controls in all strings, including map keys and values, and check address, UUID, method, XHTTP mode, ALPN, fingerprint, and REALITY short ID as applicable. Errors SHALL name fields without values. Invalid candidates SHALL NOT prevent emission of valid probe peers.

#### Scenario: Exhaustive protocol matching
- **WHEN** a caller matches a proxy node without a catch-all
- **THEN** the compiler SHALL require exhaustive variant handling

#### Scenario: Serialization round-trip
- **WHEN** a node is round-tripped through JSON
- **THEN** serialization SHALL preserve the node's values

#### Scenario: Invalid node in a mixed batch
- **WHEN** a candidate has a malformed UUID, control character, or invalid transport or TLS field
- **THEN** generation SHALL NOT emit that outbound
- **AND** the diagnostic SHALL identify the field without exposing its value
- **AND** valid batch peers SHALL retain their original indices
