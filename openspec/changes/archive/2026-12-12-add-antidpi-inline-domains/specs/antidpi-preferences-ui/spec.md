# Anti-DPI Preferences Delta

## ADDED Requirements

### Requirement: Individual Anti-DPI domains are editable
The Anti-DPI page SHALL let users add one domain at a time, view saved domains, and remove individual entries. These actions SHALL leave the optional hostlist path and file unchanged. The page SHALL explain that either source can match a domain.

#### Scenario: Add a domain alongside a hostlist file
- **WHEN** the user adds `example.com` with a hostlist file configured and reopens Preferences after restarting the app
- **THEN** the inline list SHALL show `example.com`, and the hostlist field and file SHALL be unchanged

#### Scenario: Remove an inline domain
- **WHEN** the user removes one entry from a list with multiple inline domains
- **THEN** only that entry SHALL disappear and the remaining entries SHALL persist

### Requirement: Inline domains are validated before save
Inline entries SHALL be bare ASCII DNS hostnames, including punycode. The system SHALL trim surrounding whitespace, lowercase ASCII, and strip one optional trailing dot. It SHALL reject IP literals, invalid names, duplicates, and more than 128 entries. The page SHALL indicate rejection without changing existing entries or the hostlist path.

#### Scenario: Variant of a saved domain is a duplicate
- **WHEN** `example.com` is saved and the user adds ` Example.COM. `
- **THEN** the page SHALL report a duplicate without saving another entry

#### Scenario: Malformed or excess entry is rejected
- **WHEN** the user adds a URL, wildcard, IP literal, empty string, invalid hostname, or a 129th distinct entry
- **THEN** the page SHALL indicate the error and preserve the saved settings

#### Scenario: Inline edit while connected shows the banner
- **WHEN** the user adds or removes an inline domain while connected
- **THEN** the edit SHALL persist and the restart-required banner SHALL appear without altering the running filter
