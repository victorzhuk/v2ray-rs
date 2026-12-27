# Design: Core Config and Persistence Safety Fixes

## Context

Live verification against `sing-box 1.14.11` and `v2ray 5.53.0` confirmed four high-severity bugs in `crates/core/src/config/` alongside medium/low gaps in `models/`, `persistence/`, `backend.rs`, `rotating_log.rs`, `profile.rs`, `instance.rs`, `log_buffer.rs`, and `geodata.rs`.

## Goals / Non-Goals

**Goals:**
- Ensure generated `sing-box` configs pass both schema validation (`sing-box check`) and semantic execution (top-level `dns.client_subnet`, OR-semantics for mixed ports, valid `flow` and uTLS/REALITY fields).
- Ensure TUN DNS exclusions never silently route through the proxy when `dns.enabled == false` or when all user DNS servers use a proxy detour.
- Eliminate symlink/FIFO/PATH/XDG/validation mismatches across `core` without breaking valid existing profiles or legacy data migration.
- Clear all `--no-default-features` warnings in `v2ray-rs-core`.

**Non-Goals:**
- Changing persisted config file schemas or adding new Cargo dependencies.
- Changing `v2ray-rs-tun-session` (handled in `harden-privileged-helpers-and-journals`).

## Decisions

### 1. Sing-box DNS, port, outbound, and cache fixes
- `singbox.rs`: emit `dns_config["client_subnet"]` at the top level of `dns` in both `build_dns` and `derived_tun_dns` (never inside `dns.servers[i]`).
- `singbox.rs`: in `build_route_rule` for `RuleMatch::Port`, when `ranges` is non-empty, convert single ports `p` to `"{p}:{p}"` and emit only `port_range` so single ports and ranges retain OR semantics.
- `singbox.rs`: only emit `flow` when it equals `"xtls-rprx-vision"`; lowercase `tls.utls.fingerprint`; for REALITY with `fingerprint: None`, emit `"chrome"` (or return `ConfigError` consistently between `build_singbox_outbound` and `SingboxProbeGenerator` so probes never poison an entire batch).
- `writer.rs`: enable `experimental.cache_file` whenever `has_remote_ruleset || settings.dns.fakeip.enabled`.
- `probe.rs`: generate a random bearer secret inside `SingboxProbeGenerator::build_config` whenever `api_secret` is `None` or empty.

### 2. Direct split-horizon DNS when user DNS is off or proxy-only
- Xray (`v2ray.rs`): call `attach_exclude_domains` on the TUN path even when `dns.enabled == false` using a direct `dns-direct` scope.
- Sing-box (`singbox.rs`): in `derived_tun_dns`, emit `sys-dns-bootstrap` rules for `tun.exclude_domains` and `tun.exclude_processes`; in `build_dns`, when no user server has `detour == None | Some("direct")`, target `tun_exclusion_rules` at `sys-dns-bootstrap` rather than `servers.first()`.
- `effective_dns.rs`: include `sys-dns-bootstrap` in `singbox_dns` when `dns.enabled == false && tun.enabled == true` so Effective DNS matches `derived_tun_dns`.

### 3. Shared model, validation, and profile invariants
- `models/dns.rs`: reject unknown `dns.servers[].detour` values (allow only `None`, `Some("direct")`, `Some("proxy")`), fixing the `dns-configuration` spec gap; change Xray branch of `resolves_via_proxy_private` to `!self.detours_direct()`.
- `models/proxy.rs`: define `tls_verify_disabled()` as `self.tls().is_some_and(|tls| !tls.reality && !tls.verify)`; reuse in `xray.rs` and enforce `!tls_verify_disabled()` across `V2rayProbeGenerator`, `XrayProbeGenerator`, and `SingboxProbeGenerator`. Reject `VlessConfig.encryption = Some("")` and `host:port` in `validate_address`.
- `models/routing.rs`, `resolve.rs`, `config/v2ray.rs`: clear `rule.via_node` when `edit_rule` sets action != `Proxy`, and filter `r.enabled && r.action == RuleAction::Proxy` in `resolve_via_nodes` and `via_outbound_tags`. Align `validate_runtime_inputs` and `resolve_effective_config` regarding disabled legacy rules.
- `profile.rs`: reserve `"production"`, `"development"`, `"dev"`, `"test"` in `validate_custom_name` (preventing `Custom("dev")` colliding with `Development`) and require leading ASCII lowercase letter (`a-z`) for valid D-Bus/GLib bus names.
- `models/tun.rs`, `models/antidpi.rs`, `models/subscription.rs`: bound `exclude_processes`/`exclude_domains`, reject control chars and whitespace-only entries in `exclude_processes` and NUL/control chars in `antidpi.strategies`/`hostlist_path`, and include `self.id == other.id` in `Subscription::runtime_state_eq`.

### 4. Filesystem, PATH, XDG, and geodata hardening
- `rotating_log.rs`: open active log with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC`, verify `is_file()` and owner UID before `set_permissions(0o600)`.
- `backend.rs`: require `m.is_file()` in `is_executable`, ignore empty/non-absolute `PATH` entries in `find_in_path`, set `.stdin(Stdio::null())` in `run_with_probe_timeout`.
- `persistence/mod.rs`: filter `XDG_RUNTIME_DIR`/`XDG_STATE_HOME` to non-empty absolute paths; in `relocate_legacy_dir`, use `entry.file_type()` (no symlink following), open/chmod safely, and recurse/preserve subdirectories (e.g. `geodata/rule-sets/`).
- `persistence/tun_session.rs`: validate `recorded.iface` with `validate_tun_interface_name` before interpolating into `legacy_recovery_pending_error`.
- `persistence/presets.rs`, `instance.rs`, `log_buffer.rs`: cap `slugify` length for `NAME_MAX`, skip unreadable/non-UTF-8/directory entries in `load_custom_presets`, map only `EWOULDBLOCK` to `InstanceError::LockHeld`, and return 0 retained lines for `LogBuffer::with_capacity(0)`.
- `writer.rs`, `geodata.rs`, `geodata_index.rs`: create directories with `DirBuilder::new().mode(0o700).recursive(true)` and verify non-symlink leaves. In `geodata.rs`, saturate `interval.as_secs()` to `i64::MAX`, pass owned `Vec<(String, NamedTempFile)>` into `publish_rule_sets`, pre-validate all target paths before `persist()`, deduplicate canonical tags in `rule_sets_to_fetch`, and gate `geodata-fetch`-only helpers.

## Risks / Trade-offs

- Tightening `dns.servers[].detour` validation rejects arbitrary detour strings in manually edited `settings.toml`; preserve loadability for repair (matching `settings.rs` policy for invalid keepalive/anti-DPI) while refusing saves/writes.
- Lowercasing `fingerprint` and supplying default `"chrome"` for REALITY without `fingerprint` changes emitted sing-box JSON only for cases that previously crashed `sing-box 1.14.11`.
- Reserving `"dev"` as a custom profile name rejects `--profile dev` as custom (or maps explicitly to `Development` — keep it rejected/mapped consistently with existing `AppProfile::parse` contract tests).
