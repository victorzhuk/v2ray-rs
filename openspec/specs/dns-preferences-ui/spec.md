## Purpose

Provide a Preferences UI for enabling, viewing, and editing DNS servers, strategy, rules, FakeIP, hosts, and advanced settings.

## Requirements

### Requirement: DNS Preferences page
The Preferences dialog SHALL include a "DNS" page with icon `network-transmit-symbolic` that provides controls for all DNS configuration settings.

#### Scenario: DNS page visible in Preferences
- **WHEN** the user opens Preferences
- **THEN** a "DNS" page SHALL appear alongside System, Network, and Routing pages

### Requirement: DNS master toggle
The DNS page SHALL provide a master toggle. When disabled, DNS edit controls SHALL be insensitive. Read-only Effective DNS SHALL remain available. Enabling DNS SHALL use the validated settings mutation. If validation or persistence fails, the page SHALL report the error and restore the prior switch state.

#### Scenario: DNS disabled hides controls
- **WHEN** DNS is turned off
- **THEN** DNS server, rule, FakeIP, and advanced edit controls SHALL become insensitive

#### Scenario: DNS enabled activates controls
- **WHEN** enabling DNS passes validation and commits
- **THEN** the toggle SHALL remain on and DNS edit controls SHALL become interactive

#### Scenario: Enabling invalid DNS
- **WHEN** the user enables DNS with an invalid configuration
- **THEN** the prior saved settings and switch state SHALL remain unchanged
- **AND** the page SHALL show the validation error

### Requirement: DNS strategy selector
The DNS page SHALL have a dropdown to select the IP query strategy (Prefer IPv4, Prefer IPv6, IPv4 Only, IPv6 Only).

#### Scenario: Strategy selection persists
- **WHEN** the user selects "IPv6 Only" from the strategy dropdown
- **THEN** the setting SHALL be saved to AppSettings and reflected in the next config generation

### Requirement: Simplified default DNS projection
The DNS page SHALL show dedicated `remote` and `domestic` rows as the primary surface, while keeping the full server list available in Advanced.

#### Scenario: Standard config shows remote and domestic rows
- **WHEN** the user opens the DNS preferences page with standard `remote` and `domestic` servers configured
- **THEN** the primary section shows those two rows first

#### Scenario: Config without standard tags
- **WHEN** the current DNS config lacks a `remote` or `domestic` server tag
- **THEN** the primary row shows "Not configured" and the full editable server list remains available in Advanced without silent tag normalization

#### Scenario: Custom rules active indicator in primary view
- **WHEN** `use_custom_rules` is true
- **THEN** the primary DNS section SHALL indicate that custom DNS rules are active (e.g. via subtitle text or an info row), so the user is aware without expanding Advanced

### Requirement: Advanced DNS controls
Advanced DNS controls SHALL contain the full server list, the `use_custom_rules` toggle, the editable custom-rule list, FakeIP settings, and detour fields for xray and sing-box.

#### Scenario: Enable custom rules in Advanced
- **WHEN** the user expands Advanced and enables custom DNS rules
- **THEN** the existing `use_custom_rules` behavior becomes active and the editable custom-rule list is shown

#### Scenario: Extra servers remain editable in Advanced
- **WHEN** the DNS config contains additional nonstandard servers
- **THEN** the primary section continues to show only the standard roles and Advanced retains the full server list unchanged

### Requirement: DNS server list management
The DNS page SHALL list servers and provide add, edit, remove, and provider selection controls. Server editing SHALL offer tag, protocol, address, port, and supported detour choices. An edit SHALL compare the full original server with the current entry before replacement. A stale edit SHALL report a conflict. Removing a referenced server SHALL require warning and SHALL clean up referencing rules. The full list SHALL remain in Advanced.

#### Scenario: Add DNS server via dialog
- **WHEN** the user adds a server
- **THEN** the editor SHALL offer tag, protocol, address, port, and supported detours

#### Scenario: Edit existing DNS server
- **WHEN** the user opens an existing server
- **THEN** the editor SHALL be pre-filled with its current settings

#### Scenario: Default servers shown on first open
- **WHEN** the user first opens the server list with default settings
- **THEN** it SHALL show the remote DoH server at 1.1.1.1 and domestic UDP server at 223.5.5.5

#### Scenario: Server list accessible via Advanced
- **WHEN** the user expands Advanced
- **THEN** the full server list SHALL be available there

#### Scenario: Same-tag edit becomes stale
- **WHEN** another edit changes a server without changing its tag while the original editor is open
- **THEN** a save from that editor SHALL report a conflict and keep the newer server

#### Scenario: Remove DNS server
- **WHEN** the user removes a server used by a DNS rule
- **THEN** the UI SHALL warn before removal and clean up matching references on confirmation

#### Scenario: Providers button visible in Servers group
- **WHEN** DNS is enabled
- **THEN** the Servers group SHALL show the Providers button

#### Scenario: Provider picker dialog
- **WHEN** the user opens Providers with DNS enabled
- **THEN** the picker SHALL show built-in providers with name, description, and Apply

#### Scenario: Apply shows confirmation before replacing
- **WHEN** the user selects Apply for a provider
- **THEN** the app SHALL ask for confirmation before replacing the current servers

#### Scenario: Apply confirmed updates servers
- **WHEN** the user confirms replacement
- **THEN** the displayed list and strategy SHALL reflect the provider's values

#### Scenario: Apply cancelled preserves servers
- **WHEN** the user cancels replacement
- **THEN** the current servers SHALL remain unchanged

#### Scenario: Apply provider persists settings
- **WHEN** the user confirms a provider
- **THEN** the app SHALL save the new settings through the auto-save action

### Requirement: DNS rules management
The DNS page SHALL have a rules section with a toggle between auto-derived rules (from routing) and custom rules. When custom rules mode is active, the user SHALL be able to add, edit, and remove DNS rules.

#### Scenario: Auto-derived mode (default)
- **WHEN** the user has not enabled custom DNS rules
- **THEN** the rules section SHALL display a label indicating rules are auto-derived from routing, with no editable rule list

#### Scenario: Custom rules mode
- **WHEN** the user enables custom DNS rules
- **THEN** an editable rule list SHALL appear with add/edit/remove controls

#### Scenario: Add custom DNS rule
- **WHEN** the user adds a DNS rule
- **THEN** a dialog SHALL appear with match type (GeoSite, Domain Suffix, Domain Keyword, Domain Full), match value, and target server tag (dropdown of configured servers)

#### Scenario: Rules section in Advanced
- **WHEN** the user wants to manage DNS routing rules
- **THEN** the rules section is accessible inside Advanced, not as a standalone section at the top level

### Requirement: FakeIP section (sing-box conditional)
The DNS page SHALL show a FakeIP configuration section only when the selected backend is sing-box.

#### Scenario: FakeIP hidden for v2ray
- **WHEN** the selected backend is v2ray or xray
- **THEN** the FakeIP preferences group SHALL NOT be visible

#### Scenario: FakeIP shown for sing-box
- **WHEN** the selected backend is sing-box
- **THEN** the FakeIP group SHALL be visible with an enable toggle and IPv4/IPv6 range entries

#### Scenario: FakeIP inside Advanced for sing-box
- **WHEN** the selected backend is sing-box and the user expands Advanced
- **THEN** the FakeIP group is visible inside Advanced, not as a top-level section

### Requirement: Advanced DNS settings
The DNS page SHALL have an Advanced section containing the full server list, rules section, hosts section, FakeIP settings, the custom-rules toggle, disable-cache toggle, and client-subnet entry.

#### Scenario: Disable cache toggle
- **WHEN** the user toggles "Disable DNS cache"
- **THEN** the disable_cache setting SHALL be saved and applied to config generation

#### Scenario: Client subnet entry
- **WHEN** the user enters a client subnet IP
- **THEN** the value SHALL be validated as a valid IPv4 or IPv6 address and saved

#### Scenario: Advanced contains all complex controls
- **WHEN** the user expands the Advanced section
- **THEN** it contains servers, rules, hosts, FakeIP, the custom-rules toggle, disable-cache toggle, and client-subnet entry

### Requirement: Static hosts table
The DNS page SHALL have a Hosts group where users can add and remove static domain→IP mappings.

#### Scenario: Add host override
- **WHEN** the user adds a host entry with domain "ads.example.com" and IP "127.0.0.1"
- **THEN** the entry SHALL appear in the hosts list and be persisted

#### Scenario: Remove host override
- **WHEN** the user removes a host entry
- **THEN** the entry SHALL be removed from the list and persisted immediately

#### Scenario: Hosts group inside Advanced
- **WHEN** the user wants to manage static host overrides
- **THEN** the Hosts group is accessible inside Advanced, not as a standalone section at the top level

### Requirement: Settings changes auto-persist
All DNS preference changes SHALL be saved immediately via the existing `on_settings_changed` callback pattern, consistent with other Preferences pages.

#### Scenario: Change persists without explicit save
- **WHEN** the user modifies any DNS setting
- **THEN** the change SHALL be persisted to settings.toml via the callback, without requiring a save button

### Requirement: Downgrade warning in the DNS server dialog
The DNS server dialog SHALL keep every protocol selectable regardless of the active backend, and SHALL show an inline warning when the selected protocol will be downgraded for the active backend, naming the effective protocol. The warning SHALL be derived from the same core compatibility function used by the config generators.

#### Scenario: Selecting an unsupported protocol warns inline
- **WHEN** the active backend is v2ray and the user selects DoT, DoQ, or H3 (or the backend is xray and the user selects H3) in the server dialog
- **THEN** an inline warning SHALL state that the server will run as DoH on the active backend, and saving SHALL still be allowed

#### Scenario: Supported protocol shows no warning
- **WHEN** the selected protocol is natively supported by the active backend
- **THEN** no downgrade warning SHALL be shown

### Requirement: Downgrade indicator on saved DNS server rows
The DNS server list SHALL passively mark saved servers whose configured protocol the active backend will not honor, so a backend switch cannot leave a silent downgrade invisible.

#### Scenario: Backend switch reveals affected servers
- **WHEN** the active backend changes and a saved DNS server's protocol will be downgraded on it
- **THEN** that server's row SHALL show a downgrade indicator naming the effective protocol

#### Scenario: Stored protocol is preserved
- **WHEN** a saved server's protocol is unsupported by the active backend
- **THEN** the stored protocol value SHALL remain unchanged unless the user edits it

### Requirement: Programmatic widget updates do not re-enter handlers
When DNS preferences reflect a programmatic update, handlers SHALL NOT dispatch a new user edit. No borrow of shared settings SHALL span an operation capable of invoking a change handler synchronously.

#### Scenario: Applying a provider preset re-syncs the page
- **WHEN** the user applies a DNS provider preset while the IP strategy is set to something other than the preset's
- **THEN** the master enable switch and the strategy row SHALL both update to the preset's values, the settings SHALL be mutated once, and the application SHALL NOT abort

#### Scenario: Suppressed handlers do not write settings back
- **WHEN** the page drives a widget programmatically
- **THEN** the widget's change handler SHALL make no settings mutation and emit no settings change for that update

### Requirement: Detour is configurable for every backend that honors it
The detour control in the DNS server dialog SHALL retain the chosen value for every backend that can act on it — sing-box, which emits it on the server object, and xray, which expresses a direct detour as a routing rule. The value SHALL NOT be discarded on save for those backends.

#### Scenario: Detour is retained for xray
- **WHEN** the user sets a server's detour to direct while the backend is xray and saves
- **THEN** the saved server SHALL keep that detour instead of having it cleared

#### Scenario: Detour stays available for sing-box
- **WHEN** the backend is sing-box
- **THEN** the detour control SHALL behave as before

### Requirement: Detour applicability is explained per backend
The detour control in the DNS server dialog SHALL state its effect for the selected backend. For xray it SHALL state that only `direct` has an effect and only while TUN is enabled. For sing-box it SHALL state that `proxy` sends the server through the proxy and `direct` dials it directly.

#### Scenario: xray note
- **WHEN** the backend is xray and the user opens the DNS server dialog
- **THEN** the detour row SHALL state that only `direct` applies, and only with TUN enabled

#### Scenario: sing-box note
- **WHEN** the backend is sing-box and the user opens the DNS server dialog
- **THEN** the detour row SHALL state that `proxy` routes the server through the proxy and `direct` dials it directly

### Requirement: Warning for private DNS servers routed through the proxy
The DNS server dialog SHALL show a non-blocking inline warning while the entered address, detour, and active backend make the server flagged as a private DNS server routed through the proxy, stating that queries will reach the proxy server's network and suggesting detour `direct`. The server's row in the list and in the primary section SHALL show the same warning. Saving SHALL remain allowed.

#### Scenario: Warning while editing
- **WHEN** the active backend is sing-box and the user enters address `127.0.0.1` with detour `proxy`
- **THEN** the dialog SHALL show the warning and the Save response SHALL stay enabled

#### Scenario: Warning clears on direct detour
- **WHEN** the user changes that server's detour to `direct`
- **THEN** the warning SHALL disappear

#### Scenario: Saved flagged server marked
- **WHEN** a saved server is flagged for the active backend
- **THEN** its row SHALL show the warning text

### Requirement: Strategy options reflect the backend
The IP strategy selector SHALL keep its four options and stored values, and when the active backend is xray or v2ray SHALL show a note that "Prefer IPv4" and "Prefer IPv6" query only the preferred address family on that backend. For sing-box no note SHALL be shown.

#### Scenario: xray strategy note
- **WHEN** the active backend is xray and the DNS page is shown
- **THEN** the strategy row SHALL show the note that Prefer options use only the preferred family

#### Scenario: sing-box shows no note
- **WHEN** the active backend is sing-box
- **THEN** the strategy row SHALL show no family note

### Requirement: Missing auto-split tag is shown
While custom DNS rules are off, the primary `remote` or `domestic` row whose tag has no configured server SHALL state that DNS rules derived from routing for that server are skipped, instead of only "Not configured".

#### Scenario: Domestic tag missing in auto mode
- **WHEN** `use_custom_rules` is false and no server is tagged `domestic`
- **THEN** the Domestic row SHALL state that routing-derived DNS rules for direct traffic are skipped

#### Scenario: Custom rules active
- **WHEN** `use_custom_rules` is true and no server is tagged `domestic`
- **THEN** the Domestic row SHALL show "Not configured" without the skipped-rules note

### Requirement: DNS rule keyword values are validated
The DNS rule dialog SHALL validate a Domain Keyword value with the same rule as routing keyword rules and SHALL NOT save a value containing `*` or whitespace, showing the validation message inline. Stored DNS keyword rules with such a value SHALL stay unchanged. Their rows SHALL be marked invalid with error styling and use the validation message as their subtitle.

#### Scenario: Wildcard DNS keyword rejected
- **WHEN** the user adds a DNS rule with match type Domain Keyword and value `*.cn`
- **THEN** the dialog SHALL show an inline error and the rule SHALL NOT be saved

#### Scenario: Stored wildcard DNS keyword surfaced
- **WHEN** stored settings contain a DNS keyword rule `*.cn`
- **THEN** the settings SHALL load unchanged and the rule's row SHALL show the validation error as its subtitle

### Requirement: Effective DNS summary
The DNS page SHALL show a read-only "Effective DNS" summary of the resolvers a connection with the current settings, selected backend, TUN state, and enabled subscription and manual node addresses would use, listing each resolver's address, transport, path, source, and scope. The summary SHALL stay visible and readable while the DNS master toggle is off. It SHALL update when DNS, TUN, backend, routing, or node settings change. When one or more enabled subscriptions have an enabled imported profile with DNS settings, the summary SHALL name those subscriptions and state that their nodes use the profile's DNS instead.

#### Scenario: Fallback shown while DNS is off
- **WHEN** the backend is xray, TUN is enabled, DNS is disabled, and the user opens the DNS page
- **THEN** the summary SHALL list `https://1.1.1.1/dns-query` and `https://8.8.8.8/dns-query` as fallback resolvers reached through the proxy

#### Scenario: Hostname node bootstrap resolvers shown in Effective DNS
- **WHEN** the backend is xray, TUN is enabled, and an enabled subscription or manual node is addressed by hostname `edge.example.com`
- **THEN** the Effective DNS summary SHALL include the `bootstrap` resolvers (`1.1.1.1:53` UDP and `https://1.1.1.1/dns-query` DoH) scoped to `edge.example.com`

#### Scenario: Summary follows edits
- **WHEN** the user enables DNS on that page
- **THEN** the summary SHALL replace the fallback entries with the configured servers without reopening Preferences

#### Scenario: Imported profile named
- **WHEN** an enabled subscription named "Provider" has an enabled imported profile with DNS settings
- **THEN** the summary SHALL state that nodes from "Provider" use that profile's DNS

### Requirement: DNS dialog preserves unset ports, deletes exact host pairs, and refreshes Effective DNS
Opening the DNS server editor on a server with `port = None` SHALL initialize the port control to `protocol.default_port()` and keep `port = None` on save unless the user customizes the port; changing protocol SHALL update an uncustomized port field to the new protocol's default; opening a server with `detour = None` while `sing-box` is active SHALL initialize the detour selector to `"direct"` matching `sing-box` runtime behavior; static `HostOverride` rows SHALL support editing and deleting exact `(domain, ip)` pairs while rejecting duplicate `(domain, ip)` entries; and `Effective DNS` SHALL refresh when routing rules change in auto-derived mode.

#### Scenario: Editing server tag without touching port preserves default None
- **WHEN** the user opens the edit dialog for a DoH server whose stored `port` is `None`, changes only its tag, and saves
- **THEN** the port control SHALL display `443` on open and the saved server SHALL retain `port = None` rather than persisting `port = Some(1)` or `Some(443)`

#### Scenario: Editing server with unset detour on sing-box defaults selector to direct
- **WHEN** the active backend is `sing-box` and the user opens the edit dialog for a server whose stored `detour` is `None`
- **THEN** the detour selector SHALL initialize to `direct` rather than `proxy`

#### Scenario: Deleting one IP of a multi-address host override keeps siblings
- **WHEN** `dns.hosts` contains `("api.example.com", "1.2.3.4")` and `("api.example.com", "2001:db8::1")` and the user deletes the `1.2.3.4` row
- **THEN** only `("api.example.com", "1.2.3.4")` SHALL be removed and `("api.example.com", "2001:db8::1")` SHALL remain

#### Scenario: Editing one IP of a multi-address host override keeps siblings and rejects duplicates
- **WHEN** `dns.hosts` contains `("api.example.com", "1.2.3.4")` and `("api.example.com", "2001:db8::1")` and the user edits `1.2.3.4` to `1.2.3.5`
- **THEN** only `("api.example.com", "1.2.3.4")` SHALL become `("api.example.com", "1.2.3.5")`, `("api.example.com", "2001:db8::1")` SHALL remain intact, and attempting to edit it to `2001:db8::1` SHALL be rejected inline

### Requirement: DNS rule dialog and list validate every matcher type
The DNS rule dialog SHALL validate GeoSite, Domain Suffix, Domain Keyword, and Domain Full values inline before save, regardless of whether the DNS master toggle is enabled, rejecting invalid values and enabling save for valid values including `*.example.com` and `ru` on Domain Suffix. Stored DNS rules with invalid values of any matcher type SHALL load unchanged, and their rows SHALL apply error styling and show the validation message as their subtitle.

#### Scenario: Wildcard suffix accepted and wildcard full-domain rejected in DNS dialog
- **WHEN** the user enters `*.example.com` in the DNS rule dialog
- **THEN** selecting Domain Suffix SHALL pass inline validation, and switching to Domain Full SHALL show an inline error and disable save even while DNS is disabled

#### Scenario: Stored invalid DNS suffix, GeoSite, or full-domain row badged on load
- **WHEN** stored settings contain custom DNS rules with Domain Suffix `.ru`, GeoSite `GOOGLE`, or Domain Full `*.example.com`
- **THEN** settings SHALL load unchanged and each invalid rule row SHALL carry error styling and show its validation error as the subtitle

### Requirement: DNS protocol labels are human-readable across all six protocols
The DNS Preferences page SHALL display human-readable uppercase/standard protocol labels (`UDP`, `TCP`, `DoH`, `DoT`, `DoQ`, `H3`) on server rows and allow selecting all six protocols when adding or editing a DNS server.

#### Scenario: Server row displays formatted protocol label
- **WHEN** a DNS server is configured with protocol `Doh` or `Udp`
- **THEN** its row SHALL display `DoH` or `UDP` rather than Rust debug names (`Doh`, `Udp`)

#### Scenario: User adds a TCP or H3 DNS server
- **WHEN** the user selects `TCP` or `H3` in the DNS server form, enters a tag and address, and saves
- **THEN** the saved `DnsServerConfig` SHALL persist the chosen protocol and display any backend downgrade warning required for the active backend

### Requirement: DNS controls and Effective DNS summary wrap within card bounds
The DNS Preferences page SHALL wrap provider presets, strategy options, server/rule/host forms, and long `Effective DNS Summary` scope lists within the card width so no toggle, input, or action button overflows horizontally.

#### Scenario: Long geosite list in Effective DNS stays inside card
- **WHEN** `Effective DNS Summary` contains a resolver scoped to twenty comma-separated `geosite:*` categories
- **THEN** the scope text SHALL wrap cleanly across lines inside the card and SHALL NOT widen the Preferences viewport or push toggles off-screen

#### Scenario: Provider presets and server form stay clickable at narrow width
- **WHEN** the user opens Preferences -> DNS in a narrow window
- **THEN** all eight providers in the picker and all switches and form actions in Advanced SHALL fit their containers

### Requirement: GPUI DNS edits target the original entry
GPUI MAY present server and rule dialogs inline within Preferences. Each editor SHALL retain validation, cancellation and focus return.
GPUI SHALL reject a stale target before committing. A draft SHALL NOT mutate saved settings until accepted.

#### Scenario: An intervening deletion shifts a rule
- **WHEN** another rule is removed while a rule editor is open
- **THEN** saving the stale draft SHALL report the conflict without overwriting any rule

#### Scenario: Static overrides share a domain
- **WHEN** the user deletes one of two different addresses for the same domain
- **THEN** the other pair SHALL survive reload
- **AND** editing another pair into that surviving pair SHALL fail without saving

#### Scenario: A referenced server changes tag
- **WHEN** the user renames a server to an unused valid tag
- **THEN** the server and all matching rule references SHALL persist together
- **AND** a duplicate tag SHALL leave both collections unchanged

#### Scenario: A protocol change preserves intent
- **WHEN** a user switches from DoH to UDP with an unset port
- **THEN** the displayed default SHALL change from 443 to 53 while the saved port remains unset
- **AND** an explicitly configured port SHALL survive the same change even if it matched the old default
