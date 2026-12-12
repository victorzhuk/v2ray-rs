# Spec Delta

## ADDED Requirements

### Requirement: Outbound TCP keepalive preference control
The Network preferences page SHALL expose a `TCP keepalive idle (seconds)` spin control (`0` to `600`, step `5`) active across all backends. Its subtitle SHALL explain that `0` disables keepalive and that it keeps idle outbound sockets open across NATs and firewalls.

#### Scenario: Control is sensitive across all backends
- **WHEN** the user opens the Network preferences page with `xray`, `v2ray`, or `sing-box` selected
- **THEN** the `TCP keepalive idle (seconds)` spin row SHALL be sensitive, initialized to `tcp_keepalive_secs`, and its subtitle SHALL state that `0` disables it
