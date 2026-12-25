## ADDED Requirements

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

## MODIFIED Requirements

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

### Requirement: Exclude traffic from the TUN tunnel
TUN destination CIDR and domain exclusions SHALL precede user rules. Only sing-box SHALL exclude processes by name. Domain exclusions SHALL match the domain and subdomains. sing-box SHALL use `domain_suffix`. Xray SHALL use `domain:<name>` in routing and DNS. Excluded DNS SHALL prefer a usable direct server and MAY use another only with direct dispatch. Generation SHALL fail before connection if it cannot provide a direct scope.

#### Scenario: xray excluded domains resolve directly
- **WHEN** enabled Xray TUN DNS has excluded domains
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
- **WHEN** sing-box TUN excludes `example.com` with DNS enabled
- **THEN** its route rules SHALL send the suffix directly before user rules
- **AND** the DNS rule SHALL use a direct resolver scope or report an error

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

### Requirement: Xray probe batches omit unverified TLS nodes
Xray Real Delay SHALL omit nodes with disabled TLS verification or legacy HTTP/2 transport. Retained outbounds SHALL keep their original batch indices. An omitted node SHALL have an unknown result and SHALL NOT cause a supported candidate to fail.

#### Scenario: Mixed batch with unverified TLS node on xray
- **WHEN** nodes 0 and 1 use unverified TLS and legacy HTTP/2 respectively, and node 2 is supported
- **THEN** the probe config SHALL emit only `probe-2` and leave nodes 0 and 1 unknown
