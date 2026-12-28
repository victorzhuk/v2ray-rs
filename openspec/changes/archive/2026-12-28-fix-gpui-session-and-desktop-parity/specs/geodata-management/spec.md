## MODIFIED Requirements

### Requirement: Auto-update geodata
The system SHALL perform background refreshes using persisted settings and actual backend availability. A usable backend found on `PATH` SHALL qualify without a custom binary path, while binaries that fail version probing or are non-executable/non-regular custom paths SHALL be rejected by `resolve_backend_binary`. Service shutdown SHALL finish within a bounded timeout without blocking exit on a long HTTP download.

#### Scenario: Startup refresh when data is missing
- **WHEN** the selected backend is usable and its geodata is missing
- **THEN** the app SHALL attempt background download and indexing without blocking startup

#### Scenario: Scheduled refresh while running
- **WHEN** `auto_update_geodata` is enabled, the interval elapses, and the selected backend is usable on `PATH`
- **THEN** the app SHALL check for updates and rebuild a missing or outdated index

#### Scenario: Broken backend binary does not qualify
- **WHEN** `detect_all()` reports a binary whose version probe failed or a custom path is a directory
- **THEN** `resolve_backend_binary` SHALL return `None`

#### Scenario: Shutdown during active download does not stall exit
- **WHEN** the app exits while a geodata download is in flight
- **THEN** `GeodataRefreshService::shutdown()` SHALL return within its bounded deadline instead of blocking exit for up to 120 seconds per file

### Requirement: Scheduled and manual refreshes update existing sing-box rule-sets
Scheduled background refreshes and manual "Update Now" actions for sing-box SHALL re-download all required `.srs` rule-set files rather than skipping tags that already exist on disk. Configuration changes (`config_rx.changed()`) and startup hydration SHALL fetch only missing tags. Rule-set tag collection SHALL ignore disabled subscriptions and canonicalize every tag with `canonical_rule_set_tag`.

#### Scenario: Manual Update Now refreshes cached rule-sets
- **WHEN** `geosite-google.srs` already exists in `cache_dir/geodata/rule-sets/` and the user clicks "Update Now" (or the scheduled update interval fires)
- **THEN** the refresh pass SHALL fetch the latest `geosite-google.srs` atomically and update the last-refresh timestamp

#### Scenario: Config edit fetches only missing rule-sets
- **WHEN** a routing or DNS edit triggers `config_rx.changed()` while other `.srs` files are already cached
- **THEN** the refresh pass SHALL pass `force_all = false` and download only missing tags

#### Scenario: Disabled subscription tags skipped during collection
- **WHEN** a disabled subscription carries `use_imported_profile = true` with GeoIP/GeoSite rules
- **THEN** `singbox_rule_set_tags` SHALL omit that subscription's tags
