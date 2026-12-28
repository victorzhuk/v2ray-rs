## MODIFIED Requirements

### Requirement: Fetch error classification
The subscription fetcher SHALL distinguish malformed or unsupported URLs, redirect refusals (`InvalidUrl`), oversized responses (`ResponseTooLarge`), and invalid UTF-8 (`InvalidEncoding`) as non-transient errors separate from retryable `NetworkError`/`Timeout`, SHALL check chunk size before extending its buffer, and SHALL classify mid-stream timeouts as `Timeout`.

#### Scenario: Malformed URL reported distinctly
- **WHEN** a subscription source URL is not a valid http(s) URL
- **THEN** the fetch error SHALL identify it as an invalid URL rather than a network error

#### Scenario: Redirect refusal or oversized response fails without retry
- **WHEN** a fetch hits a blocked redirect, exceeds 10 MiB, or contains invalid UTF-8
- **THEN** `is_transient()` SHALL return `false` and `fetch_with_retry` SHALL NOT retry

### Requirement: Imported Xray routing rules preserve single-condition semantics
When importing Xray JSON routing rules, the importer SHALL allowlist supported rule keys (`type`, `outboundTag`, `domain`, `ip`, `protocol`, `port`, `network`, and benign metadata such as `ruleTag`/`enabled`), reject non-string `type` values, ignore `protocol: "dns"` outbounds instead of mapping them to direct, fold `network: "tcp,udp"` as a no-op when paired with a single supported matcher, and drop any rule carrying multiple matcher axes or unsupported matchers (including `sourceIP`, `localIP`, `localPort`, `process`, and `vlessRoute`) as a whole with a surfaced warning.

#### Scenario: Single matcher with tcp,udp imports cleanly
- **WHEN** an Xray JSON routing rule specifies `"ip": ["geoip:private"]`, `"network": "tcp,udp"`, and `"outboundTag": "direct"`
- **THEN** the importer SHALL import the rule as `GeoIP(PRIVATE) -> Direct` without warning

#### Scenario: Unknown modern Xray rule matcher drops the whole rule
- **WHEN** an Xray JSON routing rule specifies `"sourceIP": ["10.0.0.0/8"]` alongside `"domain": ["example.com"]`
- **THEN** the importer SHALL drop the entire rule with a warning instead of widening it to all traffic for `example.com`

#### Scenario: Multi-axis QUIC block rule is dropped whole instead of widened
- **WHEN** an Xray JSON routing rule specifies `"network": "udp"`, `"port": "443"`, and `"outboundTag": "block"`
- **THEN** the importer SHALL drop the entire rule and emit a warning instead of importing an unconditional UDP block rule

#### Scenario: DNS outbound rule is not mapped to direct
- **WHEN** an Xray JSON bundle defines `{"tag": "dns-out", "protocol": "dns"}` and a routing rule targeting `"dns-out"`
- **THEN** `"dns-out"` SHALL NOT be classified as a direct outbound and rules targeting it SHALL be skipped cleanly

### Requirement: Imported profile DNS and routing inputs are validated
JSON import and runtime generation SHALL validate imported DNS servers (reading object-form `port` values), DNS rules, host overrides (rejecting local/private domains via `host_is_private_or_local`), and routing rules with the shared domain validators. Invalid elements SHALL be rejected rather than emitted. Import SHALL reject DNS port zero. It SHALL reject `ext:`, `ext-domain:`, and control-containing matchers rather than coercing them into domain keywords.

#### Scenario: Invalid imported routing rule or DNS server is rejected
- **WHEN** imported DNS or routing contains an invalid CIDR, address, port, reserved tag, or unsupported directive
- **THEN** import SHALL reject the element with a warning
- **AND** runtime generation SHALL revalidate active imported profiles

#### Scenario: Imported dns.hosts rejects localhost domain override
- **WHEN** an imported JSON bundle maps `"localhost"` or `"foo.localhost"` to an external IP
- **THEN** the importer SHALL reject that host override with a warning

#### Scenario: Imported wildcard full-domain rule is skipped with warning
- **WHEN** an import contains `full:*.example.com`
- **THEN** the entry SHALL be skipped with a warning

#### Scenario: Imported wildcard or TLD DNS suffix rule is accepted
- **WHEN** an import contains `domain:*.example.com` or `domain:cn`
- **THEN** the importer SHALL retain the suffix

### Requirement: Subscription imports bound parsed node count
URI and JSON import or refresh SHALL cap parsed nodes at 4,096 per subscription and payloads at 10 MiB, enforcing JSON bundle element caps early before cloning or validating excess items and requiring config objects before entering bundle mode. Decoding SHALL use one shared whitespace/padding-tolerant base64 helper and bound line count and bytes per line. The importer SHALL cap retained failures and count the rest without storing records. JSON import SHALL bound routing rules, DNS servers and rules, hosts, and skipped entries. Exceeding an input or collection limit SHALL reject import without replacing committed data.

#### Scenario: Oversized JSON array fails early without cloning
- **WHEN** `parse_json_subscription` receives a JSON array exceeding element/node limits or containing non-object items like `[1,2,3]`
- **THEN** it SHALL reject or bail early without allocating cloned `routing`/`dns` trees per element

#### Scenario: URI subscription exceeding maximum node count fails cleanly
- **WHEN** a URI subscription exceeds the maximum parsed node count
- **THEN** import SHALL report the limit without committing any nodes

#### Scenario: Refresh exceeding node cap preserves previous subscription nodes
- **WHEN** a refresh exceeds the maximum parsed node count
- **THEN** it SHALL report the limit and preserve existing subscription nodes

#### Scenario: Decoded input or imported collection exceeds its limit
- **WHEN** a payload exceeds a line or imported collection limit
- **THEN** import SHALL report the limit and preserve existing subscription data

#### Scenario: Failure reporting reaches capacity
- **WHEN** an otherwise in-limit list produces more failures than can be retained
- **THEN** the result SHALL retain only the bounded failure details, count the rest, and keep valid nodes

### Requirement: Subscription HTTP fetches block private initial URLs and DNS answers
Subscription HTTP fetches SHALL disable ambient proxy env vars (`.no_proxy()`), share a process-wide default refresh concurrency semaphore, report `PrivateTargetRejected` using its own rejected host field, and validate the initial request URL and every resolved DNS socket address against the same public-target policy applied to redirects, rejecting loopback, link-local, RFC 1918 private, RFC 6598 shared, RFC 2544 benchmarking, unique-local, unspecified, broadcast, IPv4-mapped private IPv6 addresses, and `localhost` hostnames before connecting.

#### Scenario: Direct private or metadata subscription URL is rejected before connect
- **WHEN** a user or `v2raytun://import/` link supplies `http://127.0.0.1:8080/sub`, `http://169.254.169.254/latest/meta-data/`, or `https://localhost/sub`
- **THEN** the subscription fetch SHALL fail immediately as a non-transient error without opening a socket or retrying

#### Scenario: Public hostname resolving to a private IP is rejected
- **WHEN** a subscription URL uses a non-`localhost` domain name whose DNS lookup returns `127.0.0.1`, `10.0.0.1`, `169.254.169.254`, or `::1`
- **THEN** the subscription client SHALL refuse the resolved address and fail the fetch before establishing a TCP or TLS connection

#### Scenario: Ambient HTTP_PROXY cannot bypass SSRF policy
- **WHEN** `HTTP_PROXY` or `ALL_PROXY` is set in the environment during a subscription refresh
- **THEN** the production `SubscriptionService` client SHALL bypass ambient proxies and enforce `PublicTargetsResolver` directly

### Requirement: URI scheme case-insensitivity, credential decoding, Trojan TLS, and VMess bounds
URI parsers SHALL accept case-insensitive schemes across all protocols, percent-decode VLESS and Trojan userinfo (preserving `:` in Trojan passwords), reject empty optional strings as `None` (defaulting empty `scy` to `"auto"`), parse string/checked `u32` `alterId`, reject SIP002 `?plugin=`, default Trojan TLS to enabled on every port unless `security=none` is set, reject oversized VMess base64 inputs before decoding, and validate port numbers within `1..=65535`.

#### Scenario: Trojan password containing colon is preserved
- **WHEN** `parse_uri` receives `trojan://user:secret@example.com:443#node`
- **THEN** the parsed node SHALL store `password = "user:secret"`

#### Scenario: Empty optional VMess/VLESS/Trojan fields do not break validation
- **WHEN** a URI carries `sni=`, `fp=`, `"scy": ""`, or `"aid": "64"`
- **THEN** empty `sni`/`fp` SHALL fall back cleanly, empty `scy` SHALL become `"auto"`, and string `"aid"` SHALL parse as `64`

#### Scenario: SIP002 Shadowsocks plugin is rejected
- **WHEN** `parse_ss` receives a URI with a non-empty `?plugin=` parameter
- **THEN** parsing SHALL return an error instead of silently dropping the plugin

#### Scenario: Uppercase VMess and Shadowsocks schemes parse
- **WHEN** `parse_uri` receives `VMESS://...` or `SS://...` with valid payloads
- **THEN** both URIs SHALL parse identically to lowercase schemes

#### Scenario: Trojan on non-443 port keeps TLS enabled by default
- **WHEN** `parse_uri` receives `trojan://secret%40pass@example.com:8443#node` with no `security` query parameter
- **THEN** the parsed node SHALL have `password = "secret@pass"` and `tls = Some(TlsSettings { verify: true, .. })`

#### Scenario: VMess oversized payload or out-of-range port rejected
- **WHEN** a `vmess://` URI exceeds the encoded length cap for 64 KiB or carries `"port": 70000`
- **THEN** `parse_uri` SHALL fail with `ParseError::InvalidFormat` without allocating an unbounded buffer or truncating the port
