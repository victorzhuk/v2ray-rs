## Purpose

Defines how the system generates backend-specific JSON configurations for sing-box, xray, and v2ray from proxy nodes, routing rules, DNS settings, and TUN preferences.

## Requirements

### Requirement: Generate v2ray-compatible configuration
V2Fly and Xray SHALL generate valid JSON for inbounds, outbounds, routing, and DNS. Enabled DNS SHALL map servers, strategy, scopes, hosts, cache, and client IP. Both listeners SHALL use `AppSettings::listen_address`, defaulting to `127.0.0.1`. SOCKS SHALL enable UDP. Protocol rules SHALL enable sniffing on both listeners. V2Fly MAY emit `allowInsecure`. Xray SHALL omit it and reject disabled verification and legacy HTTP/2.

#### Scenario: Basic SOCKS5 + HTTP inbound with single proxy outbound
- **WHEN** the config contains one enabled VLESS node with default listeners
- **THEN** it SHALL contain VLESS and freedom outbounds, SOCKS on `127.0.0.1:1080`, and HTTP on `127.0.0.1:1081`

#### Scenario: Custom listen address propagated to both inbounds
- **WHEN** the user sets a custom listen address
- **THEN** it SHALL apply to both inbounds without changing their ports

#### Scenario: SOCKS inbound has UDP enabled
- **WHEN** generation configures a SOCKS inbound
- **THEN** the inbound SHALL contain `settings.udp: true`

#### Scenario: Protocol rules enable sniffing
- **WHEN** generation emits a protocol-based routing rule
- **THEN** both local inbounds SHALL enable sniffing

#### Scenario: Multiple proxy nodes with auto-resolve
- **WHEN** another candidate is attempted
- **THEN** generation SHALL use that candidate's configuration

#### Scenario: DNS with multiple servers and query strategy
- **WHEN** DNS includes three servers with scoped rules and an IPv4-only strategy
- **THEN** the config SHALL map each server and its scopes and emit `UseIPv4`

#### Scenario: DNS with hosts overrides
- **WHEN** enabled DNS has host overrides
- **THEN** the configuration SHALL emit the mappings in `dns.hosts`

#### Scenario: DNS with cache disabled and client IP
- **WHEN** enabled DNS disables cache and sets a client subnet
- **THEN** the configuration SHALL emit `disableCache` and `clientIp`

#### Scenario: DNS protocol fallback for v2ray (DoT/DoQ/H3)
- **WHEN** V2Fly receives DoT, DoQ, or H3
- **THEN** generation SHALL emit DoH for that resolver and log a warning

#### Scenario: DNS protocol fallback for xray (H3)
- **WHEN** Xray receives H3
- **THEN** generation SHALL emit DoH for that resolver and log a warning

#### Scenario: Detour ignored for v2ray/xray
- **WHEN** an active V2Fly or Xray DNS server requests explicit direct dialing, with or without TUN
- **THEN** generation SHALL tag that server `dns-direct` and route the tag to the direct outbound before other routing rules

#### Scenario: xray TLS outbound omits allowInsecure
- **WHEN** Xray generates an outbound for a TLS node with verification enabled
- **THEN** the outbound SHALL omit `allowInsecure`

#### Scenario: xray refuses a node with verification disabled
- **WHEN** an Xray TLS candidate disables verification
- **THEN** generation SHALL fail with an error naming the node and unsupported setting, and planning SHALL try the next candidate

#### Scenario: v2ray keeps allowInsecure
- **WHEN** a V2Fly TLS candidate disables verification
- **THEN** generation SHALL emit `allowInsecure: true`

#### Scenario: Legacy HTTP/2 on Xray
- **WHEN** an Xray connection candidate uses the legacy HTTP/2 transport
- **THEN** generation SHALL report an explicit candidate error instead of emitting `h2`
- **AND** the error SHALL name the unsupported transport

#### Scenario: Legacy HTTP/2 remains available on V2Fly and sing-box
- **WHEN** a V2Fly or sing-box connection candidate uses legacy HTTP/2
- **THEN** generation SHALL retain support for that transport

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

### Requirement: Defensive listen-address validation in writer
The config writer SHALL validate `AppSettings::listen_address` before invoking any generator. If the value is not a parseable IPv4 or IPv6 literal, the writer SHALL substitute `127.0.0.1`, log a warning, and proceed; it SHALL NOT abort writing.

#### Scenario: Invalid listen address falls back to loopback
- **WHEN** `AppSettings::listen_address` is `"not-an-ip"` and the user triggers a config regeneration
- **THEN** the generated config SHALL contain `"listen": "127.0.0.1"` on every inbound and the writer SHALL log a warning identifying the invalid value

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

### Requirement: Atomic config file writes
The system SHALL write generated config files atomically (write to temp file, then rename) to prevent corruption.

#### Scenario: Crash during write
- **WHEN** the app crashes during config generation
- **THEN** the previously valid config file SHALL remain intact

### Requirement: Reactive config regeneration
Changes to subscriptions, manual nodes, routing, or DNS SHALL trigger regeneration. Regeneration SHALL start immediately when stopped and finish within one second of a subscription update when no session owns the launch path. Launch SHALL await current regeneration. Background and preview regeneration SHALL NOT replace the launch file from launch preparation through session release. Running-session edits SHALL persist and apply after restart or reconnect.

#### Scenario: Subscription update triggers regen
- **WHEN** a subscription update commits and no session owns the config path
- **THEN** regeneration SHALL run within one second

#### Scenario: Disconnected routing change triggers regen
- **WHEN** a routing edit commits while disconnected
- **THEN** regeneration SHALL start immediately

#### Scenario: Disconnected manual node change triggers regen
- **WHEN** a manual-node edit commits while disconnected
- **THEN** regeneration SHALL start immediately

#### Scenario: Launch overlaps regeneration
- **WHEN** Connect is requested during background regeneration
- **THEN** launch SHALL wait for regeneration before preparing its owned config

#### Scenario: Active launch configuration
- **WHEN** preview or regeneration runs while a session owns the launch file
- **THEN** it SHALL leave that file unchanged

#### Scenario: Connected DNS change waits for restart
- **WHEN** a DNS edit commits while a session is active
- **THEN** it SHALL take effect only on restart or reconnect

#### Scenario: Connected manual node change waits for restart
- **WHEN** a manual-node edit commits while a session is active
- **THEN** it SHALL take effect only on restart or reconnect

### Requirement: Generated configs live in runtime directory
Generated configs SHALL use the active profile's `runtime_dir/generated/` unless `backend.config_output_dir` is set. Relocated app-owned generated configs SHALL have mode `0600` before relocation is reported complete.

#### Scenario: Default output path
- **WHEN** the user generates a backend config without an override
- **THEN** it SHALL use the active profile's `runtime_dir/generated/` directory

#### Scenario: User override still wins
- **WHEN** `backend.config_output_dir` is set
- **THEN** generation SHALL use that directory instead

#### Scenario: Generated configs are profile-isolated
- **WHEN** production and development generate files without an override
- **THEN** each SHALL use its own runtime directory

#### Scenario: Legacy generated config is relocated
- **WHEN** an app-owned legacy config with loose permissions is migrated
- **THEN** the installed config SHALL have mode `0600`

### Requirement: Generate sing-box TUN inbound
When TUN is enabled and the backend is sing-box, the system SHALL add a native `tun` inbound to the generated config alongside the existing `mixed`/`http` inbounds. The inbound SHALL set `auto_route: true`, the configured interface name, address(es), MTU, `stack`, `strict_route`, and `exclude_routes` → `route_exclude_address`. The legacy `sniff`/`dns_mode` inbound fields SHALL NOT be emitted (removed in sing-box 1.13.0); instead the route section SHALL be prepended with a `{ "inbound": ["tun-in"], "action": "sniff" }` rule, and, when DNS is enabled and `dns_hijack` is `Hijack`, a `{ "protocol": "dns", "action": "hijack-dns" }` rule immediately after it. The route section SHALL set `auto_detect_interface: true`.

#### Scenario: sing-box TUN inbound emitted when enabled
- **WHEN** TUN is enabled with sing-box, address `172.19.0.1/30`, MTU 1500, stack system, and strict route on
- **THEN** the generated config inbounds SHALL include a `{ "type": "tun", "auto_route": true, "address": ["172.19.0.1/30"], "mtu": 1500, "stack": "system", "strict_route": true }` entry with no `sniff`/`dns_mode` fields, the route section SHALL include `"auto_detect_interface": true`, and `route.rules` SHALL start with `{ "inbound": ["tun-in"], "action": "sniff" }`

#### Scenario: Excluded routes mapped
- **WHEN** TUN is enabled with `exclude_routes` `["192.168.0.0/16"]`
- **THEN** the sing-box tun inbound SHALL include `"route_exclude_address": ["192.168.0.0/16"]`

#### Scenario: No sing-box TUN inbound when disabled
- **WHEN** TUN is disabled
- **THEN** the generated sing-box config SHALL NOT contain any inbound of type `tun`

### Requirement: Generate xray TUN inbound
When TUN is enabled and the backend is xray, the system SHALL add a native `tun` protocol inbound to the generated config alongside the existing socks/http inbounds, with the configured name, MTU, gateway address(es), DNS, and sniffing enabled; the inbound SHALL NOT set `autoOutboundsInterface`. When `dns_hijack` is `Hijack`, the config SHALL additionally contain a `{"protocol": "dns", "tag": "dns-out"}` outbound and a routing rule `{"network": "udp", "port": 53, "outboundTag": "dns-out"}` placed after the `dns-internal` inboundTag rule and before exclusion and user rules; `Native` and `Disabled` SHALL omit both.

#### Scenario: xray TUN inbound emitted when enabled
- **WHEN** TUN is enabled with xray, address `198.18.0.1/30`, and MTU 1500
- **THEN** the generated config inbounds SHALL include a `{ "protocol": "tun", "settings": { "name": "...", "mtu": 1500, "gateway": ["198.18.0.1/30"] } }` entry with sniffing enabled and no `autoOutboundsInterface` key

#### Scenario: No xray TUN inbound when disabled
- **WHEN** TUN is disabled
- **THEN** the generated xray config SHALL NOT contain any `tun`-protocol inbound

#### Scenario: Application DNS hijacked under Hijack mode
- **WHEN** TUN is enabled with xray and `dns_hijack` is `Hijack`
- **THEN** the config SHALL contain the `dns-out` outbound and the `udp/53 → dns-out` routing rule so TUN-captured plaintext DNS is answered by the built-in resolver

#### Scenario: No hijack under Native or Disabled
- **WHEN** TUN is enabled with xray and `dns_hijack` is `Native` or `Disabled`
- **THEN** the config SHALL contain neither the `dns-out` outbound nor the `udp/53` routing rule

### Requirement: v2ray backend never emits a TUN inbound
When the backend is v2ray, the system SHALL NOT emit a TUN inbound regardless of the persisted `tun.enabled` flag, because v2ray-core has no native TUN support.

#### Scenario: v2ray ignores TUN
- **WHEN** the backend is v2ray and `tun.enabled` is true
- **THEN** the generated v2ray config SHALL contain only the socks and http inbounds and no tun inbound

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

### Requirement: TUN mode DNS resolution is self-contained
TUN SHALL resolve routing decisions and direct dials without the OS resolver. With user DNS off, generation SHALL derive proxy-routed DoH without changing settings. Xray SHALL dispatch bootstrap DNS directly. sing-box SHALL assign a direct bootstrap resolver to unpinned proxy hostnames on the derived path. Both backends SHALL preserve static overrides, cache control, and client subnet for configured and derived DNS.

#### Scenario: xray TUN with DNS settings off derives a DNS plane
- **WHEN** Xray TUN starts with user DNS disabled
- **THEN** the config SHALL contain `dns-internal` DoH at `https://1.1.1.1/dns-query` and route it to the first proxy before user rules

#### Scenario: Xray TUN has no usable configured resolver
- **WHEN** Xray TUN would otherwise emit no resolver
- **THEN** generation SHALL emit the derived DoH resolver

#### Scenario: Host overrides survive the derived path
- **WHEN** the derived Xray TUN path has a usable static pin for the connected node
- **THEN** its DNS `hosts` SHALL preserve the mapping

#### Scenario: Hostname-addressed node gets direct bootstrap resolvers
- **WHEN** an Xray TUN proxy node uses a hostname
- **THEN** `dns.servers` SHALL begin with UDP and then DoH for the exact hostname, both tagged `dns-direct` with `skipFallback: true`
- **AND** only DoH SHALL set `finalQuery: true`, and direct DNS dispatch SHALL be the first rule

#### Scenario: A dead bootstrap transport falls through to the next
- **WHEN** direct UDP cannot answer a bootstrap query
- **THEN** direct DoH SHALL be tried without falling back through the proxy being resolved

#### Scenario: Hostname-addressed DNS servers are bootstrapped too
- **WHEN** an Xray TUN resolver uses a hostname
- **THEN** its exact hostname SHALL be included in the bootstrap scopes

#### Scenario: IP-literal configuration needs no bootstrap
- **WHEN** all proxy and DNS addresses are IP literals
- **THEN** no hostname bootstrap scope SHALL be emitted
- **AND** the direct routing rule SHALL be absent if no other scope uses it

#### Scenario: The direct DNS rule precedes the port-53 hijack
- **WHEN** Xray TUN emits a `dns-direct` scope with DNS hijack enabled
- **THEN** direct dispatch SHALL precede the port-53 hijack rule

#### Scenario: xray direct outbound never uses the OS resolver under TUN
- **WHEN** Xray TUN uses an IPv6 preference or IPv6-only query strategy
- **THEN** the direct outbound SHALL use `UseIPv6` under `sockopt`, not under `settings`
- **AND** IPv4 strategies SHALL use `UseIPv4`
- **AND** other Xray TUN dialing outbounds SHALL also use `streamSettings.sockopt.domainStrategy` for the selected family

#### Scenario: Xray direct dial without TUN
- **WHEN** Xray runs without TUN
- **THEN** the direct outbound SHALL omit the domain strategy fields under both `sockopt` and `settings`

#### Scenario: sing-box TUN with DNS settings off derives a DNS plane
- **WHEN** sing-box TUN starts with user DNS disabled
- **THEN** `dns.final` and `route.default_domain_resolver` SHALL point to the derived proxy-routed DoH resolver
- **AND** an unpinned proxy hostname SHALL instead use the direct `sys-dns-bootstrap` resolver for its dial
- **AND** the bootstrap endpoint SHALL be an IP literal
- **AND** the derived DoH server SHALL use `https://1.1.1.1/dns-query` through the first proxy outbound

#### Scenario: The pin survives the sing-box derived path
- **WHEN** the derived sing-box path has a static host override
- **THEN** it SHALL emit the hosts mapping and place its exact-host rule first

#### Scenario: A pinned proxy outbound resolves from the pin
- **WHEN** the proxy hostname has a usable pin
- **THEN** the outbound SHALL use `hosts` for its dial

#### Scenario: Wrong-family pin under single-family strategy does not bind domain_resolver to hosts
- **WHEN** a proxy hostname's only pin belongs to the excluded address family
- **THEN** the outbound SHALL NOT use `hosts`

#### Scenario: An unpinned outbound is not pointed at the pin
- **WHEN** the proxy hostname has no static pin or the configuration has no DNS section
- **THEN** the outbound SHALL NOT use `hosts`

#### Scenario: Cache control and client subnet survive the sing-box derived path
- **WHEN** the derived path has disabled cache and a client subnet
- **THEN** it SHALL preserve both settings

#### Scenario: Host overrides are filtered to the query strategy's family
- **WHEN** a single-family strategy applies to static host overrides
- **THEN** only matching addresses SHALL be emitted and hosts without a usable address SHALL be omitted

#### Scenario: Dual-stack host overrides deduplicate sing-box hosts rule domains
- **WHEN** a host has IPv4 and IPv6 overrides under a sing-box preference strategy
- **THEN** the hosts mapping SHALL preserve both addresses and the rule SHALL list each domain once in first-seen order

#### Scenario: User-configured DNS is preserved and hardened
- **WHEN** TUN starts with configured DNS servers
- **THEN** generation SHALL keep supported user resolvers
- **AND** Xray SHALL retain proxy dispatch for internal queries not assigned a direct scope

### Requirement: sing-box rule-sets prefer local cached files
When generating a sing-box config, each referenced GeoIP/GeoSite rule-set SHALL be emitted as `type: "local"` with `format: "binary"` and the absolute path of the cached `.srs` file when that file exists in the geodata cache, and as `type: "remote"` otherwise.

#### Scenario: Cached tag becomes a local rule-set
- **WHEN** `geosite-yandex.srs` exists under the geodata rule-set cache and a routing rule references GeoSite "yandex"
- **THEN** the emitted rule-set entry SHALL be `{"type": "local", "format": "binary", "path": "<cache>/geosite-yandex.srs"}` for tag `geosite-yandex`

#### Scenario: Uncached tag falls back to remote
- **WHEN** no cached `.srs` exists for a referenced tag
- **THEN** the emitted rule-set entry for that tag SHALL be `type: "remote"` with the upstream URL

#### Scenario: Mixed local and remote sets coexist
- **WHEN** some referenced tags are cached and others are not
- **THEN** the config SHALL contain local entries for the cached tags and remote entries for the rest, and `experimental.cache_file` SHALL be enabled while any remote entry is present

### Requirement: Generated xray configs load without deprecation warnings
Every xray config the system generates SHALL load on the installed Xray-core without the backend reporting a deprecated or automatically migrated setting, so that a field's removal upstream cannot silently change or break a working configuration. Deprecation notices about a proxy protocol or transport that the user's node itself uses (for example Shadowsocks or WebSocket) are outside this requirement: no generator change can remove them.

#### Scenario: Protocol-level notices are tolerated
- **WHEN** a generated config for a Shadowsocks node or a WebSocket-transport node is checked on Xray-core 26.9.9
- **THEN** the check SHALL succeed, and the only deprecation notices in its output SHALL be the ones naming that protocol or transport

#### Scenario: TUN config on current Xray-core
- **WHEN** an xray TUN config with the DNS feature off and a hostname-addressed REALITY node is checked with `xray run -test` on Xray-core 26.9.9
- **THEN** the check SHALL succeed and its output SHALL contain no line reporting a deprecated setting

### Requirement: WebSocket host is carried on every backend
For a WebSocket node, every generator SHALL send the node's host as the HTTP `Host` of the upgrade request. When the node has custom headers without a `Host` entry (compared case-insensitively) and a host is set, the host SHALL be added as `Host`; a `Host` entry already present in the headers SHALL win over the node host. For xray the resulting `Host` SHALL be emitted in the `wsSettings.host` field, as it already is when the host comes from the headers.

#### Scenario: Headers without Host on v2ray
- **WHEN** the backend is v2ray and a WebSocket node has host `cdn.example.com` and headers `{"User-Agent": "x"}`
- **THEN** `wsSettings.headers` SHALL contain `"Host": "cdn.example.com"` and `"User-Agent": "x"`

#### Scenario: Headers without Host on xray
- **WHEN** the backend is xray and a WebSocket node has host `cdn.example.com` and headers `{"User-Agent": "x"}`
- **THEN** `wsSettings.host` SHALL be `cdn.example.com` and `wsSettings.headers` SHALL contain `"User-Agent": "x"` and no `Host`

#### Scenario: Explicit Host header wins
- **WHEN** a WebSocket node has host `cdn.example.com` and headers `{"host": "front.example.com"}`
- **THEN** every backend SHALL send `front.example.com` as the Host

### Requirement: v2ray backend refuses xray-only node features
V2Fly SHALL reject connection candidates that use REALITY or XHTTP. It SHALL name the node and unsupported feature and continue to the next candidate. V2Fly Real Delay SHALL omit these unsupported candidates and preserve remaining batch indices. For an otherwise supported node with a TLS fingerprint, V2Fly SHALL warn and omit the ignored field without rejecting the node. This requirement SHALL NOT change Xray or sing-box feature support.

#### Scenario: REALITY node on v2ray
- **WHEN** a V2Fly candidate uses REALITY
- **THEN** generation SHALL reject it and name the unsupported feature

#### Scenario: XHTTP node on v2ray
- **WHEN** a V2Fly candidate uses XHTTP
- **THEN** generation SHALL reject it and name the unsupported feature

#### Scenario: Unsupported TLS fingerprint on V2Fly
- **WHEN** a V2Fly candidate uses a TLS fingerprint
- **THEN** generation SHALL warn and keep the candidate without emitting the unsupported field

#### Scenario: Probe batch with a REALITY node on v2ray
- **WHEN** a batch contains a REALITY node and a supported TLS node
- **THEN** the probe config SHALL contain only the TLS node with its original index

#### Scenario: xray keeps REALITY and XHTTP
- **WHEN** an Xray candidate uses REALITY or XHTTP
- **THEN** generation SHALL retain those features

### Requirement: Generated configs apply the backend log settings
The connection config SHALL apply the selected backend log level. V2Fly and Xray SHALL map it to `log.loglevel` and set `log.access` to `none` when connection logging is off. When enabled, access output SHALL go to a stream captured into the rotated backend log. It SHALL NOT create `access.log` in the working directory. sing-box SHALL map the levels to `error`, `warn`, `info`, and `debug` and ignore the connection log switch. Probe configurations SHALL retain fixed log settings.

#### Scenario: Defaults silence xray access lines
- **WHEN** Xray uses default logging settings
- **THEN** `log.loglevel` SHALL be `warning` and `log.access` SHALL be `none`

#### Scenario: Connection log on for v2ray
- **WHEN** connection logging is enabled on V2Fly or Xray
- **THEN** access output SHALL reach the rotated backend log without a working-directory access file

#### Scenario: sing-box level mapping
- **WHEN** sing-box uses the warning level and connection logging is on
- **THEN** it SHALL emit `log.level` as `warn` without a separate access log setting

### Requirement: Domain matchers keep their meaning on every backend
Suffix conditions SHALL match the named domain and subdomains in routing, DNS, derived scopes, and TUN exclusions. Xray and V2Fly SHALL emit `domain:<name>`. sing-box SHALL emit `domain_suffix`. A leading `*.` SHALL be stripped. Emitted suffixes SHALL NOT contain `*`. A full-domain condition SHALL match exactly. A domain keyword SHALL remain a literal substring. Xray and V2Fly SHALL encode it explicitly in both routing and DNS rather than treating its value as matcher syntax.

#### Scenario: Wildcard domain pattern on xray
- **WHEN** an Xray or V2Fly routing rule uses `*.example.com`
- **THEN** generation SHALL emit `domain:example.com`

#### Scenario: Wildcard domain pattern on sing-box
- **WHEN** a sing-box routing rule uses `*.example.com`
- **THEN** generation SHALL emit a `domain_suffix` condition with `example.com`

#### Scenario: Derived DNS domains use the same matcher
- **WHEN** a derived DNS scope comes from a wildcard suffix
- **THEN** it SHALL use the backend's suffix matcher with the wildcard removed

#### Scenario: Keyword resembles matcher syntax
- **WHEN** a domain keyword is `full:example.com`
- **THEN** both Xray and V2Fly SHALL match the literal substring, not exact host `example.com`

#### Scenario: Keyword stays a substring matcher
- **WHEN** a domain keyword is `sina`
- **THEN** each backend SHALL preserve substring matching

### Requirement: sing-box DNS GeoSite rules register route rule-sets
Every active custom or derived DNS GeoSite rule SHALL register its canonical lowercased `geosite-<category>` tag in `route.rule_set`. The generator SHALL use cached binary rule-sets when available and remote rule-sets otherwise. Any remote entry SHALL enable `experimental.cache_file`. Validation and emission SHALL use the same canonical tag rules. The generator SHALL report a config error instead of omitting any enabled routing or DNS rule it cannot represent.

#### Scenario: Custom DNS GeoSite rule without routing GeoSite rule
- **WHEN** a custom DNS rule references `Google` without a separate routing reference
- **THEN** the DNS rule SHALL reference the registered `geosite-google` definition

#### Scenario: Auto-derived DNS GeoSite rule uses lowercased tag
- **WHEN** an auto-derived DNS rule references `CN`
- **THEN** its reference and registered definition SHALL both use `geosite-cn`

#### Scenario: Unsupported GeoSite value
- **WHEN** an enabled rule cannot produce a valid canonical sing-box rule-set tag
- **THEN** generation SHALL report the rule and fail without emitting a config that silently drops it

### Requirement: TUN excluded domains preserve unrestricted DNS servers
Xray TUN SHALL create an excluded-domain `skipFallback` entry from the selected resolver's identity. It SHALL retain that resolver's effective transport, port, and address. It SHALL retain a selected unrestricted server separately for general queries. Effective DNS SHALL use the same selection and report both scopes and paths accurately.

#### Scenario: Unrestricted direct server stays available alongside excluded domains
- **WHEN** Xray TUN excludes `corp.example.com` and selects an unrestricted resolver
- **THEN** generation SHALL keep the unrestricted resolver and emit a separate direct `skipFallback` scope
- **AND** Effective DNS SHALL report both entries

#### Scenario: Two resolvers share an address
- **WHEN** the selected resolver shares its address with another server using a different protocol or port
- **THEN** the scoped entry and Effective DNS SHALL use the selected resolver's protocol and port

### Requirement: sing-box auto-derived DNS rules preserve domain matcher kind
When DNS is enabled with `use_custom_rules = false` on sing-box, auto-derived DNS rules SHALL preserve each routing rule's matcher kind: `Domain` maps to `domain_suffix`, `DomainKeyword` maps to `domain_keyword`, `DomainFull` maps to `domain`, and `GeoSite` maps to `rule_set`.

#### Scenario: Keyword and full-domain routing rules derive matching sing-box DNS fields
- **WHEN** DNS is enabled on sing-box with auto-derived rules, a direct routing rule has `DomainKeyword("yandex")`, and a proxy routing rule has `DomainFull("api.example.com")`
- **THEN** `dns.rules` SHALL emit `{"domain_keyword": ["yandex"], "server": "domestic"}` and `{"domain": ["api.example.com"], "server": "remote"}` without converting either to `domain_suffix`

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

### Requirement: Outbound TCP keepalive
Every dialing outbound (proxy, detour, and direct/freedom; excluding blackhole, block, and dns) SHALL emit TCP keepalive from `tcp_keepalive_secs` regardless of TUN state. When positive, v2ray/xray SHALL set `streamSettings.sockopt.tcpKeepAliveIdle` and `tcpKeepAliveInterval`, and sing-box SHALL set `tcp_keep_alive` and `tcp_keep_alive_interval`. When 0, v2ray/xray SHALL omit both fields and sing-box SHALL set `disable_tcp_keep_alive`.

#### Scenario: xray emits keepalive with TUN disabled
- **WHEN** the backend is `xray`, TUN is disabled, and `tcp_keepalive_secs` is default `30`
- **THEN** every proxy outbound and the `direct` (`freedom`) outbound SHALL set `streamSettings.sockopt.tcpKeepAliveIdle` to `30` and `streamSettings.sockopt.tcpKeepAliveInterval` to `10`, while `block` (`blackhole`) SHALL have no `sockopt`

#### Scenario: xray merges keepalive with TUN sockopt fields
- **WHEN** the backend is `xray`, TUN is enabled, and `tcp_keepalive_secs` is `30`
- **THEN** every dialing outbound's `streamSettings.sockopt` SHALL contain `mark: 255`, `domainStrategy`, `tcpKeepAliveIdle: 30`, and `tcpKeepAliveInterval: 10`, and `dns-out` and `block` SHALL have no `sockopt`

#### Scenario: v2ray emits keepalive on dialing outbounds including Shadowsocks and detour nodes
- **WHEN** the backend is `v2ray`, `tcp_keepalive_secs` is `60`, and the config has a primary outbound, a detour outbound, and `direct`
- **THEN** all three dialing outbounds SHALL set `streamSettings.sockopt.tcpKeepAliveIdle` to `60` and `tcpKeepAliveInterval` to `20`, while `block` SHALL NOT

#### Scenario: Zero retains backend keepalive defaults on v2ray and xray
- **WHEN** the backend is `v2ray` or `xray` and `tcp_keepalive_secs` is `0`
- **THEN** no outbound SHALL contain `tcpKeepAliveIdle` or `tcpKeepAliveInterval`

#### Scenario: sing-box emits keepalive durations on dialing outbounds
- **WHEN** the backend is `sing-box` and `tcp_keepalive_secs` is `30`
- **THEN** every proxy outbound and the `direct` outbound SHALL set `"tcp_keep_alive": "30s"` and `"tcp_keep_alive_interval": "10s"` without `disable_tcp_keep_alive`, while `block` SHALL NOT carry dial keepalive fields

#### Scenario: sing-box disables keepalive when set to zero
- **WHEN** the backend is `sing-box` and `tcp_keepalive_secs` is `0`
- **THEN** every dialing outbound SHALL set `"disable_tcp_keep_alive": true` and SHALL omit `tcp_keep_alive` and `tcp_keep_alive_interval`

#### Scenario: Real Delay probe configs remain unaffected
- **WHEN** a Real Delay probe config is generated for `xray`, `v2ray`, or `sing-box`
- **THEN** the probe generator SHALL NOT inject persistent TCP keepalive fields

### Requirement: Xray outbound settings are flat
Xray SHALL put the endpoint and user fields of every VLESS, VMess, Trojan, and Shadowsocks outbound directly in `settings`. It SHALL NOT emit the nested `vnext` or `servers` entries. `settings` SHALL hold `address` and `port` with `id` and `encryption`, or `id` and `security`, or `password`, or `method` and `password`. A VLESS `flow` SHALL sit at the `settings` level and only for `xtls-rprx-vision` or `xtls-rprx-vision-udp443`. V2Fly SHALL keep the nested form.

#### Scenario: VLESS outbound is flat on xray
- **WHEN** the backend is xray and the candidate is a VLESS node with flow `xtls-rprx-vision`
- **THEN** the outbound `settings` SHALL equal `address`, `port`, `id`, `encryption`, and `flow`, and SHALL contain no `vnext`

#### Scenario: VMess outbound is flat on xray
- **WHEN** the backend is xray and the candidate is a VMess node
- **THEN** the outbound `settings` SHALL equal `address`, `port`, `id`, and `security`, and SHALL contain no `vnext`

#### Scenario: Trojan outbound is flat on xray
- **WHEN** the backend is xray and the candidate is a Trojan node
- **THEN** the outbound `settings` SHALL equal `address`, `port`, and `password`, and SHALL contain no `servers`

#### Scenario: Shadowsocks outbound is flat on xray
- **WHEN** the backend is xray and the candidate is a Shadowsocks node
- **THEN** the outbound `settings` SHALL equal `address`, `port`, `method`, and `password`, and SHALL contain no `servers`

#### Scenario: V2Fly keeps the nested form
- **WHEN** the backend is v2ray and the candidate is a VLESS, VMess, Trojan, or Shadowsocks node
- **THEN** VLESS and VMess `settings` SHALL keep `vnext[0].users[0]`, with a VLESS `flow` inside the user entry, and Trojan and Shadowsocks `settings` SHALL keep `servers[0]`
