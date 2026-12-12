# Spec Delta

## ADDED Requirements

### Requirement: Outbound TCP keepalive
Every dialing outbound (proxy, detour, and direct/freedom; excluding blackhole, block, and dns) SHALL emit TCP keepalive from `tcp_keepalive_secs` regardless of TUN state. When positive, v2ray/xray SHALL set `streamSettings.sockopt.tcpKeepAliveIdle` and `tcpKeepAliveInterval`, and sing-box SHALL set `tcp_keep_alive` and `tcp_keep_alive_interval`. When 0, v2ray/xray SHALL omit both fields and sing-box SHALL set `disable_tcp_keep_alive`.

#### Scenario: xray emits keepalive with TUN disabled
- **WHEN** the backend is `xray`, TUN is disabled, and `tcp_keepalive_secs` is default `30`
- **THEN** every proxy outbound and the `direct` (`freedom`) outbound SHALL set `streamSettings.sockopt.tcpKeepAliveIdle` to `30` and `streamSettings.sockopt.tcpKeepAliveInterval` to `10`, while `block` (`blackhole`) SHALL have no `sockopt`

#### Scenario: xray merges keepalive with TUN sockopt fields
- **WHEN** the backend is `xray`, TUN is enabled, and `tcp_keepalive_secs` is `30`
- **THEN** every dialing outbound's `streamSettings.sockopt` SHALL contain `mark: 255`, `domainStrategy`, `tcpKeepAliveIdle: 30`, and `tcpKeepAliveInterval: 10`, and `dns-out` and `block` SHALL have no `sockopt`

#### Scenario: v2ray emits keepalive on dialing outbounds including Shadowsocks and detour nodes
- **WHEN** the backend is `v2ray`, `tcp_keepalive_secs` is `60`, and the config has a primary outbound, a detour outbound, and `direct`
- **THEN** all three dialing outbounds SHALL set `streamSettings.sockopt.tcpKeepAliveIdle` to `60` and `tcpKeepAliveInterval` to `20`, while `block` SHALL NOT

#### Scenario: Keepalive disabled on v2ray and xray when set to zero
- **WHEN** the backend is `v2ray` or `xray` and `tcp_keepalive_secs` is `0`
- **THEN** no outbound SHALL contain `tcpKeepAliveIdle` or `tcpKeepAliveInterval`

#### Scenario: sing-box emits keepalive durations on dialing outbounds
- **WHEN** the backend is `sing-box` and `tcp_keepalive_secs` is `30`
- **THEN** every proxy outbound and the `direct` outbound SHALL set `"tcp_keep_alive": "30s"` and `"tcp_keep_alive_interval": "10s"` without `disable_tcp_keep_alive`, while `block` SHALL NOT carry dial keepalive fields

#### Scenario: sing-box disables keepalive when set to zero
- **WHEN** the backend is `sing-box` and `tcp_keepalive_secs` is `0`
- **THEN** every dialing outbound SHALL set `"disable_tcp_keep_alive": true` and SHALL omit `tcp_keep_alive` and `tcp_keep_alive_interval`

#### Scenario: Real Delay probe configs remain unaffected
- **WHEN** a Real Delay probe config is generated for `xray`, `v2ray`, or `sing-box`
- **THEN** the probe generator SHALL NOT inject persistent TCP keepalive fields
