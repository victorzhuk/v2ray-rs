## MODIFIED Requirements

### Requirement: DNS server detour per backend
Explicit DNS detours SHALL take effect or fail validation before connection. sing-box SHALL omit `detour` for direct dialing and name the first proxy outbound for proxy dialing. V2Fly and Xray SHALL tag direct servers `dns-direct` and route the tag to the direct outbound before other rules, with or without TUN. Unset detours SHALL use the backend default.

#### Scenario: Detour emitted for sing-box
- **WHEN** sing-box uses an explicit proxy detour
- **THEN** the server's `detour` SHALL name the first proxy outbound

#### Scenario: Direct detour omitted for sing-box
- **WHEN** sing-box uses an explicit direct detour
- **THEN** the server SHALL dial directly without a `detour` field

#### Scenario: Direct detour becomes a tag and a rule for xray
- **WHEN** Xray has an active server with an explicit direct detour, with or without TUN
- **THEN** the server tag SHALL route to the direct outbound before the internal resolver rule

#### Scenario: Detour ignored for v2ray/xray
- **WHEN** a backend cannot implement a requested explicit detour
- **THEN** generation SHALL report the server and unsupported detour instead of ignoring it

### Requirement: DNS validation covers reserved tags, rule values, host overrides, and TUN path
`DnsConfig` validation SHALL reject reserved server tags `hosts`, `fakeip`, `sys-dns-bootstrap`, and `tun-dns-fallback`. It SHALL reject an explicit server port of zero. Subscription import SHALL reject that server before adding it to the profile. Validation SHALL check DNS rule values and host override domains and addresses. It SHALL check client subnet and hosts on the derived TUN DNS path even when user DNS is disabled.

#### Scenario: Reserved server tag rejected
- **WHEN** a server has a reserved tag or explicit port zero
- **THEN** validation SHALL reject the offending value
- **AND** a subscription import SHALL NOT admit a zero-port resolver

#### Scenario: Invalid host override or client subnet rejected on TUN derived DNS path
- **WHEN** TUN is enabled with user DNS disabled and an invalid host override or client subnet
- **THEN** runtime validation SHALL fail before generation and name the invalid field

### Requirement: Effective DNS domain scopes preserve matcher kind
Effective DNS SHALL show suffix scopes as `domain:<name>` with one leading `*.` removed, keywords as `keyword:<value>`, and exact hosts as `full:<host>`. GeoSite scopes SHALL use the backend's canonical tag. Enabled rules that sing-box cannot represent SHALL produce the same error as config generation rather than a partial summary. Under TUN, a non-final sing-box resolver used for exclusions SHALL include the excluded suffixes as `domain:<name>`.

#### Scenario: sing-box custom and auto-derived scopes keep matcher prefixes
- **WHEN** sing-box assigns GeoSite, suffix, keyword, and exact-host scopes to a resolver
- **THEN** Effective DNS SHALL show the canonical GeoSite tag and preserve the other matcher prefixes

#### Scenario: Unrepresentable sing-box GeoSite tag omitted from Effective DNS scope
- **WHEN** an enabled GeoSite rule has no representable canonical tag
- **THEN** Effective DNS SHALL report the configuration error rather than silently dropping the scope

#### Scenario: sing-box TUN excluded domains appear in non-final split-horizon scope
- **WHEN** sing-box TUN assigns `*.corp.example.com` to a non-final direct resolver
- **THEN** that resolver's scope SHALL include `domain:corp.example.com`
