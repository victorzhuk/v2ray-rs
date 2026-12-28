## Purpose

Defines how subscriptions are fetched, retried, and reconciled — including fetch-error classification (transient vs terminal), automatic periodic updates, and node reconciliation that preserves user preferences.

## Requirements

### Requirement: Manual subscription update
Manual refresh SHALL preserve valid nodes and report partial parse failures. The writer SHALL reconcile a fetch result against the latest committed subscription with the same stable ID and source. It SHALL preserve current user-owned fields and reject results for a removed or changed source. The view SHALL report success only after commit. Subscription edits SHALL target stable IDs and reconcile from the committed snapshot plus still-pending edits.

#### Scenario: Manual update with mixed valid and invalid URIs
- **WHEN** refresh returns valid nodes and rejected entries within import limits
- **THEN** the update SHALL persist reconciled valid nodes and report skipped entries

#### Scenario: A refresh overlaps a user edit
- **WHEN** the user edits a subscription while its fetch is in flight
- **THEN** the writer SHALL apply the fetch to the latest matching source without reverting user-owned fields

#### Scenario: Source removed, replaced, or save rejected
- **WHEN** the source no longer matches or persistence fails
- **THEN** the view SHALL NOT report success or replace the committed rows
- **AND** it SHALL retain only still-pending edits

### Requirement: Automatic subscription update
The system SHALL periodically update subscriptions configured for automatic update. A new URL subscription SHALL inherit the global interval unless it specifies an override. A saved interval SHALL be nonzero. Transient HTTP 408, 429, or 5xx errors, connection failures, and timeouts SHALL retry up to three times with exponential backoff and be logged. Terminal failures SHALL fail immediately without a retry.

#### Scenario: Auto-update triggers
- **WHEN** automatic update is enabled and a new URL feed has no override
- **THEN** it SHALL run on the global interval and follow later changes to that interval

#### Scenario: Invalid interval
- **WHEN** a save supplies zero as an interval
- **THEN** the save SHALL be rejected

#### Scenario: Auto-update failure
- **WHEN** a scheduled fetch fails with a transient error
- **THEN** it SHALL follow the bounded retry policy

#### Scenario: Terminal fetch error fails fast
- **WHEN** a scheduled fetch fails with a terminal error
- **THEN** it SHALL be reported without retry or sleep

### Requirement: Update node reconciliation
The system SHALL reconcile updated subscription nodes with existing data, matching nodes by address, port, and protocol to preserve user preferences.

#### Scenario: Matching node keeps enabled state
- **WHEN** an updated subscription still contains a previously known node
- **THEN** the system SHALL preserve that node's enabled state

### Requirement: Fetch error classification
The subscription fetcher SHALL distinguish malformed or unsupported URLs, redirect refusals (`InvalidUrl`), oversized responses (`ResponseTooLarge`), and invalid UTF-8 (`InvalidEncoding`) as non-transient errors separate from retryable `NetworkError`/`Timeout`, SHALL check chunk size before extending its buffer, and SHALL classify mid-stream timeouts as `Timeout`.

#### Scenario: Malformed URL reported distinctly
- **WHEN** a subscription source URL is not a valid http(s) URL
- **THEN** the fetch error SHALL identify it as an invalid URL rather than a network error

#### Scenario: Redirect refusal or oversized response fails without retry
- **WHEN** a fetch hits a blocked redirect, exceeds 10 MiB, or contains invalid UTF-8
- **THEN** `is_transient()` SHALL return `false` and `fetch_with_retry` SHALL NOT retry

### Requirement: Subscription refresh is offered on REALITY auth rejection
When a connect candidate's failure is classified as REALITY auth rejection and the candidate's node belongs to a subscription, the failure report SHALL offer a refresh action for that subscription. The offer SHALL appear at most once per connection per subscription regardless of how many of the subscription's nodes were classified, and the refresh itself SHALL remain user-initiated through the existing manual update flow.

#### Scenario: Offer names the owning subscription
- **WHEN** a REALITY auth rejection is classified on a node from subscription S
- **THEN** the failure report SHALL offer a refresh action for S

#### Scenario: One offer per connection per subscription
- **WHEN** candidates from subscription S are classified twice within one connection
- **THEN** the refresh offer SHALL appear exactly once

#### Scenario: Refresh stays user-initiated
- **WHEN** the classification fires
- **THEN** the system SHALL NOT start a subscription update on its own; the update SHALL run only after the user activates the offered action

#### Scenario: Classification on a manual node offers nothing
- **WHEN** a REALITY auth rejection is classified on a manual node with no owning subscription
- **THEN** the failure report SHALL show the classification without a refresh offer

### Requirement: Safe subscription imports
Routine HTTP fetch errors SHALL omit arbitrary response bodies. Local imports SHALL require an absolute path and a regular file of at most 10 MiB. They SHALL NOT block asynchronous workers. App-managed blobs SHALL be opened without following symlinks and SHALL be verified to remain within their storage directory. Retained failures and local-source errors SHALL use only bounded excerpts of rejected lines.

#### Scenario: Oversized local source
- **WHEN** a source path is relative, exceeds 10 MiB, is not regular, or points to an app-managed blob that cannot be opened safely
- **THEN** import SHALL fail without replacing existing subscription data

#### Scenario: Server rejects a refresh
- **WHEN** a server returns an arbitrary error body or a malformed file line is long
- **THEN** the error SHALL omit the HTTP body or retain only a bounded excerpt of the file line

### Requirement: Connection identity reconciliation
Reconciliation SHALL index exact connection identity without remarks. It SHALL match unchanged settings before endpoint fallback and consume equal old matches in their original order. Fallback SHALL apply only to unique unmatched address, port, and protocol pairs. Changed connection settings SHALL invalidate affected samples. In-flight measurements of the old configuration SHALL NOT restore them.

#### Scenario: Reordered endpoint duplicates
- **WHEN** distinct configurations sharing one endpoint change order
- **THEN** each SHALL retain its own ID and enabled state
- **AND** indistinguishable exact matches SHALL consume old entries in original order

#### Scenario: A changed connection has an outstanding measurement
- **WHEN** unique endpoint fallback retains an ID after connection settings change
- **THEN** old samples SHALL be invalidated and a late old measurement SHALL be ignored

### Requirement: Subscription HTTP redirects block private and local targets
Subscription HTTP fetches SHALL evaluate each redirect hop and reject redirects to loopback, link-local, RFC 1918 private, RFC 6598 shared address space (`100.64.0.0/10`), RFC 2544 benchmarking (`198.18.0.0/15`), unique-local, unspecified, or broadcast IP literals (including IPv4-mapped IPv6 forms), or `localhost` hostnames.

#### Scenario: Public subscription redirects to loopback or metadata IP
- **WHEN** fetching an `https://` subscription URL returns a `302` redirect to `http://127.0.0.1:8080/sub` or `http://169.254.169.254/latest/meta-data/`
- **THEN** the fetcher SHALL abort the redirect and return a terminal fetch error without connecting to the redirect target

#### Scenario: Public subscription redirects to CGNAT or benchmarking IP
- **WHEN** fetching an `https://` subscription URL returns a redirect to `https://100.64.0.1/sub`, `https://198.18.0.1/sub`, or `https://[::ffff:100.64.0.1]/sub`
- **THEN** the fetcher SHALL abort the redirect and return a terminal fetch error without connecting to the redirect target

#### Scenario: Public-to-public HTTPS redirect succeeds
- **WHEN** fetching a subscription URL redirects across public hosts within the redirect limit
- **THEN** the fetcher SHALL follow the redirect normally

### Requirement: Remote subscription profiles require explicit opt-in
Subscriptions created from HTTP or HTTPS URLs SHALL default `use_imported_profile` to `false`, and missing persisted values SHALL deserialize as `false` while preserving explicit booleans. Local-file and pasted JSON bundle imports SHALL default `use_imported_profile` to `true`, and the UI SHALL expose a toggle per subscription carrying an imported profile.

#### Scenario: URL subscription keeps imported profile inactive until enabled
- **WHEN** a user adds an `https://` subscription returning a full Xray JSON config with DNS and routing sections
- **THEN** the subscription's nodes SHALL be imported with `use_imported_profile = false`, its DNS and routing profile SHALL NOT override user settings until the user enables the profile toggle in the subscription UI, and a notice SHALL state that an imported profile is available

#### Scenario: Local JSON file import enables profile by default
- **WHEN** a user imports a full Xray JSON bundle from a local file or pasted JSON text
- **THEN** `use_imported_profile` SHALL default to `true`

#### Scenario: Existing persisted boolean survives reload
- **WHEN** `subscriptions.json` contains an explicit `"use_imported_profile": true` or `"use_imported_profile": false`, or omits the field on legacy records
- **THEN** explicit booleans SHALL load unchanged and omitted fields SHALL default to `false`

### Requirement: Imported TLS nodes with disabled verification are rejected
Subscription URI and JSON importers SHALL reject TLS proxy nodes that disable certificate verification (`allowInsecure`) and SHALL report a warning naming the skipped node without aborting valid nodes in the same source.

#### Scenario: JSON outbound with allowInsecure is skipped with warning
- **WHEN** an imported JSON bundle contains a TLS outbound with `"allowInsecure": true` alongside a valid TLS outbound
- **THEN** the `allowInsecure` outbound SHALL be omitted from imported nodes, the valid outbound SHALL be kept, and a warning naming the skipped outbound SHALL be returned

#### Scenario: URI with allowInsecure=1 is skipped with warning
- **WHEN** a subscription line contains `allowInsecure=1` or `allowInsecure=true` on a TLS URI
- **THEN** parsing that URI SHALL fail with an error naming disabled TLS verification and other valid URIs in the subscription SHALL still import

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

### Requirement: URI and VMess parsers support XHTTP and reject unknown transports
URI and VMess JSON parsers SHALL map `xhttp` and `splithttp` to `TransportSettings::Xhttp` with path, host, and mode. The default mode SHALL be `auto`. Unknown transports SHALL fail parsing instead of falling back to TCP. URI ALPN parsing SHALL discard empty tokens and preserve the order of remaining tokens.

#### Scenario: VLESS URI with type=xhttp parses as XHTTP
- **WHEN** a VLESS or Trojan URI specifies `type=xhttp`, path `/split`, a host, and `packet-up` mode
- **THEN** parsing SHALL preserve those XHTTP fields

#### Scenario: Unknown URI transport fails instead of becoming TCP
- **WHEN** a URI names an unsupported transport such as `httpupgrade` or `kcp`
- **THEN** parsing SHALL return `ParseError::InvalidFormat` naming the transport

#### Scenario: Empty ALPN tokens
- **WHEN** a URI supplies empty ALPN or a list with empty elements
- **THEN** the parsed node SHALL contain no empty ALPN values

### Requirement: IPv6 host normalization across parsers and TCP ping
URI and JSON importers SHALL remove brackets around valid IPv6 literals before storing outbound or DNS addresses. `ProxyNode` validation SHALL reject bracketed addresses. TCP latency probes SHALL dial IPv6 literals with the configured port.

#### Scenario: VLESS IPv6 URI stores bare IPv6 and pings cleanly
- **WHEN** a `vless://uuid@[2001:db8::1]:443?security=tls#v6` URI is parsed and tested with `tcp_ping`
- **THEN** `node.address()` SHALL be `"2001:db8::1"`, `ProxyNode::validate` SHALL accept it while rejecting stray brackets, and `tcp_ping` SHALL dial `[2001:db8::1]:443` without address parse failure

#### Scenario: JSON import normalizes a bracketed IPv6 outbound
- **WHEN** a JSON outbound supplies a valid IPv6 literal enclosed in brackets
- **THEN** the importer SHALL store the bare literal and the model SHALL accept the resulting node
- **AND** direct validation of the same node with its brackets retained SHALL fail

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

### Requirement: Xray JSON DNS server schemes and pseudo-servers import accurately
Xray JSON import SHALL reject DNS URLs using `+local` schemes. It SHALL reject loopback, unspecified, and link-local resolver literals. It SHALL skip `localhost`, `fakedns`, and DoH or H3 URLs with unsupported custom paths, with a surfaced warning. It SHALL NOT coerce those entries to UDP on port 53.

#### Scenario: Local-mode Xray DNS URLs preserve transport and direct detour
- **WHEN** a DNS entry uses `https+local://`, `quic+local://`, or `tcp+local://`
- **THEN** import SHALL reject that entry with a warning instead of preserving its transport and direct detour

#### Scenario: Prohibited resolver literal
- **WHEN** a DNS entry specifies a loopback, unspecified, or link-local address
- **THEN** import SHALL reject that entry with a warning without creating a resolver

#### Scenario: Pseudo-servers and custom DoH paths are skipped with warnings
- **WHEN** a DNS entry is `localhost`, `fakedns`, or a DoH URL with an unsupported custom path
- **THEN** the importer SHALL skip it with a warning without inventing a UDP server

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

### Requirement: Xray JSON import reads flat and nested outbound settings
`parse_json_subscription` SHALL read a VLESS, VMess, Trojan, or Shadowsocks outbound from both outbound settings shapes. The flat shape holds the endpoint and user fields directly in `settings`, as Xray-core introduced in 25.10.15. The nested shape holds them under `vnext` or `servers`. One bundle MAY mix both shapes. A flat outbound without an address or port SHALL be skipped with the reason the nested shape already yields.

#### Scenario: Flat bundle imports all four protocols
- **WHEN** an Xray JSON bundle holds one flat VLESS, VMess, Trojan, and Shadowsocks outbound
- **THEN** import SHALL produce four nodes with each outbound's address, port, and credentials and SHALL report no error

#### Scenario: Mixed bundle imports both shapes
- **WHEN** an Xray JSON bundle holds nested and flat outbounds
- **THEN** import SHALL produce one node per outbound in bundle order and SHALL report no error

#### Scenario: Flat outbound without a port is skipped with a reason
- **WHEN** a flat VLESS outbound carries no port
- **THEN** import SHALL produce no node for it and SHALL report the existing reason `vless: missing port`
