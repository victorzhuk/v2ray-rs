# Proposal

## Why

Generated `xray` configs currently omit `tcpKeepAliveIdle` and `tcpKeepAliveInterval` from `outbounds[*].streamSettings.sockopt` (emitting only `mark` and `domainStrategy` when TUN is enabled, and no `sockopt` at all otherwise). Raising `idle_timeout_secs` only sets local `policy.levels.0.connIdle`, which does not keep NAT/ISP/CGNAT conntrack tables or stateful firewalls from silently dropping VLESS+REALITY flows during 30–180s+ zero-byte pauses (such as LLM reasoning turns), nor does `ws_heartbeat_secs` apply to TCP/REALITY transports.

## What Changes

- Add `tcp_keepalive_secs: u32` to `AppSettings` (persisted in `settings.toml` with serde default `30`, where `0` disables custom TCP keepalive) and include it in `RuntimeConfigSnapshot` so connected-session edits surface as restart-required.
- Emit TCP keepalive socket/dial options on all dialing outbounds (all proxy outbounds including detour nodes, plus `direct`/`freedom`; skipping `blackhole` and `dns` / `block`), regardless of whether TUN is enabled:
  - For `xray` and `v2ray`: set `streamSettings.sockopt.tcpKeepAliveIdle` to `tcp_keepalive_secs` and `streamSettings.sockopt.tcpKeepAliveInterval` to `(tcp_keepalive_secs / 3).clamp(5, 30).min(tcp_keepalive_secs)` (default `30`s idle / `10`s interval) when `tcp_keepalive_secs > 0`, and omit both fields when `0`.
  - For `sing-box`: set `tcp_keep_alive` (`"{idle}s"`) and `tcp_keep_alive_interval` (`"{interval}s"`) when `tcp_keepalive_secs > 0`, and `disable_tcp_keep_alive: true` when `0`, overriding sing-box's 5-minute default so short NAT conntrack timeouts stay covered consistently across backends.
- Add a `TCP keepalive idle (seconds)` spin row on the Network preferences page (range `0..=600`, step `5`, `0` disables) active across all backends.

## Capabilities

### New Capabilities
_None._

### Modified Capabilities
- `config-generator`: Emit outbound TCP keepalive options on all dialing outbounds for `xray`, `v2ray`, and `sing-box` according to `tcp_keepalive_secs` regardless of TUN state.
- `app-persistence`: Persist `tcp_keepalive_secs` in `settings.toml` with backward-compatible default `30` and track it in `RuntimeConfigSnapshot`.
- `network-preferences-ui`: Expose the `TCP keepalive idle (seconds)` control across all backends with applicability notes (`0` disables, L4 probes prevent NAT/ISP conntrack drops).

## Impact

- `crates/core`: `models/settings.rs`, `runtime_snapshot.rs`, `config/v2ray.rs`, `config/xray.rs`, `config/singbox.rs`, `tests/xray_check.rs`, `tests/singbox_check.rs`
- `crates/ui`: `preferences/network.rs`, `app/mod.rs`
- Existing `settings.toml` files without `tcp_keepalive_secs` load with `30`s enabled by default; `ws_heartbeat_secs`, `idle_timeout_secs`, and Real Delay probe configs remain unchanged.
