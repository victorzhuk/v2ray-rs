## MODIFIED Requirements

### Requirement: Backend-specific probe transport
The system SHALL use the installed backend's native delay-test surface to perform the HTTP probe:
- For `sing-box` it SHALL use the Clash-compatible API (`GET /proxies/{tag}/delay?url=<test_url>&timeout=<ms>`), skip issuing API requests for omitted outbound indices, surface diagnostic text when client creation or all API requests fail, and require the binary to expose `clash_api`.
- For `xray` (and v2ray-core ≥ 5) it SHALL use `burstObservatory` (or `observatory` as a fallback) declared in the probe config and read results from the backend's API.

#### Scenario: sing-box probe round trip
- **WHEN** the installed backend is sing-box with `clash_api` available and a probe session runs against a node tagged `node-3`
- **THEN** the system SHALL issue `GET http://127.0.0.1:<port>/proxies/node-3/delay?url=<configured_url>&timeout=<configured_ms>` and SHALL parse the returned `delay` field (in ms) as the result

#### Scenario: sing-box skips omitted indices and surfaces total API failure
- **WHEN** a sing-box probe batch omits index 0 or fails Clash API client initialization
- **THEN** no request SHALL be sent for `probe-0` and total API failure SHALL produce a non-empty diagnostic

#### Scenario: xray probe round trip
- **WHEN** the installed backend is xray and a probe session runs
- **THEN** the system SHALL declare `burstObservatory` (or `observatory`) referencing the probed outbound tags with `probeUrl` set to the configured URL, wait at least one probe interval plus the configured timeout, then fetch the observation report from the backend's API and map each tag's recorded delay to the corresponding node
