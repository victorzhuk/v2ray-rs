## MODIFIED Requirements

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
