# Spec: proxy-node-models

## Purpose

Define typed models for proxy nodes, subscriptions, routing rules, backend configuration, and application settings.

## Requirements

### Requirement: Proxy protocol type representation
The system SHALL define Rust types for VLESS, VMess, Shadowsocks, and Trojan proxy protocols. Each protocol type SHALL contain all fields required to generate a valid backend configuration entry.

#### Scenario: VLESS node representation
- **WHEN** a VLESS proxy node is created
- **THEN** it SHALL contain: address, port, uuid, encryption, flow, transport settings (tcp/ws/grpc/h2), TLS settings, and an optional remark/alias

#### Scenario: VMess node representation
- **WHEN** a VMess proxy node is created
- **THEN** it SHALL contain: address, port, uuid, alterId, security, transport settings, TLS settings, and an optional remark/alias

#### Scenario: Shadowsocks node representation
- **WHEN** a Shadowsocks proxy node is created
- **THEN** it SHALL contain: address, port, method (cipher), password, and an optional remark/alias

#### Scenario: Trojan node representation
- **WHEN** a Trojan proxy node is created
- **THEN** it SHALL contain: address, port, password, TLS settings, transport settings, and an optional remark/alias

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

### Requirement: Routing rule model
The system SHALL define routing rule types for: GeoIP country match, GeoSite category match, domain pattern match, and IP CIDR match. Each rule SHALL have an associated action (proxy, direct, block) and a priority/order value.

#### Scenario: GeoIP rule
- **WHEN** a GeoIP routing rule is created with country code "RU" and action "direct"
- **THEN** it SHALL represent that traffic matching Russian IPs goes direct

#### Scenario: Rule ordering
- **WHEN** multiple routing rules exist
- **THEN** they SHALL be orderable by priority, with lower values evaluated first

### Requirement: Backend configuration model
The system SHALL define a backend configuration type containing: selected backend (v2ray/xray/sing-box), binary path, config output directory, and backend-specific settings.

#### Scenario: Backend selection persistence
- **WHEN** the user selects xray as their backend
- **THEN** the selection SHALL persist across app restarts

### Requirement: Application settings model
The system SHALL define an application settings type containing: local proxy ports (SOCKS5, HTTP), auto-update preferences, UI preferences, selected language, and general app behavior flags.

#### Scenario: Default settings
- **WHEN** the app launches for the first time with no existing config
- **THEN** it SHALL use sensible defaults (SOCKS5 port 1080, HTTP port 1081, English language)
