## Purpose
Define behavior and presentation of subscription, routing, and manual node lists.

## Requirements

### Requirement: Subscription and routing lists use boxed-list styling
Subscription and routing rows SHALL be visibly grouped within rounded boundaries with distinguishable hover, focus and selection states.

#### Scenario: Subscription list renders with boxed-list style
- **WHEN** the subscriptions page displays one or more subscriptions
- **THEN** the user SHALL see a grouped list with rounded borders and indented child rows when expanded

#### Scenario: Routing list renders with boxed-list style
- **WHEN** the routing page displays one or more rules
- **THEN** the user SHALL see ordered rows within the same grouped list style

### Requirement: Stable subscription expansion
Each subscription SHALL expose an accessible expand or collapse action. Preserve expansion and focus by identity during refresh, scrolling and reorder. Remove stale expansion state when a source is deleted.

#### Scenario: Expansion survives virtualization
- **WHEN** the user expands a source, scrolls away, reorders subscriptions and returns
- **THEN** the same source SHALL still reveal its children and a different source at its former position SHALL NOT inherit its expansion

#### Scenario: Keyboard expansion
- **WHEN** a keyboard user activates a focused expander
- **THEN** its announced expanded state and child visibility SHALL change together, with a reveal transition respecting reduced motion

### Requirement: Max two visible suffix widgets per row
List rows SHALL have at most two visible suffix widgets. Secondary actions (update, delete, move up/down, edit) SHALL be placed in a keyboard-accessible row menu.

#### Scenario: Subscription row suffixes
- **WHEN** a subscription row is displayed
- **THEN** only the enable switch and a menu button are visible as suffixes

#### Scenario: Routing rule row suffixes
- **WHEN** a routing rule row is displayed
- **THEN** only the enable switch and a menu button are visible as suffixes

### Requirement: Wizard backend selection uses radio group
Backend choices in the wizard SHALL form one accessible radio group so only one backend can be selected at a time.

#### Scenario: Single backend selection
- **WHEN** user selects a different backend in the wizard
- **THEN** the previously selected backend is automatically deselected

### Requirement: Human-readable action text
Rule action labels SHALL display human-readable strings ("Proxy", "Direct", "Block") instead of Rust debug formatting.

#### Scenario: Rule action displays readable text
- **WHEN** a routing rule row is displayed
- **THEN** the action shows "Proxy", "Direct", or "Block" — not debug format like `Proxy` from `{:?}`

### Requirement: Protocol badges use accent styling
Protocol labels on subscription node rows SHALL use accent or pill styling instead of `"dim-label"`.

#### Scenario: Protocol badge is visually prominent
- **WHEN** a subscription node row displays its protocol
- **THEN** the protocol label uses accent color styling, not dim/gray text

### Requirement: Accessible missing-backend state
The wizard SHALL present a labeled error with an error icon and actionable installation guidance if backend detection finds no supported binary.

#### Scenario: No backends detected
- **WHEN** detection finishes without a supported backend
- **THEN** the guidance SHALL be available to keyboard and screen reader users and no nonexistent backend SHALL be selected

### Requirement: Asynchronous node latency indicators
Node rows in the subscriptions UI SHALL display their most recent latency values and update when manual or scheduled latency refreshes complete.

#### Scenario: Manual latency result updates a row
- **WHEN** a user-triggered latency test finishes for a subscription node
- **THEN** the matching node row updates its latency text and styling without disconnecting the backend

#### Scenario: Scheduled latency result updates a row
- **WHEN** the 10-minute background refresh finishes for an enabled node
- **THEN** the matching node row updates its latency indicator and keeps the current connection state unchanged

#### Scenario: Latency color coding
- **WHEN** a node's latency is below 200ms THEN the label uses success styling (green)
- **WHEN** a node's latency is between 200ms and 499ms THEN the label uses warning styling (yellow)
- **WHEN** a node's latency is 500ms or above THEN the label uses error styling (red)
- **WHEN** a node has no latency data THEN no latency label is shown

#### Scenario: Startup latency display
- **WHEN** the app starts with a persisted latency snapshot
- **THEN** node rows immediately display their last recorded latency values

### Requirement: Manual nodes list uses boxed-list styling
The manual nodes list SHALL use a visually grouped list with rounded borders, consistent with the subscriptions list.

#### Scenario: Manual nodes list renders
- **WHEN** the `Nodes` section displays one or more manual nodes
- **THEN** its rows SHALL have the same grouped appearance as subscription rows

### Requirement: Manual node rows use compact suffix actions
Manual node rows SHALL expose at most two visible suffix widgets, with secondary actions grouped behind a menu button.

#### Scenario: Manual node row suffixes
- **WHEN** a manual node row is displayed
- **THEN** only the enable switch and a menu button are visible as suffix widgets

### Requirement: Per-node Connect action
Node rows in the subscription and manual node lists SHALL offer a Connect action for enabled nodes that triggers a direct connection to that node. The action SHALL be unavailable (hidden or insensitive) for disabled nodes.

#### Scenario: Connect from a manual node row
- **WHEN** the user opens an enabled manual node's row menu and chooses Connect
- **THEN** a direct connection to that node starts

#### Scenario: Connect from a subscription node row
- **WHEN** the user activates the Connect affordance on an enabled subscription node row
- **THEN** a direct connection to that node starts

#### Scenario: Disabled node offers no Connect
- **WHEN** a node is disabled
- **THEN** its row SHALL NOT offer an actionable Connect

### Requirement: Node editor marks fields sing-box ignores
The manual node editor SHALL label the gRPC multi mode switch and the REALITY spider X entry as not used by sing-box, regardless of the active backend, because a node's settings outlive a backend switch. The fields SHALL stay editable and their values SHALL be saved as before.

#### Scenario: gRPC multi mode label
- **WHEN** the user edits a node with the gRPC transport
- **THEN** the multi mode row SHALL state that sing-box does not use it

#### Scenario: Spider X label
- **WHEN** the user edits a node with REALITY enabled
- **THEN** the spider X row SHALL state that sing-box does not use it, and an entered value SHALL still be saved

### Requirement: Node rows show egress location
Subscription node rows SHALL display the node's last known egress sample (location code and address) when one exists, and SHALL display nothing when it does not. Nodes in different subscriptions carrying identical display names SHALL be distinguishable by their shown egress.

#### Scenario: Egress shown after a probe session
- **WHEN** a probe session records egress `AT` and `2001:db8::1` for a node
- **THEN** the node row SHALL show the egress location and address without requiring a list rebuild or disconnecting the backend

#### Scenario: Identical names with different exits are distinguishable
- **WHEN** two subscription nodes both labelled `Germany - Nuremberg` carry egress samples `DE` and `AT` respectively
- **THEN** the two rows SHALL show different egress values matching each node's own sample

#### Scenario: No sample shows nothing
- **WHEN** a node has never been probed or its last egress attempt failed with no prior sample
- **THEN** the node row SHALL NOT show an egress placeholder or an empty egress label

### Requirement: Editor dialogs stay open on validation error
Add and edit dialogs for routing rules, manual nodes, and subscriptions SHALL validate inputs before closing so invalid submissions display inline errors and block confirmation without discarding user input.

#### Scenario: Invalid routing rule or manual node edit preserves typed input
- **WHEN** the user submits an invalid CIDR, domain pattern, or port in an Add/Edit dialog
- **THEN** the dialog SHALL remain open with inline validation feedback and all user-typed fields intact

### Requirement: Node widgets update by ID and wizard preserves loaded state
The subscription view SHALL apply latency and egress by subscription and node ID. The controller SHALL discard removed or changed samples before persistence and report failed writes without marking them committed. Bulk completion SHALL index results by node ID, traverse each affected subscription once, and leave unrelated rows intact. Both frontends SHALL share one toolkit-independent import-link decoder. The wizard SHALL preserve settings and synchronize manual nodes on completion.

#### Scenario: Subscription node latency badge updates in place via widget map
- **WHEN** a current probe sample arrives for a visible node
- **THEN** the visible row SHALL update in place by stable node ID

#### Scenario: An off-screen node receives a result
- **WHEN** a current probe sample arrives for an off-screen node
- **THEN** the row SHALL show that sample when it next becomes visible

#### Scenario: Late result after configuration change
- **WHEN** a probe returns after the measured node, connection settings, or backend changed
- **THEN** the result SHALL NOT be saved or overwrite a newer sample

#### Scenario: Probe result cannot be saved
- **WHEN** sample persistence fails
- **THEN** the app SHALL report the failure without presenting the result as committed

#### Scenario: Wizard strips v2raytun import prefix and preserves settings
- **WHEN** the same import link is supplied in GTK or GPUI onboarding or subscription editing
- **THEN** every entry point SHALL produce the same source or validation error
- **AND** successful onboarding SHALL retain existing settings and synchronize manual nodes

### Requirement: Workspace toolbar filters items by status
GPUI SHALL combine text search with All, Enabled or Reachable across both tabs.
Enabled SHALL match the node's enabled flag. Reachable SHALL match any current TCP latency, Real Delay or available verdict.
Subscription counts SHALL reflect the full list.

#### Scenario: Enabled filter hides disabled subscription nodes
- **WHEN** a subscription has 7 enabled nodes and 24 disabled nodes and the user selects `Enabled` in the workspace toolbar
- **THEN** expanding that subscription SHALL display only the 7 enabled nodes while the header continues to show `7/31`

#### Scenario: Reachable filter shows only probed reachable nodes
- **WHEN** a subscription contains nodes with latency samples or passing availability verdicts alongside untested or unreachable nodes and the user selects `Reachable`
- **THEN** only nodes with a recorded TCP latency, Real Delay, or passing availability verdict SHALL be displayed

#### Scenario: Status filter combines with text search
- **WHEN** the user selects `Enabled` and types `"Germany"` into `Filter nodes...`
- **THEN** only enabled nodes matching `"Germany"` SHALL be shown

#### Scenario: Status filter applies to Manual Nodes tab
- **WHEN** the user switches to the `Nodes` tab with `Enabled` or `Reachable` selected
- **THEN** only manual nodes satisfying the active status filter (and any search query) SHALL be displayed

#### Scenario: A failed measurement replaces a prior success
- **WHEN** the last TCP probe fails after a successful probe
- **THEN** TCP alone SHALL no longer qualify that node, including after restart
- **AND** an independent Real Delay sample or available verdict SHALL still qualify it

#### Scenario: A removed node returns a late result
- **WHEN** a delayed result arrives after removal and another node has the same label
- **THEN** the replacement SHALL NOT inherit the result
