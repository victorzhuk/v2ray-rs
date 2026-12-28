## Purpose

Download, update, and index backend-specific GeoIP/GeoSite data in the profile cache, and expose metadata in Preferences.

## Requirements

### Requirement: Download GeoIP and GeoSite databases
The system SHALL download GeoIP and GeoSite data from upstream sources (v2fly GitHub releases for v2ray/xray; the `rule-set` branches of SagerNet/sing-geoip and SagerNet/sing-geosite for sing-box).

#### Scenario: Initial download
- **WHEN** the app launches and no geodata files exist locally
- **THEN** the system SHALL download the appropriate geodata files for the selected backend

#### Scenario: Download failure
- **WHEN** the geodata download fails due to network error
- **THEN** the system SHALL report the error and allow the app to function without geodata (for sing-box, affected tags fall back to remote rule-sets in the generated config)

#### Scenario: New tag referenced by routing rules
- **WHEN** a routing rule referencing a GeoIP/GeoSite tag with no cached `.srs` is added and sing-box is the selected backend
- **THEN** the next refresh pass (startup, scheduled, or manual) SHALL fetch the missing tag's `.srs` file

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

### Requirement: Backend-specific geodata format
V2Fly and Xray SHALL use `geoip.dat` and `geosite.dat`. sing-box SHALL use per-tag `.srs` files in `cache_dir/geodata/rule-sets/` and remove legacy `.db` caches on refresh. Refresh SHALL stage all requested files and validate their format and nonempty contents (pre-validating all destination paths before publishing owned temp files via `persist()`). It SHALL publish the set together before committing matching metadata and index. Any refresh or index failure SHALL preserve the previous usable set and visible metadata. `needs_update` SHALL saturate large intervals safely, `rule_sets_to_fetch` SHALL deduplicate canonical tags, and geodata/index/config directories SHALL be created with mode `0700`.

#### Scenario: v2ray/xray geodata
- **WHEN** refresh runs for V2Fly or Xray
- **THEN** it SHALL validate and publish the `.dat` pair

#### Scenario: sing-box geodata
- **WHEN** refresh runs for sing-box
- **THEN** it SHALL validate and publish the required per-tag `.srs` set

#### Scenario: Duplicate mixed-case tags fetch once
- **WHEN** `rule_sets_to_fetch` receives `["geosite-Google", "geosite-google"]`
- **THEN** it SHALL return one canonical tag entry

#### Scenario: Stale .db files removed
- **WHEN** sing-box refresh finds legacy `geoip.db` or `geosite.db` cache files
- **THEN** it SHALL remove them

#### Scenario: One required file is empty or invalid
- **WHEN** a staged download fails format validation or a target tag is invalid
- **THEN** none of the requested set SHALL replace the active files
- **AND** the previous index and refresh metadata SHALL remain available

#### Scenario: Complete staged set
- **WHEN** every requested file validates
- **THEN** refresh SHALL publish the set together before publishing its metadata and index

### Requirement: GeoData UI Management
The system SHALL provide a Preferences UI for manual geodata refresh that shows last successful refresh time and indexed tag counts for the current backend.

#### Scenario: Manual refresh success
- **WHEN** the user clicks "Update Now" in the GeoData preferences section
- **THEN** the system downloads geodata for the current backend, rebuilds the autocomplete index, and updates the displayed refresh time and tag counts

#### Scenario: Manual refresh failure preserves previous index
- **WHEN** manual refresh or reindex fails
- **THEN** the previous index and displayed metadata remain available and the app reports the failure

### Requirement: Geodata files live in the cache directory
The system SHALL place downloaded geodata files and the geodata index under the active profile's `cache_dir`, so that geodata can be regenerated by deleting the cache without touching user-authored data.

#### Scenario: Geodata downloads land in cache_dir
- **WHEN** the system downloads `geoip.dat`/`geosite.dat` (or `.db` files for sing-box)
- **THEN** the files SHALL be written under `cache_dir/geodata/` and SHALL NOT appear under `data_dir`

#### Scenario: Geodata index lives in cache_dir
- **WHEN** the geodata index is rebuilt
- **THEN** the index SHALL be written under `cache_dir/geodata-index/`

#### Scenario: Geodata is profile-isolated
- **WHEN** the same user runs the binary first with `--profile production` and then with `--profile development`
- **THEN** each profile SHALL maintain its own copy of the geodata files and index

### Requirement: v2ray and xray connects require referenced geodata
When the selected backend is v2ray or xray and the enabled routing rules, an enabled subscription's active imported-profile rules, or the DNS rules used for the connection reference a GeoIP or GeoSite tag, the system SHALL check before starting the connection that `geoip.dat` and `geosite.dat` exist in the profile's geodata directory. Disabled subscriptions SHALL NOT participate in this preflight check even when `use_imported_profile` is `true`. When either file is missing, Connect SHALL fail without spawning a backend, and the user SHALL see an error stating that the rules need geodata that has not been downloaded, with an action that starts the geodata download for the current backend. sing-box connects SHALL NOT be blocked by missing rule-set files, which fall back to remote rule-sets.

#### Scenario: Missing geodata blocks an xray connect
- **WHEN** the backend is xray, an enabled rule matches GeoSite `google`, and `geosite.dat` does not exist
- **THEN** Connect SHALL fail without spawning a backend and the error SHALL offer a "Download geodata" action

#### Scenario: Disabled subscription with imported profile does not block connect
- **WHEN** the backend is xray, no enabled rule or enabled subscription references GeoIP or GeoSite, a disabled subscription has `use_imported_profile = true` with GeoIP/GeoSite rules, and no geodata files exist
- **THEN** Connect SHALL proceed without requiring geodata

#### Scenario: Download action fetches geodata
- **WHEN** the user invokes "Download geodata" from that error
- **THEN** the system SHALL download the geodata files for the current backend and report success or failure

#### Scenario: Rules without geo references
- **WHEN** the backend is xray, no rule references GeoIP or GeoSite, and no geodata files exist
- **THEN** Connect SHALL proceed

#### Scenario: sing-box is not gated
- **WHEN** the backend is sing-box and a referenced rule-set file is not cached
- **THEN** Connect SHALL proceed

### Requirement: Rule-set tags are validated before path or URL construction
The system SHALL validate every GeoIP and GeoSite rule-set tag against `[a-z0-9][a-z0-9_-]*` after canonical lowercasing before constructing local `.srs` cache paths or remote download URLs, rejecting empty tags, path separators, parent-directory segments, and non-ASCII characters.

#### Scenario: Traversal tag rejected before file lookup or download
- **WHEN** a rule-set lookup or download receives a tag containing `../`, `/`, `\`, or whitespace
- **THEN** the operation SHALL return a validation error without touching the filesystem or issuing an HTTP request

#### Scenario: Standard GeoIP and GeoSite tags pass validation
- **WHEN** a rule-set lookup or download receives `geoip-ru` or `geosite-category-ads-all`
- **THEN** validation SHALL succeed and resolve under `cache_dir/geodata/rule-sets/`

### Requirement: sing-box rule-set collection includes active DNS GeoSite tags
For sing-box, the set of required rule-set tags SHALL include lowercased `geosite-<category>` tags from active custom DNS rules (when `use_custom_rules` is `true`) or auto-derived DNS rules (when `use_custom_rules` is `false`) whenever DNS is enabled, alongside routing rule tags.

#### Scenario: Custom DNS GeoSite tag is prefetched on refresh
- **WHEN** sing-box is selected, DNS is enabled with custom rule `GeoSite("openai") -> "remote"`, and a geodata refresh runs
- **THEN** `geosite-openai.srs` SHALL be included in the downloaded rule-set tags even if no routing rule references `openai`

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

### Requirement: GeodataIndexManager persists index in cache_dir
`GeodataIndexManager` SHALL read and write `geodata_index.json` under `paths.geodata_index_dir()` (`cache_dir/geodata-index/`) rather than `data_dir`, migrating or ignoring stale `data_dir/geodata_index.json` copies cleanly.

#### Scenario: Index rebuild writes only under cache_dir
- **WHEN** `GeodataIndexManager` saves a rebuilt geodata autocomplete index
- **THEN** `geodata_index.json` SHALL be written under `cache_dir/geodata-index/` and no file SHALL be written under `data_dir`

### Requirement: Geodata HTTP redirects enforce public HTTPS upstream hosts
Geodata downloads SHALL follow HTTP redirects only over `https://` within the redirect hop limit, and SHALL reject redirects targeting private, loopback, link-local, CGNAT, benchmarking, unique-local, or `localhost` destinations or hostnames outside the GitHub distribution domains (`github.com` and `*.githubusercontent.com`).

#### Scenario: Geodata redirect to non-GitHub or private host is refused
- **WHEN** a geodata download receives an HTTP redirect to `https://127.0.0.1/geoip.dat`, `https://100.64.0.10/geoip.dat`, or `https://evil.example.com/geoip.dat`
- **THEN** the downloader SHALL refuse the redirect and fail the refresh without writing to the geodata cache

#### Scenario: GitHub release redirect to objects.githubusercontent.com succeeds
- **WHEN** a geodata download from `https://github.com/.../releases/latest/download/geoip.dat` redirects over HTTPS to `https://objects.githubusercontent.com/...`
- **THEN** the downloader SHALL follow the redirect and persist the verified response within the size cap
