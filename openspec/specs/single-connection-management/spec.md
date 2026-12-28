# Spec: Single Connection Management

## Purpose

Allow users to manage manual proxy nodes and their participation in connection planning.

## Requirements

### Requirement: Manual proxy nodes
The system SHALL allow users to define, save, edit, enable, disable, and delete individual manual proxy nodes. URI-based add and edit paths SHALL validate the parsed node via `ProxyNode::validate()` before persisting, and filtered manual-node lists and Real Delay displays SHALL stay synchronized with manual-node mutations and completed probe results.

#### Scenario: Add a manual VLESS node
- **WHEN** the user clicks "Add Manual Node" and selects `VLESS`
- **THEN** the system presents a VLESS form and saves the created node to manual-node persistence

#### Scenario: Invalid URI node rejected in GPUI
- **WHEN** the user pastes a manual node URI that fails `ProxyNode::validate()`
- **THEN** GPUI SHALL display the validation error and SHALL NOT save the node

#### Scenario: Manual list filter and Real Delay reflect updates
- **WHEN** a manual node is toggled or receives a Real Delay measurement while a filter is active
- **THEN** GPUI SHALL invalidate the manual-node filter cache and record the Real Delay value in `node_real_delay`

#### Scenario: Edit a manual Shadowsocks node
- **WHEN** the user edits an existing `Shadowsocks` manual node
- **THEN** the updated protocol fields are saved back to manual-node persistence

#### Scenario: Delete a manual Trojan node
- **WHEN** the user deletes a `Trojan` manual node
- **THEN** the node is removed from manual-node persistence and no longer appears in the nodes list

### Requirement: Protocol-specific manual node forms
The system SHALL provide protocol-specific forms for VLESS, VMess, Shadowsocks, and Trojan using the existing proxy-node model fields, and editing an existing manual node SHALL preserve transport metadata not exposed as editable form fields (such as custom WebSocket HTTP headers) when the transport type remains WebSocket.

#### Scenario: Choose VMess in the add dialog
- **WHEN** the user selects `VMess`
- **THEN** the form shows the VMess fields required by the proxy-node model

#### Scenario: Choose Trojan in the add dialog
- **WHEN** the user selects `Trojan`
- **THEN** the form shows the Trojan fields required by the proxy-node model

#### Scenario: Editing a WebSocket manual node preserves custom headers
- **WHEN** an existing manual node has `TransportSettings::Ws` with custom `headers` (for example `{"User-Agent": "custom"}`) and the user edits its remark, address, or WebSocket path/host and saves
- **THEN** the saved manual node SHALL retain its existing custom `headers` map instead of clearing it

### Requirement: Enabled manual nodes participate in connection planning
Enabled manual nodes SHALL participate in candidate planning and manual-node changes SHALL follow the connected-state restart policy. Explicit direct-node connects SHALL fail cleanly without substituting another node if the requested target is disabled or removed, and SHALL anchor `session_target` without failing over to unrelated nodes.

#### Scenario: Disabled direct target does not silently switch nodes
- **WHEN** the user requests a direct connect to a node that was disabled or removed
- **THEN** the app SHALL report that the target is unavailable and SHALL NOT connect to a different enabled node

#### Scenario: Enable a manual node while disconnected
- **WHEN** the user enables a manual node while the backend is stopped
- **THEN** it becomes available for candidate planning and config regeneration occurs immediately

#### Scenario: Disable a manual node while disconnected
- **WHEN** the user disables a manual node while the backend is stopped
- **THEN** it is removed from candidate planning and config regeneration occurs immediately

#### Scenario: Edit a manual node while connected
- **WHEN** the user edits a manual node while the backend is connected
- **THEN** the change is persisted but the active runtime config is marked restart-required until the user applies restart or reconnects

#### Scenario: Disable a manual node while connected
- **WHEN** the user disables a manual node while the backend is connected
- **THEN** the change is persisted but the active runtime config remains unchanged until the user applies restart, reconnects later, or discards the pending manual-node changes
