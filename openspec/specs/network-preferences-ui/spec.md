# network-preferences-ui Specification

## Purpose
Defines how the Network preferences page tells the user which backends honor each connection setting, so a setting that the selected backend ignores is not mistaken for a working one.

## Requirements

### Requirement: Network settings state backend applicability
The Network preferences page SHALL state, on each setting that only some backends honor, which backends apply it. The idle connection timeout SHALL be noted as applying to v2ray and xray only. The WebSocket ping interval SHALL be noted as applying to xray only.

#### Scenario: Idle timeout note
- **WHEN** the user opens the Network page
- **THEN** the idle connection timeout row SHALL state that it applies to v2ray and xray and that sing-box ignores it

#### Scenario: WebSocket ping note
- **WHEN** the user opens the Network page
- **THEN** the WebSocket ping interval row SHALL state that it applies to xray only

### Requirement: Listen address apply, distinct ports, Real Delay preset sync, and thread-safe locale init
The Network preferences page SHALL enable the apply button on the listen-address entry row, reject `socks_port == http_port` with inline validation, initialize the Real Delay URL preset selector to match the loaded URL while clearing `"error"` styling on valid edits, and initialize `LC_MESSAGES` once in `main` before spawning threads without calling MT-unsafe `setlocale` at runtime.

#### Scenario: Listen address row exposes apply action
- **WHEN** the user edits the listen address in Network preferences
- **THEN** the entry SHALL expose Apply and both Enter and Apply SHALL validate and save a valid address exactly once

#### Scenario: Colliding SOCKS and HTTP ports are rejected inline
- **WHEN** the user sets the HTTP proxy port equal to the SOCKS5 proxy port
- **THEN** the page SHALL mark the port row invalid with an inline error and SHALL NOT persist the colliding port

#### Scenario: Invalid address is corrected
- **WHEN** a user submits an invalid address and later corrects it to a valid IPv6 literal
- **THEN** the invalid value SHALL remain unsaved and the corrected value SHALL clear the error and persist on Apply

### Requirement: Outbound TCP keepalive preference control
The Network preferences page SHALL expose a `TCP keepalive idle (seconds)` spin control (normally `0` to `600`, step `5`) active across all backends. Its subtitle SHALL explain that keepalive helps preserve idle connections across NATs and firewalls. Zero retains Xray and v2ray defaults and disables keepalive on sing-box.

#### Scenario: Control is sensitive across all backends
- **WHEN** the user opens the Network preferences page with `xray`, `v2ray`, or `sing-box` selected
- **THEN** the spin row SHALL be sensitive, show the persisted value, and explain zero for each backend

#### Scenario: Longer intervals from settings remain visible
- **WHEN** the saved interval is greater than 600 seconds
- **THEN** the spin row SHALL display that exact value and indicate an error if it exceeds 32767 seconds

#### Scenario: Invalid text or a failed save leaves the previous value
- **WHEN** the user commits empty, fractional or out-of-range text or the latest write fails
- **THEN** the control SHALL restore the previous value without emitting another save and SHALL allow a retry
