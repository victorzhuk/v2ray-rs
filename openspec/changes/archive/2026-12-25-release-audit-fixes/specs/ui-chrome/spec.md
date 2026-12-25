## MODIFIED Requirements

### Requirement: Restart-required banner
While the backend is starting or running, the main window SHALL show a persistent banner when `RuntimeConfigSnapshot::diverges_from` reports divergence from committed settings. The banner SHALL offer Apply & Restart and Discard. Discard SHALL restore affected runtime settings through the shared writer. It SHALL dismiss the banner only after restoration commits. A successful restart or completed disconnect SHALL also resolve the banner.

#### Scenario: Connected DNS or routing change
- **WHEN** a committed DNS or routing edit differs from the launched snapshot
- **THEN** the app SHALL display Apply & Restart and Discard

#### Scenario: Discard cannot save the restoration
- **WHEN** the writer rejects restoration
- **THEN** the app SHALL report the failure and retain the banner

#### Scenario: Divergence resolved
- **WHEN** restoration commits, restart applies the requested changes, or disconnect completes
- **THEN** the app SHALL dismiss the banner
