# config-preview Specification

## Purpose
Gives the user a read-only window onto the exact config file the app generated for the active backend, so what the proxy binary actually consumes can be inspected (and its path shared) without leaving the app. Credential values are masked by default with an explicit reveal, and the view always re-reads from disk rather than a regenerated copy.

## Requirements

### Requirement: View the generated config from the main window
The system SHALL provide a "View Generated Config" action in the main window menu that opens a dialog showing the generated configuration file for the active backend in a monospace, scrollable, read-only view. The dialog SHALL show the literal on-disk file contents (re-read from disk), SHALL offer a Refresh action, and SHALL offer an action that copies the file's path.

#### Scenario: Preview shows the on-disk config
- **WHEN** the user opens View Generated Config and a generated config exists for the active backend
- **THEN** the dialog SHALL display that file's contents as read from disk, not a regenerated in-memory version

#### Scenario: Refresh re-reads the file
- **WHEN** the user activates Refresh in the preview dialog
- **THEN** the view SHALL update to the current on-disk contents

#### Scenario: Copy path
- **WHEN** the user activates the copy action
- **THEN** the file's absolute path SHALL be copied to the clipboard (not the file contents)

### Requirement: Credential redaction with explicit reveal
The preview SHALL mask credentials by default without changing the file. It SHALL preserve `public_key` and mask transport headers except explicit safe allowlist entries, regardless of the containing key. It SHALL remove resolver URL userinfo and mask non-default DoH and H3 path or query tokens. Explicit reveal SHALL show unmodified disk contents. Refresh SHALL preserve the reveal choice for the same file. Consumers SHALL NOT fall back to raw text on redaction failure.

#### Scenario: Redacted by default
- **WHEN** a config contains mixed-case secret keys, a custom credential header, and a tokenized resolver URL with userinfo
- **THEN** the default view SHALL mask the secrets, header value, and URL credentials and tokens
- **AND** it SHALL keep `public_key` visible
- **AND** `id`, `uuid`, `password`, `short_id`, `shortId`, `secret`, `token`, `api_key`, and `auth` SHALL match regardless of key case

#### Scenario: Diagnostics mask transport credentials
- **WHEN** diagnostics format `WsSettings` or `TlsSettings`
- **THEN** they SHALL NOT expose custom header values or TLS short IDs

#### Scenario: Explicit reveal
- **WHEN** the user explicitly reveals the file
- **THEN** the preview SHALL show its unmodified disk contents

#### Scenario: Refresh preserves reveal state
- **WHEN** the user refreshes the same file
- **THEN** the preview SHALL show current contents without changing the reveal choice

#### Scenario: Redaction failure falls back safely
- **WHEN** the file cannot be parsed for redaction
- **THEN** the default view SHALL show a notice rather than raw contents

### Requirement: Empty state when no config exists
The preview SHALL show a distinct empty state explaining why no file exists when the generated config is absent.

#### Scenario: No generated config yet
- **WHEN** the user opens the preview before any config has been generated (no enabled nodes yet, or the runtime directory was cleared)
- **THEN** the dialog SHALL show an empty state naming the expected file location instead of an error

### Requirement: Reveal is scoped to one open preview and file
The preview SHALL start masked when opened or reopened. A path change SHALL immediately clear the previous buffer and reset reveal before the new read starts. Only the latest request for the active view and path SHALL publish content, errors, or a clipboard target. Refresh of the same file SHALL preserve the current reveal choice.

#### Scenario: A slow read completes after a backend switch
- **WHEN** a revealed preview changes from file A to B and A completes last
- **THEN** A SHALL disappear immediately
- **AND** only masked B SHALL be shown when its read completes
- **AND** Copy Path SHALL target only B

#### Scenario: An old request completes after reopening
- **WHEN** the user reopens the same file before the old read completes
- **THEN** the old result SHALL be ignored and the new preview SHALL start masked, including accessible text

#### Scenario: Refresh and mask overlap
- **WHEN** a refresh starts while revealed and the user turns reveal off before it completes
- **THEN** the refreshed content and accessible text SHALL remain masked
