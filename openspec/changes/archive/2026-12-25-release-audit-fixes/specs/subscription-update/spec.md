## ADDED Requirements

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

## MODIFIED Requirements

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

### Requirement: Imported profile DNS and routing inputs are validated
JSON import and runtime generation SHALL validate imported DNS servers, DNS rules, host overrides, and routing rules with the shared domain validators. Invalid elements SHALL be rejected rather than emitted. Import SHALL reject DNS port zero. It SHALL reject `ext:`, `ext-domain:`, and control-containing matchers rather than coercing them into domain keywords.

#### Scenario: Invalid imported routing rule or DNS server is rejected
- **WHEN** imported DNS or routing contains an invalid CIDR, address, port, reserved tag, or unsupported directive
- **THEN** import SHALL reject the element with a warning
- **AND** runtime generation SHALL revalidate active imported profiles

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

### Requirement: Subscription imports bound parsed node count
URI and JSON import or refresh SHALL cap parsed nodes at 4,096 per subscription and payloads at 10 MiB. Decoding SHALL bound line count and bytes per line. The importer SHALL cap retained failures and count the rest without storing records. JSON import SHALL bound routing rules, DNS servers and rules, hosts, and skipped entries. Exceeding an input or collection limit SHALL reject import without replacing committed data.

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
