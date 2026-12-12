# Design

## Context

See `proposal.md` for motivation. Currently:
- `crates/core/src/config/v2ray.rs` emits `"policy": { "levels": { "0": { "connIdle": settings.idle_timeout_secs } } }`, which only governs how long the local `xray`/`v2ray` process waits before closing an idle stream locally.
- `crates/core/src/config/xray.rs` only creates `streamSettings.sockopt` when `settings.tun.enabled` is true (`mark: 255` and `domainStrategy`), leaving `tcpKeepAliveIdle` and `tcpKeepAliveInterval` unset in all generated configs. `ws_heartbeat_secs` only writes `wsSettings.heartbeatPeriod` on WebSocket transports and has no effect on TCP/REALITY (`xtls-rprx-vision`) flows.
- Without `tcpKeepAliveIdle` / `tcpKeepAliveInterval`, Xray-core leaves OS keepalive unset (Linux `tcp_keepalive_time` defaults to 7200s / disabled), so stateful NAT/ISP/CGNAT conntrack tables drop idle flows during 30–180s+ zero-byte pauses (e.g., long LLM reasoning responses).
- `crates/core/src/config/singbox.rs` currently emits no `tcp_keep_alive` dial fields, leaving sing-box 1.13+ at its built-in `5m` / `75s` default—longer than common 60–180s NAT conntrack timeouts.

Note on L4 vs L7 behavior: TCP keepalive sends kernel-level zero-payload ACK probes on the outer TCP socket between the local proxy binary and the proxy server. This keeps NAT/ISP conntrack mappings alive and detects dead half-open sockets early, though it does not reset an application-layer `connIdle` timer on the remote proxy server (which defaults to 300s in Xray-core unless tuned server-side).

## Goals / Non-Goals

**Goals:**
- Emit non-zero TCP keepalive by default (`30`s idle / `10`s probe interval) on all dialing outbounds for `xray`, `v2ray`, and `sing-box`, both with and without TUN.
- Provide a single persisted setting `tcp_keepalive_secs` (default `30`, `0` disables) in `AppSettings`, `RuntimeConfigSnapshot`, and Network preferences UI.
- Preserve existing `xray_check` and `singbox_check` zero-deprecation guarantees.

**Non-Goals:**
- Injecting keepalive into ephemeral Real Delay probe configs (`crates/core/src/config/probe.rs`), which only run short-lived requests.
- Adding a second UI knob for `tcpKeepAliveInterval` (derived cleanly from `tcp_keepalive_secs`).
- Implementing L7 application-layer padding or keepalive inside VLESS+TCP+REALITY (no such upstream knob exists on `network: "tcp"`).

## Decisions

### 1. Single `tcp_keepalive_secs: u32` setting defaulting to `30`
- **Choice:** Add `tcp_keepalive_secs: u32` to `AppSettings` with `#[serde(default = "default_tcp_keepalive_secs")]` returning `30`. Derive `tcpKeepAliveInterval` as `(secs / 3).clamp(5, 30).min(secs)` when `secs > 0` (`30`s idle -> `10`s interval; `10`s -> `5`s; `60`s -> `20`s; `120`s -> `30`s; `1..=4`s -> `secs` so interval never exceeds idle).
- **Why over defaulting to `0` (like `ws_heartbeat_secs`):** NAT/ISP conntrack dropping 30–180s+ idle flows affects default users immediately; existing `settings.toml` files without the key must automatically pick up `30`s rather than silently staying broken. Users who want zero keepalive probes can explicitly set `0`.
- **Why over two separate UI settings:** A single idle-period knob matches `ws_heartbeat_secs` and avoids cluttering Network preferences with kernel retry-interval math (`TCP_KEEPINTVL`), while still setting both `tcpKeepAliveIdle` and `tcpKeepAliveInterval` so Linux does not fall back to the 75s kernel `tcp_keepalive_intvl` default.

### 2. Apply to all dialing outbounds in `v2ray.rs` and `singbox.rs` regardless of TUN
- **Choice:**
  - In `crates/core/src/config/v2ray.rs` (`generate_v2ray_family_config`), run `apply_tcp_keepalive(&mut config, settings.tcp_keepalive_secs)` after `build_outbounds` (and after `harden_tun_outbounds` if TUN is enabled). Skip outbounds where `protocol == "blackhole" || protocol == "dns"`. When `secs > 0`, set `outbound["streamSettings"]["sockopt"]["tcpKeepAliveIdle"]` and `["tcpKeepAliveInterval"]`. When `secs == 0`, do nothing so `sockopt` is not created needlessly.
  - Because `xray.rs` builds on `generate_v2ray_family_config` and mutates `outbound["streamSettings"]["sockopt"]["mark"]` and `["domainStrategy"]` when `tun.enabled`, both TUN and non-TUN `xray` and `v2ray` configs compose cleanly. Note this also covers `freedom` (`direct`), `shadowsocks`, and `via_node` detour outbounds.
  - In `crates/core/src/config/singbox.rs` (`build_outbounds`), apply dial keepalive fields to every proxy outbound and `direct` (skipping `block`): when `secs > 0`, set `"tcp_keep_alive": format!("{secs}s")` and `"tcp_keep_alive_interval": format!("{interval}s")`; when `secs == 0`, set `"disable_tcp_keep_alive": true` (supported since minimum required `sing-box` 1.13.0).
- **Why over patching only `xray.rs`:** `v2ray-core` uses the exact same `sockopt` fields, and `sing-box`'s 5-minute default is still too long for 60–180s NAT conntrack tables. Applying `tcp_keepalive_secs` uniformly makes the Network preference behave identically on every backend.

### 3. Restart snapshot and UI integration
- **Choice:** Add `tcp_keepalive_secs: u32` to `RuntimeConfigSnapshot` (`diverges_from`, `restore_settings`, test fixtures) and capture it in `crates/ui/src/app/mod.rs`. Add `tcp_keepalive_row` (`adw::SpinRow`, `0.0..=600.0`, step `5.0`) in `crates/ui/src/preferences/network.rs` immediately after `ws_heartbeat_row`, kept sensitive for all backends.
- **Why:** Matches `idle_timeout_secs` and `ws_heartbeat_secs` lifecycle so editing keepalive while connected prompts a restart instead of silently diverging from the running backend config.

## Risks / Trade-offs

- **[Risk] Existing unit tests in `v2ray.rs` or `xray.rs` checking `streamSettings` or `sockopt` structure without TUN** -> Mitigation: Existing tests inspect specific keys (`mark`, `domainStrategy`, `wsSettings`, `tlsSettings`) rather than asserting `sockopt.is_none()`, and `xray.rs` tests without TUN check `sockopt.get("domainStrategy").is_none()` / `sockopt["mark"].is_null()`. Still, check all unit tests in `crates/core` and update any strict outbound equality checks if present.
- **[Risk] `sing-box` < 1.13.0 rejects `disable_tcp_keep_alive`** -> Mitigation: `process-lifecycle` already enforces `sing-box >= 1.13.0` as the minimum supported version, and `disable_tcp_keep_alive` is only emitted when `tcp_keepalive_secs == 0`. Validate both `> 0` and `0` cases in `crates/core/tests/singbox_check.rs` and `crates/core/tests/xray_check.rs`.
- **[Risk] Remote proxy server `policy.levels.0.connIdle` is shorter than a silent AI pause** -> Mitigation: Document clearly that L4 TCP keepalive protects NAT/ISP conntrack and dead-socket detection; remote server `connIdle` remains controlled by the server operator (default 300s in Xray-core).
