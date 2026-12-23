## MODIFIED Requirements

### Requirement: xray DNS through the proxy is flagged when failing
For Xray, the system SHALL retain at most the newest 20 timestamps for log lines reporting `app/dns: failed to retrieve response`. It SHALL mark DNS through the proxy as failing when the oldest of those 20 timestamps is within the last 60 seconds. It SHALL clear the mark after 60 seconds without a match. Destination-free tunnel reset and refusal messages SHALL NOT affect health. This mark SHALL NOT make the session unhealthy. Other backends SHALL NOT be classified from their log output.

#### Scenario: Sustained DNS failures
- **WHEN** Xray emits 30 matching DNS failures within one minute
- **THEN** the system SHALL mark DNS as failing and retain only the latest 20 timestamps

#### Scenario: Tunnel noise ignored
- **WHEN** Xray emits destination-free resets or refusals and health probes succeed
- **THEN** the session SHALL stay healthy without a DNS failure mark

#### Scenario: Mark clears
- **WHEN** no matching line arrives for 60 seconds after the mark is set
- **THEN** the mark SHALL clear
