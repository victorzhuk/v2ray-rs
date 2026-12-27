## MODIFIED Requirements

### Requirement: Generate sing-box configuration
The system SHALL generate a valid JSON configuration file in sing-box's configuration schema. When DNS is enabled, the DNS section SHALL include typed server objects, DNS rules, strategy, FakeIP, cache settings, and top-level `dns.client_subnet` (never `dns.servers[i].client_subnet`), and the route section SHALL include `default_domain_resolver` set to the tag of the first DNS server whose address is a literal IP and whose detour is absent or `"direct"`, falling back to a generated bootstrap DNS server (`sys-dns-bootstrap`) emitted in `dns.servers`. When TUN is enabled, the bootstrap SHALL be a direct-dialed DoH server at an IP-literal endpoint, `{"tag": "sys-dns-bootstrap", "type": "https", "server": "1.1.1.1", "server_port": 443, "path": "/dns-query"}` with no `detour`, and no `local` server SHALL be emitted. When TUN is disabled, the bootstrap SHALL be `{"tag": "sys-dns-bootstrap", "type": "local"}`. Outbound generation SHALL emit VLESS `flow` only for `"xtls-rprx-vision"`, lowercase `tls.utls.fingerprint`, and ensure REALITY outbounds always emit uTLS (defaulting `fingerprint` to `"chrome"` when omitted or returning `ConfigError`). Inbound `listen` SHALL be taken from `AppSettings::listen_address` (default `127.0.0.1`), and the `mixed` inbound SHALL NOT emit `udp_disabled: true` so UDP remains enabled.

#### Scenario: sing-box basic config
- **WHEN** the user has one enabled Shadowsocks node with sing-box selected
- **THEN** the system SHALL generate a sing-box JSON config with mixed inbound on 127.0.0.1, Shadowsocks outbound, direct outbound, and route rules

#### Scenario: Custom listen address propagated to both sing-box inbounds
- **WHEN** the user sets `listen_address` to `192.168.1.10`
- **THEN** both the `mixed` and `http` inbounds in the generated sing-box config SHALL have `"listen": "192.168.1.10"` while ports remain unchanged

#### Scenario: sing-box mixed inbound supports UDP
- **WHEN** the system generates a sing-box config
- **THEN** the SOCKS-capable inbound SHALL have `"type": "mixed"` and SHALL NOT contain `"udp_disabled": true`

#### Scenario: sing-box DNS with typed servers
- **WHEN** DNS is enabled with a DoH server (tag "remote") and UDP server (tag "domestic")
- **THEN** the sing-box config SHALL include dns.servers with typed objects: {"type": "https", "tag": "remote", ...} and {"type": "udp", "tag": "domestic", ...}

#### Scenario: sing-box DNS with FakeIP enabled
- **WHEN** DNS is enabled and FakeIP is enabled with ranges 198.18.0.0/15 and fc00::/18
- **THEN** the sing-box config SHALL include a `dns.servers` entry `{"type": "fakeip", "tag": "fakeip", "inet4_range": "198.18.0.0/15", "inet6_range": "fc00::/18"}`, a `dns.rules` entry `{"query_type": ["A", "AAAA"], "server": "fakeip"}`, and `dns.final` SHALL point to a real DNS server, never to "fakeip"

#### Scenario: sing-box DNS with custom rules
- **WHEN** DNS is enabled with custom DNS rules (GeoSite "google" → "remote", domain suffix "cn" → "domestic")
- **THEN** the sing-box config dns.rules SHALL contain rule objects with rule_set/domain_suffix fields routing matching queries to the specified server tags

#### Scenario: sing-box DNS with host overrides
- **WHEN** DNS is enabled with host overrides {"ads.example.com": "127.0.0.1"}
- **THEN** the sing-box config SHALL include a hosts-type DNS server with a `predefined` static mapping, and `dns.rules` SHALL start with a rule routing the overridden domains to the "hosts" server

#### Scenario: sing-box default_domain_resolver is set when DNS is enabled
- **WHEN** DNS is enabled with 2 or more servers
- **THEN** the sing-box config route section SHALL include `default_domain_resolver` set to a non-proxy-detoured DNS server tag

#### Scenario: sing-box default_domain_resolver skips proxy-detoured IP servers
- **WHEN** DNS is enabled without TUN using `DnsConfig::default()` or the Cloudflare/Google preset (`"remote"` at `1.1.1.1` or `8.8.8.8` with `detour = "proxy"`, `"domestic"` at an IP literal with `detour = "direct"`) and the proxy outbound is addressed by hostname
- **THEN** `route.default_domain_resolver` SHALL be `"domestic"` rather than `"remote"`, so dialing the proxy hostname never recurses through `"remote"` -> `"proxy-0"`

#### Scenario: sing-box emits direct DoH bootstrap under TUN when no direct IP server exists
- **WHEN** DNS is enabled, TUN is enabled, and no configured DNS server is both IP-literal and non-proxy-detoured
- **THEN** `dns.servers` SHALL include `{"tag": "sys-dns-bootstrap", "type": "https", "server": "1.1.1.1", "server_port": 443, "path": "/dns-query"}` without `detour`, both `route.default_domain_resolver` and any hostname-addressed DNS server's `domain_resolver` SHALL be `"sys-dns-bootstrap"`, and no `local` server SHALL be emitted

#### Scenario: sing-box emits local bootstrap without TUN when no direct IP server exists
- **WHEN** DNS is enabled, TUN is disabled, and no configured DNS server is both IP-literal and non-proxy-detoured
- **THEN** `dns.servers` SHALL include `{"tag": "sys-dns-bootstrap", "type": "local"}` without a proxy detour, and both `route.default_domain_resolver` and any hostname-addressed DNS server's `domain_resolver` SHALL be `"sys-dns-bootstrap"`

#### Scenario: Effective DNS reports the bootstrap resolver
- **WHEN** the bootstrap resolver is selected
- **THEN** the Effective DNS summary SHALL list it with address `https://1.1.1.1/dns-query`, transport DoH, path `direct`, source `bootstrap`, scope `all` under TUN, and address `local`, no transport, path `system`, source `system`, scope `all` without TUN

#### Scenario: sing-box DNS with detour
- **WHEN** DNS is enabled and the "remote" server has a detour set to `"proxy"`
- **THEN** the sing-box config dns.servers entry for "remote" SHALL include "detour" set to the tag of the first proxy outbound

#### Scenario: sing-box DNS with strategy and client subnet
- **WHEN** DNS is enabled with strategy Ipv6Only and client_subnet "2001:db8::1"
- **THEN** the sing-box config dns section SHALL include "strategy": "ipv6_only" and top-level `"client_subnet": "2001:db8::1"`, with no `client_subnet` field on any `dns.servers[i]` entry

#### Scenario: sing-box outbound handles unsupported flow, uppercase fingerprint, and missing REALITY fingerprint
- **WHEN** sing-box generates an outbound with flow `xtls-rprx-vision-udp443`, fingerprint `CHROME`, or REALITY with `fingerprint = None`
- **THEN** unsupported flow values SHALL be omitted, `tls.utls.fingerprint` SHALL be emitted lowercase, and REALITY SHALL include uTLS (or return `ConfigError`) so `sing-box` starts cleanly

### Requirement: Embed routing rules in config
The system SHALL translate the user's routing rules into the backend-specific routing section of the generated config. For sing-box, GeoIP/GeoSite rules SHALL reference `type: remote` rule-sets without a `download_detour` field, so rule-set downloads go through sing-box's default outbound (the proxy), mixed `RuleMatch::Port` specs combining single ports and ranges SHALL emit single ports as `"<p>:<p>"` inside `port_range` (never emitting both `port` and `port_range` in one rule), and any config referencing at least one remote rule-set or enabling FakeIP SHALL enable `experimental.cache_file` with an absolute path under the profile's cache directory so fetched rule-sets and FakeIP mappings persist across restarts. `via_node` detours SHALL only resolve and emit for enabled `RuleAction::Proxy` rules.

#### Scenario: GeoIP direct rule in v2ray config
- **WHEN** the user has a rule "GeoIP:RU → direct"
- **THEN** the v2ray config routing section SHALL contain a rule matching geoip "ru" pointing to the direct outbound tag

#### Scenario: GeoSite proxy rule in sing-box config
- **WHEN** the user has a rule "GeoSite:google → proxy"
- **THEN** the sing-box config route section SHALL contain a rule matching geosite "google" pointing to the proxy outbound tag

#### Scenario: Mixed port spec keeps OR semantics on sing-box
- **WHEN** a sing-box routing rule matches port spec `"80,443,1000-2000"`
- **THEN** the emitted rule SHALL contain `"port_range": ["80:80", "443:443", "1000:2000"]` and SHALL NOT contain a separate `"port"` field

#### Scenario: sing-box remote rule-sets download via the default outbound
- **WHEN** the user has any GeoIP or GeoSite rule and sing-box is the selected backend
- **THEN** each emitted `route.rule_set` entry SHALL have `type: "remote"` and SHALL NOT contain a `download_detour` field

#### Scenario: sing-box rule-set cache enabled
- **WHEN** the generated sing-box config references at least one remote rule-set
- **THEN** the config SHALL contain `experimental.cache_file` with `"enabled": true` and an absolute `path` under the profile's cache directory

#### Scenario: FakeIP mappings persisted when cache file present
- **WHEN** the generated sing-box config enables FakeIP, even when all rule-sets are cached locally or absent
- **THEN** `experimental.cache_file` SHALL be emitted with `"enabled": true` and `"store_fakeip": true`

#### Scenario: No cache file without remote rule-sets
- **WHEN** the routing rules reference no GeoIP or GeoSite rule-sets and FakeIP is disabled
- **THEN** the sing-box config SHALL NOT emit an `experimental.cache_file` section

#### Scenario: Stale via_node on Direct or Block rule is ignored
- **WHEN** an enabled `Direct` or `Block` rule still holds `via_node = Some(...)`
- **THEN** `resolve_via_nodes` and `via_outbound_tags` SHALL skip it without emitting that detour outbound

### Requirement: Exclude traffic from the TUN tunnel
TUN destination CIDR and domain exclusions SHALL precede user rules. Only sing-box SHALL exclude processes by name. Domain exclusions SHALL match the domain and subdomains. sing-box SHALL use `domain_suffix`. Xray SHALL use `domain:<name>` in routing and DNS. Excluded DNS SHALL prefer a usable direct server and otherwise use a direct bootstrap scope (`dns-direct` on Xray, `sys-dns-bootstrap` on sing-box) even when user DNS is disabled or all user DNS servers detour through the proxy. Generation SHALL fail before connection if it cannot provide a direct scope.

#### Scenario: xray excluded domains resolve directly
- **WHEN** Xray TUN has excluded domains, with user DNS enabled or disabled
- **THEN** generation SHALL route their `domain:<name>` scope through `dns-direct`
- **AND** if the selected server does not detour directly, the generator SHALL copy it into a direct scope without changing its original scope

#### Scenario: Xray excluded domain does not match by substring
- **WHEN** the user excludes `wb.ru` under Xray TUN
- **THEN** neither routing nor DNS scopes SHALL contain bare `wb.ru` as an exclusion matcher

#### Scenario: xray destination exclusion via the direct outbound
- **WHEN** the user excludes a CIDR and a domain under Xray TUN
- **THEN** rules for the CIDR and the `domain:<name>` matcher SHALL route directly before user rules

#### Scenario: sing-box process-name exclusion
- **WHEN** sing-box TUN excludes `cloudflared`
- **THEN** its route rules SHALL send that process directly before user rules

#### Scenario: sing-box domain exclusion with direct DNS
- **WHEN** sing-box TUN excludes `example.com` or `cloudflared`, with DNS enabled (even if all user servers detour through the proxy) or with derived TUN DNS
- **THEN** its route rules SHALL send the suffix or process directly before user rules
- **AND** the DNS rule SHALL route matching queries to a direct resolver (`sys-dns-bootstrap` when no direct user server exists)

#### Scenario: No exclusion rules when TUN disabled
- **WHEN** TUN is disabled
- **THEN** neither generator SHALL emit exclusions from TUN settings

### Requirement: Xray probe batches omit unverified TLS nodes
Xray, V2Fly, and sing-box Real Delay probe generators SHALL omit nodes with disabled TLS verification (`tls_verify_disabled()` excluding REALITY) and backend-unsupported transports (such as legacy HTTP/2 on Xray). Retained outbounds SHALL keep their original batch indices. An omitted node SHALL have an unknown result and SHALL NOT cause a supported candidate to fail. `SingboxProbeGenerator` SHALL generate a random bearer secret whenever no secret is supplied.

#### Scenario: Mixed batch with unverified TLS node on xray
- **WHEN** nodes 0 and 1 use unverified TLS and legacy HTTP/2 respectively, and node 2 is supported
- **THEN** the probe config SHALL emit only `probe-2` and leave nodes 0 and 1 unknown

#### Scenario: REALITY node with verify false stays eligible for Xray probes
- **WHEN** a REALITY node has `verify = false`
- **THEN** `tls_verify_disabled()` SHALL return `false` and `XrayProbeGenerator` SHALL include the node

#### Scenario: Unverified TLS omitted on V2Fly and sing-box probes
- **WHEN** a non-REALITY TLS node has `verify = false`
- **THEN** `V2rayProbeGenerator` and `SingboxProbeGenerator` SHALL omit it from probe configs

#### Scenario: SingboxProbeGenerator always sets clash_api secret
- **WHEN** `SingboxProbeGenerator::generate_with_secret` receives `None` or `Some("")`
- **THEN** the generated config SHALL still include a fresh random non-empty `clash_api.secret`
