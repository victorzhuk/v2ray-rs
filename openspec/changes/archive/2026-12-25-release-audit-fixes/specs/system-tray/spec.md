## MODIFIED Requirements

### Requirement: Tray notifications
The system SHALL offer optional desktop notifications based on accepted connection state transitions, independent of coalesced tray snapshots. It SHALL suppress the duplicate pending-cleanup error while retaining ordinary error notifications. Delivery SHALL run asynchronously under a deadline. Desktop shutdown SHALL cancel pending delivery without waiting for the notification service.

#### Scenario: Notifications enabled
- **WHEN** notifications are enabled and the accepted state becomes `Running` or `Error`
- **THEN** the integration SHALL issue a notification unless it duplicates pending cleanup

#### Scenario: Notification service is slow
- **WHEN** ordinary shutdown starts with notification delivery outstanding
- **THEN** both desktop frontends SHALL cancel delivery without delaying exit
