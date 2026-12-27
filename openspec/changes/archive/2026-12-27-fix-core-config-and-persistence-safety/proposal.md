# Proposal

## Why

The `v2ray-rs-core` crate emits configurations that crash `sing-box 1.14.11` at startup (`dns.servers[i].client_subnet`, unsupported VLESS `flow`, missing REALITY uTLS `fingerprint`, uppercase `fingerprint`), silently drop mixed `RuleMatch::Port` rules to zero matches, leak/break split-horizon TUN DNS when `dns.enabled` is false or all sing-box DNS servers detour through the proxy, and contain symlink/FIFO/PATH/XDG and validation edge-case gaps across persistence, logging, backend detection, profiles, and geodata.

## What Changes

- Fix `sing-box` config generation: move `client_subnet` to top-level `dns.client_subnet`, encode mixed `RuleMatch::Port` single ports as `p:p` inside `port_range`, restrict VLESS `flow` to `xtls-rprx-vision`, lowercase `tls.utls.fingerprint`, supply default `"chrome"` (or reject) when REALITY omits `fingerprint`, and emit `experimental.cache_file` whenever remote rule-sets OR FakeIP are enabled.
- Fix TUN split-horizon DNS leaks when `dns.enabled == false` (Xray and sing-box) or when all configured sing-box DNS servers carry a proxy detour, routing `tun.exclude_domains` and `tun.exclude_processes` through a direct scope (`dns-direct` / `sys-dns-bootstrap`).
- Align `EffectiveDns`, `DnsServerConfig::resolves_via_proxy_private()`, `dns.servers[].detour` validation, `ProxyNode::tls_verify_disabled()`, `SingboxProbeGenerator` fallback bearer secret, and `via_node` filtering on `RuleAction::Proxy`.
- Harden filesystem/PATH/XDG boundaries: `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` and regular-file/owner check on active rotating log open, `m.is_file()` + absolute-only `PATH` + `Stdio::null()` in `backend.rs`, absolute non-empty `XDG_RUNTIME_DIR`/`XDG_STATE_HOME` checks in `AppPaths::for_profile_with_env`, non-symlink subdirectory-preserving `relocate_legacy_dir`, validated `iface` in `legacy_recovery_pending_error`, and `DirBuilder::mode(0o700)` for config/geodata/index dirs.
- Fix `AppProfile::parse` `"dev"` collision and digit-leading custom profile names, `geodata.rs` `needs_update` wrap / `persist()` / pre-validation / tag deduplication / `--no-default-features` warnings, and model/persistence edge cases (`VlessConfig.encryption`, `validate_address`, `exclude_processes`/`exclude_domains` bounds & controls, `antidpi` control chars, `Subscription::runtime_state_eq`, `slugify` length & `load_custom_presets`, `flock` errno mapping, `LogBuffer::with_capacity(0)`).

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `config-generator`: emit top-level sing-box `dns.client_subnet`, OR-preserving mixed port rules, validated sing-box VLESS `flow`/uTLS/REALITY fields, direct split-horizon DNS when user DNS is off or proxy-only, FakeIP-only `experimental.cache_file`, Proxy-only `via_node` emission, REALITY-aware probe filtering across all backends, and guaranteed `SingboxProbeGenerator` bearer secret.
- `dns-configuration`: enforce explicit `dns.servers[].detour` validation, align `resolves_via_proxy_private` with non-TUN Xray direct detours, and report `sys-dns-bootstrap` in sing-box `EffectiveDns` when `dns.enabled == false && tun.enabled == true`.
- `routing-rules`: clear `via_node` when changing a rule action away from `Proxy`, and skip disabled rules consistently between `validate_runtime_inputs` and `resolve_effective_config`.
- `proxy-node-models`: exclude REALITY from `tls_verify_disabled()`, reject empty `VlessConfig.encryption`, reject `host:port` in `validate_address`, include `id` in `Subscription::runtime_state_eq`, and harden TUN/anti-DPI string bounds and control-character checks.
- `backend-detection`: require regular files in `is_executable`, skip empty/relative `PATH` segments, and bind stdin to `/dev/null` during version probes.
- `runtime-profiles`: reject `"dev"` collision and digit-leading custom profile names, ignore empty/relative `XDG_RUNTIME_DIR`/`XDG_STATE_HOME`, and preserve subdirectories without following symlinks during legacy relocation.
- `app-persistence`: validate legacy `tun_session.json` interface names before formatting operator recovery commands, cap preset slug filenames and tolerate unreadable preset entries, and report non-`EWOULDBLOCK` `flock` errors distinctly.
- `diagnostic-logs`: open active rotating log files with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` and regular-file/owner verification before `chmod 0600`, and fix `LogBuffer::with_capacity(0)`.
- `geodata-management`: fix `needs_update` overflow, pre-validate rule-set paths and transfer ownership via `persist()`, deduplicate canonical tags in `rule_sets_to_fetch`, create dirs with mode `0o700`, and gate `geodata-fetch`-only helpers cleanly.

## Impact

Scoped to `crates/core/` (no new dependencies). Fixes live-verified `sing-box 1.14.11` startup failures and silent routing/DNS bugs, closes symlink/FIFO/PATH/XDG gaps, and removes all 5 `--no-default-features` warnings in `v2ray-rs-core`.
