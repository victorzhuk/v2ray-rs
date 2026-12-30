## MODIFIED Requirements

### Requirement: Tray context menu
The system SHALL display a context menu when the tray icon is activated. Clicking "Disconnect" SHALL stop the active session on `v2ray-rsd`, whereas clicking "Quit" SHALL detach and exit the GUI/tray client while leaving `v2ray-rsd` and any active tunnel running.

#### Scenario: Menu when disconnected
- **WHEN** the user activates the tray icon while disconnected
- **THEN** the menu SHALL show: "Connect", separator, status label ("Status: Disconnected", disabled), separator, "Open Main Window", "Quit"

#### Scenario: Menu when connected
- **WHEN** the user activates the tray icon while connected
- **THEN** the menu SHALL show: "Disconnect", separator, status label ("Status: Connected (node name)", disabled), separator, "Open Main Window", "Quit"

#### Scenario: Menu when connected to manual node
- **WHEN** the user activates the tray icon while connected to a manual node
- **THEN** the menu status label shows `Connected` together with source `Manual` and the active node name

#### Scenario: Disconnect enabled while starting
- **WHEN** the state is Starting
- **THEN** the menu SHALL show an enabled "Disconnect" item that cancels the connection attempt on `v2ray-rsd`

#### Scenario: Connect/Disconnect disabled during transitions
- **WHEN** the state is Stopping or disconnected from `v2ray-rsd`
- **THEN** the Connect/Disconnect menu item SHALL be disabled (not clickable)

#### Scenario: Cleanup is pending
- **WHEN** cleanup is pending
- **THEN** Connect SHALL be disabled
- **AND** Open Main Window and Quit SHALL remain available

### Requirement: Minimize to tray
The system SHALL minimize on close only when the preference is enabled, the tray service is active and a host is confirmed on the session bus. Otherwise it SHALL detach and exit the GUI client while leaving `v2ray-rsd` running. A hidden GUI client SHALL retain its daemon subscription and editable state independently of the window.

#### Scenario: Close button minimizes
- **WHEN** the user clicks the window close button, minimize-to-tray is enabled, the tray service is active and `StatusNotifierWatcher.IsStatusNotifierHostRegistered` is `true` on session D-Bus
- **THEN** the main window SHALL be hidden and the GUI client SHALL continue running in the tray

#### Scenario: Close button quits when no tray host is registered
- **WHEN** the user clicks the window close button, minimize-to-tray is enabled, and no `StatusNotifierHost` is registered on session D-Bus (or D-Bus query fails)
- **THEN** the GUI client SHALL flush pending edits and exit cleanly while leaving `v2ray-rsd` and any active tunnel running

#### Scenario: Restore from tray
- **WHEN** the user clicks "Open Main Window" in the tray menu
- **THEN** one main window SHALL be shown with its prior state and request focus using desktop activation information where available. If the compositor refuses focus, the window SHALL remain visible and reachable

#### Scenario: Losing the tray while hidden
- **WHEN** the registered host or tray service disappears while the client is hidden and the display is available
- **THEN** the client SHALL restore the window without starting another session or losing pending edits

#### Scenario: The host disappears and a new window cannot open
- **WHEN** window restoration fails while the client also needs attention for pending cleanup or an unsaved edit
- **THEN** the client SHALL report the failure outside the missing window, bound automatic retries and retain pending work and recovery evidence
- **AND** a later activation or restored host SHALL allow another attempt without duplicating the session or forcing exit

#### Scenario: Activation and restore overlap
- **WHEN** a tray restore and a second launch request the window before it finishes opening
- **THEN** exactly one main window SHALL be presented using the same daemon client adapter

#### Scenario: Hidden quit needs attention
- **WHEN** a normal GUI quit from the tray encounters an unresolved preference write failure and the display is available
- **THEN** the client SHALL present the window with the failure and retry actions
