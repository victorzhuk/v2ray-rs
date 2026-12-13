# Spec Delta

## MODIFIED Requirements

### Requirement: Minimize to tray
The system SHALL minimize on close only when the preference is enabled, the tray service is active and a host is confirmed on the session bus. Otherwise it SHALL start normal shutdown. A hidden application SHALL retain its controller, active session and editable state independently of the window.

#### Scenario: Close button minimizes
- **WHEN** the user clicks the window close button, minimize-to-tray is enabled, the tray service is active and `StatusNotifierWatcher.IsStatusNotifierHostRegistered` is `true` on session D-Bus
- **THEN** the main window SHALL be hidden and the app SHALL continue running in the tray

#### Scenario: Close button quits when no tray host is registered
- **WHEN** the user clicks the window close button, minimize-to-tray is enabled, and no `StatusNotifierHost` is registered on session D-Bus (or D-Bus query fails)
- **THEN** the application SHALL run its normal quit path instead of hiding the window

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
- **THEN** exactly one main window SHALL be presented using the same controller and writer

#### Scenario: Hidden quit needs attention
- **WHEN** a normal quit from the tray encounters an unresolved write or cleanup failure and the display is available
- **THEN** the client SHALL present the window with the failure and recovery actions and remain available for retry
