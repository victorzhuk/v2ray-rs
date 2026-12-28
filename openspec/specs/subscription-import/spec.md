## Purpose

Persist per-node Real Delay samples across subscription imports and refreshes.

## Requirements

### Requirement: Subscription node carries Real Delay sample
Each `SubscriptionNode` (and the equivalent manual-node record) SHALL carry an optional `last_real_delay_ms: Option<u64>` field representing the most recent successful Real Delay measurement in milliseconds. The field SHALL default to `None` for newly imported nodes and SHALL round-trip through JSON serialization without affecting other persisted fields.

#### Scenario: New subscription has no Real Delay samples
- **WHEN** the user imports a new subscription
- **THEN** every parsed `SubscriptionNode` SHALL have `last_real_delay_ms = None` until a Real Delay probe runs

#### Scenario: Real Delay sample survives subscription refresh
- **WHEN** a subscription is refreshed (re-fetched) and a previously known node (matched by stable node identity) is still present
- **THEN** the system SHALL preserve that node's `last_real_delay_ms` across the refresh and SHALL NOT reset it to `None`

#### Scenario: Real Delay field round-trips JSON
- **WHEN** a subscription containing nodes with Real Delay samples is serialized to JSON and deserialized again
- **THEN** all `last_real_delay_ms` values SHALL be preserved exactly

### Requirement: Trojan URI parsing enforces TLS security checks when security is omitted
`parse_trojan`, `parse_vless`, `parse_vmess`, and JSON import SHALL accept only `tls`, `reality`, `none`, or empty/absent security values (case-insensitively), rejecting unknown values instead of silently downgrading to plaintext. `parse_trojan` SHALL route omitted or empty `security` parameters through `parse_url_tls` so `allowInsecure` is rejected and `sni`, `alpn`, and `fp` are preserved, defaulting `server_name` to the server address only when `sni` is absent. `pub fn parse_uri` SHALL enforce `ProxyNode::validate()`.

#### Scenario: Omitted security preserves SNI and rejects allowInsecure
- **WHEN** `parse_trojan` parses `trojan://pw@example.com:443?sni=cdn.example.com&fp=chrome`
- **THEN** the parsed node SHALL preserve `server_name = "cdn.example.com"` and `fingerprint = "chrome"`
- **AND** adding `allowInsecure=1` SHALL return a parse error

#### Scenario: Unknown security parameter is rejected
- **WHEN** a VLESS URI, VMess payload, Trojan URI, or JSON outbound specifies `security=bogus`, `security=xtls`, or `"tls": "bogus"`
- **THEN** parsing SHALL return an error instead of silently setting `tls = None`

#### Scenario: parse_uri rejects invalid node fields
- **WHEN** `parse_uri` receives a node failing `ProxyNode::validate()` (such as port 0 or unknown fingerprint)
- **THEN** `parse_uri` SHALL return `ParseError::InvalidFormat`

### Requirement: Subscription fetch SSRF guard blocks 0.0.0.0/8, multicast, and reserved ranges
`ip_is_private_or_local` SHALL reject IPv4 `0.0.0.0/8`, `192.0.0.0/24`, multicast (`224.0.0.0/4`), reserved (`240.0.0.0/4`), IPv6 multicast (`ff00::/8`), deprecated site-local (`fec0::/10`), Teredo (`2001::/32`), discard (`100::/64`), benchmarking (`2001:2::/48`), and NAT64-embedded private IPv4 addresses (`64:ff9b::/96`).

#### Scenario: IPv4 0.0.0.0/8 target is rejected as local
- **WHEN** a subscription URL or redirect resolves to `0.0.0.1` or `0.1.2.3`
- **THEN** the SSRF guard SHALL treat it as local and refuse the request

#### Scenario: Additional RFC 6890 non-global prefixes rejected
- **WHEN** a subscription URL or redirect resolves to `fec0::1`, `2001::1`, `100::1`, `2001:2::1`, or `192.0.0.1`
- **THEN** the SSRF guard SHALL treat it as non-public and refuse the request
