# Anti-DPI Integration Delta

## ADDED Requirements

### Requirement: Anti-DPI combines inline and file domains
The system SHALL filter eligible traffic against the union of inline and file domains. A match in either source SHALL suffice, using existing case-insensitive exact and subdomain matching. Any configured domain source SHALL exclude QUIC. Without either source, eligible traffic SHALL remain unfiltered.

#### Scenario: Each source contributes matches
- **WHEN** the file lists `example.com` and inline settings include `example.org`
- **THEN** eligible TLS traffic for `www.example.com` and `www.example.org` SHALL match, unrelated names SHALL not match, and QUIC SHALL pass through unchanged

#### Scenario: An inline domain works without a file
- **WHEN** an inline domain is set and no hostlist file is configured
- **THEN** the engine SHALL filter eligible traffic using only the inline list

#### Scenario: Existing file-only and unfiltered settings retain their behavior
- **WHEN** saved settings lack an inline list
- **THEN** the system SHALL treat that list as empty, preserve any file-only filter, and leave eligible traffic unfiltered if no file is configured

#### Scenario: Empty file remains a configured filter
- **WHEN** the configured file is empty and there are no inline domains
- **THEN** no domains SHALL match

### Requirement: Inline domains are validated before firewall setup
The system SHALL validate both configured domain sources before installing firewall rules. Invalid inline entries or an unreadable configured file SHALL fail startup before the backend starts. Apply & Restart SHALL use the updated inline list.

#### Scenario: An unreadable file is not ignored
- **WHEN** inline domains are valid but the configured file is unreadable
- **THEN** the next connection attempt SHALL fail with the file error before installing rules or starting the backend

#### Scenario: Invalid inline input does not install rules
- **WHEN** invalid inline domain input reaches the helper
- **THEN** the helper SHALL reject it before installing rules

#### Scenario: Apply & Restart uses the edited list
- **WHEN** the user removes the last inline domain while connected with no file configured and chooses Apply & Restart
- **THEN** the new session SHALL process eligible traffic without a domain filter
