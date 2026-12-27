## MODIFIED Requirements

### Requirement: Inline domains are validated before firewall setup
The helper SHALL validate inline and file domain sources consistently before installing rules, stripping one trailing dot before checking `HOSTLIST_MAX_LINE_BYTES` (253) so `--hosts` matches `--host`. It SHALL enforce finite hostlist entry-count and line-byte limits. Every non-ignored file line SHALL be a valid domain. An unreadable file or invalid entry SHALL fail startup before firewall installation or backend spawn. Apply & Restart SHALL use the updated inline list.

#### Scenario: 253-byte FQDN with trailing dot accepted in both --host and --hosts
- **WHEN** a 253-byte FQDN with one trailing dot (254 bytes raw) is passed via `--hosts` or `--host`
- **THEN** both sources SHALL accept it consistently

#### Scenario: An unreadable file is not ignored
- **WHEN** a configured domain file is unreadable, exceeds a hostlist limit, or contains an invalid domain
- **THEN** setup SHALL report the offending source without installing rules or starting the backend

#### Scenario: Invalid inline input does not install rules
- **WHEN** an inline domain is invalid
- **THEN** setup SHALL report the invalid input without installing rules or starting the backend

#### Scenario: Apply & Restart uses the edited list
- **WHEN** the user removes the last inline domain and restarts a session with no file configured
- **THEN** the new session SHALL process eligible traffic without a domain filter
