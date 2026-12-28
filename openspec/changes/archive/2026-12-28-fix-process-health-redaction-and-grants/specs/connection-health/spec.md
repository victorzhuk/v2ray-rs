## MODIFIED Requirements

### Requirement: Running connection is probed through its own inbound
While a connection is `Running` and health checks are enabled (the default), the system SHALL request the configured Real Delay test URL through the session's local HTTP inbound, first 10 seconds after the connection is reported `Running` and then every 30 seconds, each request bounded by the configured Real Delay timeout. A `2xx` or `3xx` response status for an `http://` `GET` probe and a verified TLS handshake plus `2xx` or `3xx` HTTP response inside the `CONNECT` tunnel for an `https://` probe (never bare `HTTP/1.x 200 Connection established` alone) SHALL count as a success; `1xx` interim responses, non-`2xx` `CONNECT` responses, `4xx`/`5xx` responses, connection, TLS, or protocol errors, and timeouts SHALL count as failures. After 3 consecutive failures the session SHALL be unhealthy; the next success SHALL make it healthy. Probing SHALL pause while the backend is being respawned and restart from a healthy state when it is `Running` again. Health SHALL NOT change the process state. When health checks are disabled, no probe SHALL be sent.

#### Scenario: Dead proxy path becomes unhealthy
- **WHEN** a session is `Running` and three consecutive `https://` probes receive `200 Connection established` from the local inbound followed by a closed tunnel, timeout, or TLS certificate error
- **THEN** all three probes SHALL fail and the session SHALL be unhealthy while its process state remains `Running`

#### Scenario: Interim 1xx or redirected CONNECT counts as failure
- **WHEN** a session probe receives `HTTP/1.1 100 Continue` without a final response or receives `HTTP/1.1 302 Found` in reply to an `https://` `CONNECT` request
- **THEN** that probe attempt SHALL count as a failure rather than marking the tunnel healthy

#### Scenario: Recovery
- **WHEN** an unhealthy session's next probe gets a `204` response
- **THEN** the session SHALL be healthy

#### Scenario: Isolated failure
- **WHEN** one probe fails and the next succeeds
- **THEN** the session SHALL stay healthy

#### Scenario: Respawn resets health
- **WHEN** the backend crashes and is respawned while the session is unhealthy
- **THEN** no probe SHALL be sent until the respawned backend is `Running`, and the session SHALL then be healthy until three new consecutive failures

#### Scenario: Checks disabled
- **WHEN** health checks are disabled in preferences
- **THEN** no probe SHALL be sent and the session SHALL never be marked unhealthy
