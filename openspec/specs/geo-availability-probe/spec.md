# geo-availability-probe Specification

## Purpose
The user can probe each selected node for availability of each built-in service, yielding `available`, `blocked`, or `unknown`. The probe reuses the Real Delay ephemeral probe session and per-node loopback inbounds without disturbing the active connection. Availability probes share the single-session concurrency rule with Real Delay.

## Requirements

### Requirement: User-triggered availability probe per node
The system SHALL provide a user-triggered availability probe that, for each selected node, requests each built-in service's check URL through that node's own tunnel and derives a per-service verdict of `available`, `blocked`, or `unknown`. The probe SHALL reuse the ephemeral probe session and per-node loopback inbounds used by Real Delay, SHALL NOT disturb the active user-facing connection, and SHALL be subject to the same single-session concurrency rule.

#### Scenario: Probe a selection of nodes
- **WHEN** the user invokes "Check availability" on one or more enabled nodes
- **THEN** the system SHALL produce, for each selected node and each built-in service, a verdict of `available`, `blocked`, or `unknown`, and SHALL surface the results without stopping or reconfiguring the user-facing backend

#### Scenario: Probe request follows the gate redirect
- **WHEN** a service check through a node answers with a redirect chain that terminates within the redirect cap
- **THEN** the verdict derivation SHALL evaluate the final URL and body of the chain, not the first hop

#### Scenario: Transport failure is unknown, not blocked
- **WHEN** the service request through a node times out or fails to connect
- **THEN** the verdict SHALL be `unknown` and SHALL NOT be recorded as `blocked`

#### Scenario: Concurrency with Real Delay
- **WHEN** an availability probe is requested while a Real Delay session is running
- **THEN** the request SHALL be queued or rejected with a user-visible toast, and SHALL NOT spawn a second ephemeral backend

### Requirement: Built-in service checks are data-defined
The system SHALL store each service's ID, display name, check URL and block markers in a table. Initial entries SHALL include NotebookLM (`https://notebooklm.google.com/`) and Gemini (`https://gemini.google.com/about`). Both checks SHALL detect refusal markers in the response body. NotebookLM SHALL also check the final URL for `location=unsupported`. Adding or editing a service SHALL NOT require protocol or backend changes.

#### Scenario: NotebookLM rejected exit
- **WHEN** the NotebookLM check through a node terminates at a URL containing `location=unsupported`
- **THEN** the verdict for NotebookLM on that node SHALL be `blocked`

#### Scenario: NotebookLM accepted exit
- **WHEN** the NotebookLM check through a node terminates on the sign-in flow or a landing page without a blocked marker
- **THEN** the verdict for NotebookLM on that node SHALL be `available`

#### Scenario: Gemini refusal marker
- **WHEN** the Gemini check through a node returns a 200 body containing the availability-refusal marker
- **THEN** the verdict for Gemini on that node SHALL be `blocked`

### Requirement: Availability verdict persistence
The system SHALL persist the most recent verdict per node per service, with its checked-at timestamp, in the latency snapshot file. A stale or missing verdict SHALL be representable as unknown and SHALL NOT be displayed as a fresh result.

#### Scenario: Verdict written after a probe
- **WHEN** an availability probe derives a verdict for a node and service
- **THEN** the verdict and checked-at timestamp SHALL be persisted atomically to the latency snapshot file

#### Scenario: Startup hydration of verdicts
- **WHEN** the app launches and the latency snapshot contains verdicts
- **THEN** the availability view SHALL show the persisted verdicts with their original checked-at times without running a probe

### Requirement: Availability results surface in the UI
The system SHALL present availability verdicts in a view listing the probed nodes against the built-in services, with a badge per verdict and its checked-at time. For a `blocked` verdict, the view SHALL show the node's last known egress sample when one exists, so the rejected exit is visible next to the verdict.

#### Scenario: Results view renders per node and service
- **WHEN** an availability probe completes for N nodes and M services
- **THEN** the view SHALL show N×M badges with each verdict and its checked-at time

#### Scenario: Blocked verdict shows the exit
- **WHEN** a node's NotebookLM verdict is `blocked` and the node has a persisted egress sample
- **THEN** the view SHALL show that egress next to the blocked badge

#### Scenario: Unknown verdict is distinct
- **WHEN** a node's service check ended as `unknown`
- **THEN** the view SHALL show an unknown badge and SHALL NOT style it as either available or blocked

### Requirement: Availability checks tunnel HTTPS traffic and ignore host proxy env
Availability requests for HTTP and HTTPS service URLs SHALL tunnel through the tested node's loopback proxy inbound and SHALL ignore ambient host proxy environment variables, ensuring no check exits directly from the host network interface.

#### Scenario: HTTPS service check tunnels through node inbound
- **WHEN** an availability probe checks `https://notebooklm.google.com/` or `https://gemini.google.com/about` for a node
- **THEN** every hop in the redirect chain SHALL be tunneled through that node's loopback inbound and SHALL NOT connect directly from the host

#### Scenario: Host proxy environment variables are ignored
- **WHEN** `NO_PROXY=*` or `HTTPS_PROXY` is set in the application environment during an availability probe
- **THEN** the probe client SHALL ignore those variables and route strictly through the per-node loopback inbound

#### Scenario: The node proxy cannot reach a reachable endpoint
- **WHEN** an availability check targets a reachable endpoint and the node's loopback proxy refuses the request
- **THEN** the probe SHALL report no successful result and the endpoint SHALL receive no direct request
