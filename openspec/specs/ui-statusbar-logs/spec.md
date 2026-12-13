## Purpose

Define the persistent connection status bar, icon+label connect button, connection health feedback, and bounded log history pane.

## Requirements

### Requirement: Persistent connection bar
The bottom bar SHALL show status and connection details at the start and the connection action at the end. Connection controls SHALL remain available when logs scroll or the split is resized.

#### Scenario: Log traffic during a reconnect
- **WHEN** new lines arrive during a reconnect attempt
- **THEN** the attempt label and actionable Disconnect button SHALL remain visible

### Requirement: Connect button has icon and label
The connect/disconnect button SHALL display both a symbolic icon and a text label.

#### Scenario: Disconnected state button appearance
- **WHEN** the proxy is disconnected
- **THEN** the button shows a symbolic connect icon with "Connect" label and primary styling

#### Scenario: Connected state button appearance
- **WHEN** the proxy is connected
- **THEN** the button shows a symbolic disconnect icon with "Disconnect" label and destructive styling

#### Scenario: Starting state button is actionable
- **WHEN** the connection is starting, including an in-place crash respawn
- **THEN** the button shows the "Disconnect" label with destructive styling, stays sensitive, and invoking it cancels the attempt

#### Scenario: Stopping
- **WHEN** a disconnect has been requested and teardown is running
- **THEN** the connection action SHALL be disabled until the next accepted state permits interaction

### Requirement: Bounded log history
The log pane SHALL retain at most 10,000 recent displayed lines across stops and starts, support selection, copying and Clear Logs, and show a stopped indicator without obscuring retained content. Clearing the view SHALL leave persisted diagnostics intact.

#### Scenario: A session stops after a burst
- **WHEN** 10,001 lines arrive and the backend stops
- **THEN** the final 10,000 lines SHALL remain readable with a stopped indicator and the oldest line SHALL be evicted

#### Scenario: Start after clearing
- **WHEN** the user clears the stopped view and starts another session
- **THEN** the stopped indicator SHALL disappear while running and only new lines SHALL appear

### Requirement: Status bar shows connection health
While the connection is `Running`, the status bar SHALL reflect connection health. An unhealthy session SHALL show `Proxy not responding` as the status text, with the connection details followed by the last probe failure. A healthy session whose DNS through the proxy is marked failing SHALL show `Connected` with the details prefixed by `DNS via proxy failing`. A healthy session without the DNS mark SHALL show the existing connected text. The connect button SHALL keep its connected appearance in all three cases.

#### Scenario: Unhealthy status text
- **WHEN** the connection is `Running` and unhealthy with last failure `certificate has expired`
- **THEN** the status text SHALL be `Proxy not responding` and the details SHALL end with the failure reason

#### Scenario: DNS failing status text
- **WHEN** the connection is `Running`, healthy, and DNS through the proxy is marked failing
- **THEN** the status text SHALL be `Connected` and the details SHALL start with `DNS via proxy failing`

#### Scenario: Health recovers
- **WHEN** an unhealthy session becomes healthy with no DNS mark
- **THEN** the status bar SHALL show the same text as any connected session
