# Spec Delta

## ADDED Requirements

### Requirement: Reveal is scoped to one open preview and file
A preview SHALL start masked when opened, reopened or redirected to a different file. It SHALL preserve the current reveal choice on explicit refresh of the same file. Only the latest request for the active view and path SHALL be allowed to publish content, errors or clipboard targets.

#### Scenario: A slow read completes after a backend switch
- **WHEN** a revealed preview of file A switches to file B and A completes last
- **THEN** only B SHALL be shown, masked by default, and Copy Path SHALL copy B's absolute path

#### Scenario: An old request completes after reopening
- **WHEN** a preview closes with a read outstanding and the user reopens the same file
- **THEN** the old result SHALL be ignored and the new preview SHALL start masked, including its accessible text

#### Scenario: Refresh and mask overlap
- **WHEN** a user starts a same-file refresh while revealed and then turns reveal off before the read completes
- **THEN** the refreshed preview SHALL remain masked and no raw content SHALL be exposed through its accessible text
