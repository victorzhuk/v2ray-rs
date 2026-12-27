## MODIFIED Requirements

### Requirement: DNS server detour per backend
Explicit DNS detours SHALL allow only `"direct"` or `"proxy"` and fail validation or generation for any other value. sing-box SHALL omit `detour` for direct dialing and name the first proxy outbound for proxy dialing. V2Fly and Xray SHALL tag direct servers `dns-direct` and route the tag to the direct outbound before other rules, with or without TUN. Unset detours SHALL use the backend default.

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
- **WHEN** a DNS server specifies an explicit detour other than `"direct"` or `"proxy"`
- **THEN** validation and generation SHALL report the server and unsupported detour instead of treating it as proxy

### Requirement: Private DNS servers routed through the proxy are flagged
The system SHALL identify a DNS server whose address is an IP literal in a loopback (`127.0.0.0/8`, `::1`), private (`10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`), link-local (`169.254.0.0/16`, `fe80::/10`), or unique-local (`fc00::/7`) range and whose queries the generated config sends through the proxy: on sing-box, a server with a detour other than "direct"; on xray, any server without a `"direct"` detour (with or without TUN). Such a server reaches the proxy server's network, not the user's. The system SHALL NOT reject such a server, because a resolver on the proxy server's own network is a valid setup; config generation SHALL log one warning per flagged server naming its tag and address. Hostname-addressed servers and the v2ray backend SHALL NOT be flagged.

#### Scenario: Loopback server with proxy detour on sing-box
- **WHEN** the backend is sing-box and a server `domestic` is `udp 127.0.0.1` with detour `proxy`
- **THEN** the server SHALL be flagged, config generation SHALL succeed, and a warning naming `domestic` and `127.0.0.1` SHALL be logged

#### Scenario: Loopback server without direct routing on xray
- **WHEN** the backend is xray and a server is `udp 127.0.0.1` with detour `proxy` or no detour
- **THEN** the server SHALL be flagged

#### Scenario: Direct private server is not flagged
- **WHEN** a server is `udp 192.168.1.1` with detour `direct` and the backend is sing-box or xray (with or without TUN)
- **THEN** the server SHALL NOT be flagged

#### Scenario: Public server is not flagged
- **WHEN** a server is `udp 1.1.1.1` with detour `proxy`
- **THEN** the server SHALL NOT be flagged

### Requirement: Effective DNS resolver set is derivable
The system SHALL derive, for a backend, the DNS settings, the TUN settings, and the routing rules used to generate a config, the ordered list of resolvers the generated config uses. Each entry SHALL state the resolver address, its transport, its path (`direct`, `proxy`, `routing` when the backend's routing rules decide, `system` for the operating-system resolver, or `static` for host overrides), its source (`user`, `fallback`, `bootstrap`, `system`, or `profile` when a subscription's imported profile supplied the DNS settings), and its scope (all domains or the listed domains). Static host override entries SHALL include only override mappings that satisfy the backend's active query strategy so domains omitted from the generated `hosts` table never appear in the Effective DNS list. The list SHALL match the resolvers present in the generated config for the same inputs, including `sys-dns-bootstrap` on the sing-box derived TUN path. Deriving it SHALL NOT change which resolvers are generated.

#### Scenario: xray TUN with DNS disabled
- **WHEN** the backend is xray, TUN is enabled, and DNS is disabled
- **THEN** the list SHALL contain `https://1.1.1.1/dns-query` and `https://8.8.8.8/dns-query` with path `proxy` and source `fallback`, and SHALL NOT contain the configured DNS servers

#### Scenario: xray with only domain-scoped servers
- **WHEN** the backend is xray, DNS is enabled, and every configured server is scoped to domains
- **THEN** the list SHALL contain the configured servers with their domain scope followed by `https://1.1.1.1/dns-query` with source `fallback` and scope all domains

#### Scenario: xray TUN bootstrap for a hostname node
- **WHEN** the backend is xray, TUN is enabled, and the node address is a hostname
- **THEN** the list SHALL start with UDP `1.1.1.1` and DoH `1.1.1.1` with path `direct`, source `bootstrap`, and scope that hostname

#### Scenario: sing-box TUN with DNS disabled
- **WHEN** the backend is sing-box, TUN is enabled, and DNS is disabled
- **THEN** the list SHALL contain both the derived DoH `1.1.1.1` resolver (`path = proxy`, `source = fallback`) and `sys-dns-bootstrap` (`path = direct`, `source = bootstrap`)

#### Scenario: sing-box server without detour
- **WHEN** the backend is sing-box, DNS is enabled, and a configured server has no detour
- **THEN** that entry SHALL have path `direct`

#### Scenario: No DNS section outside TUN
- **WHEN** the backend is xray or v2ray, TUN is off, DNS is disabled, and routing rules are enabled
- **THEN** the list SHALL contain one entry with path `system` and source `system`

#### Scenario: Imported profile supplies DNS
- **WHEN** the inputs come from a subscription node whose enabled imported profile carries DNS settings
- **THEN** entries built from those settings SHALL have source `profile`

#### Scenario: Wrong-family host overrides omitted from Effective DNS
- **WHEN** the backend is xray or v2ray, the query strategy is `Ipv4Only`, and a static host override maps `v6.example.com` only to `2001:db8::1`
- **THEN** `v6.example.com` SHALL NOT appear as a `static` entry in the Effective DNS list
