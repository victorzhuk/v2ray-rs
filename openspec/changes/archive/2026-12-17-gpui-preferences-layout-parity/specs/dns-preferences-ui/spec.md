# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

### Requirement: Advanced DNS controls
Advanced DNS controls SHALL contain the full server list, the `use_custom_rules` toggle, the editable custom-rule list, FakeIP settings, and detour fields for xray and sing-box.

#### Scenario: Enable custom rules in Advanced
- **WHEN** the user expands Advanced and enables custom DNS rules
- **THEN** the existing `use_custom_rules` behavior becomes active and the editable custom-rule list is shown

#### Scenario: Extra servers remain editable in Advanced
- **WHEN** the DNS config contains additional nonstandard servers
- **THEN** the primary section continues to show only the standard roles and Advanced retains the full server list unchanged

### Requirement: DNS server list management
The DNS page SHALL display the list of configured DNS servers with controls to add, edit, and remove servers. The Servers group SHALL include a "Providers" button that opens a provider picker dialog.

#### Scenario: Add DNS server via dialog
- **WHEN** the user clicks the add button in the Servers group
- **THEN** the dialog SHALL offer tag, protocol selection, address, port and optional detour selection for supported backends

#### Scenario: Edit existing DNS server
- **WHEN** the user activates an existing server row
- **THEN** an edit dialog SHALL appear pre-filled with the server's current settings

#### Scenario: Remove DNS server
- **WHEN** the user removes a DNS server that is referenced by a DNS rule
- **THEN** the system SHALL warn the user before removing and clean up referencing rules

#### Scenario: Default servers shown on first open
- **WHEN** the user opens DNS Preferences for the first time
- **THEN** the server list SHALL show the two default servers (remote DoH 1.1.1.1, domestic UDP 223.5.5.5)

#### Scenario: Providers button visible in Servers group
- **WHEN** the DNS page is displayed with DNS enabled
- **THEN** the Servers group SHALL include a "Providers" button

#### Scenario: Provider picker dialog
- **WHEN** the user clicks the "Providers" button
- **THEN** a dialog SHALL appear listing all built-in DNS providers, each with name, description, and an "Apply" button

#### Scenario: Apply shows confirmation before replacing
- **WHEN** the user clicks "Apply" on a provider in the dialog
- **THEN** a confirmation prompt SHALL appear asking to confirm replacing current DNS servers

#### Scenario: Apply confirmed updates servers
- **WHEN** the user confirms the apply action
- **THEN** the DNS server list in preferences SHALL update immediately to show the provider's servers, and the strategy dropdown SHALL update to the provider's strategy

#### Scenario: Apply cancelled preserves servers
- **WHEN** the user cancels the apply confirmation
- **THEN** the current DNS server list SHALL remain unchanged

#### Scenario: Apply provider persists settings
- **WHEN** the user confirms applying a provider preset
- **THEN** the settings SHALL be saved via the existing auto-persist callback

#### Scenario: Server list accessible via Advanced
- **WHEN** the user opens the DNS preferences page
- **THEN** the full editable server list is accessible by expanding the Advanced section, not at the top level of the page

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
