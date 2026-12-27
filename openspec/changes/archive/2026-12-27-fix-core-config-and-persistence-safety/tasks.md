# Tasks

## 1. Sing-box, Xray, and Effective DNS Config Fixes

- [x] 1.1 Move `client_subnet` to top-level `dns.client_subnet` in `build_dns` and `derived_tun_dns` (`crates/core/src/config/singbox.rs`) and add a `client_subnet` case in `crates/core/tests/singbox_check.rs`; verify with `sing-box check`.
- [x] 1.2 In `crates/core/src/config/singbox.rs`, encode single ports as `"{p}:{p}"` inside `port_range` when `RuleMatch::Port` mixes single ports and ranges; verify with unit tests asserting no rule emits both `port` and `port_range`.
- [x] 1.3 In `crates/core/src/config/singbox.rs`, filter VLESS `flow` to `"xtls-rprx-vision"`, lowercase `tls.utls.fingerprint`, and ensure REALITY without `fingerprint` emits uTLS (default `"chrome"`) or returns `ConfigError`; verify with unit tests and `singbox_check`.
- [x] 1.4 Route `tun.exclude_domains` and `tun.exclude_processes` through a direct scope (`dns-direct` / `sys-dns-bootstrap`) when `dns.enabled == false` or all sing-box DNS servers detour through the proxy (`crates/core/src/config/v2ray.rs`, `singbox.rs`, `dns_plan.rs`); update `effective_dns::singbox_dns` to list `sys-dns-bootstrap` on the derived TUN path; verify with unit tests across both backends.
- [x] 1.5 Emit `experimental.cache_file` in `crates/core/src/config/writer.rs` whenever `has_remote_ruleset || settings.dns.fakeip.enabled`, and generate a random bearer secret in `SingboxProbeGenerator` (`crates/core/src/config/probe.rs`) when `api_secret` is `None` or empty; verify with unit tests.

## 2. Model, Validation, Routing, and Profile Fixes

- [x] 2.1 Exclude REALITY from `ProxyNode::tls_verify_disabled()` (`crates/core/src/models/proxy.rs`), reuse it in `xray.rs`, and enforce `!tls_verify_disabled()` in `V2rayProbeGenerator` and `SingboxProbeGenerator` (`config/probe.rs`); verify with probe-generator tests.
- [x] 2.2 Clear `via_node` when `RoutingRuleSet::edit_rule` changes action away from `Proxy` (`models/routing.rs`), and filter `r.enabled && r.action == RuleAction::Proxy` in `resolve_via_nodes` (`resolve.rs`) and `via_outbound_tags` (`config/v2ray.rs`); skip disabled rules in `validate_runtime_inputs` (`config/writer.rs`); verify with unit tests.
- [x] 2.3 Validate `dns.servers[].detour` explicitly (`None` / `"direct"` / `"proxy"`) and fix `resolves_via_proxy_private` on non-TUN Xray (`models/dns.rs`); reject `VlessConfig.encryption = Some("")`, `host:port` in `validate_address`, blank/control-containing `exclude_processes` (plus bound `exclude_processes`/`exclude_domains`), and NUL/control chars in `antidpi.strategies`/`hostlist_path`; add `self.id == other.id` to `Subscription::runtime_state_eq`; verify with model validation tests.
- [x] 2.4 Reserve `"dev"` in `AppProfile::parse` / `validate_custom_name` and require leading ASCII lowercase letter (`crates/core/src/profile.rs`); verify with unit tests.

## 3. Filesystem, PATH, XDG, Logging, and Geodata Hardening

- [x] 3.1 Open active logs with `O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC` and regular-file/owner verification before `0o600` in `crates/core/src/rotating_log.rs`; fix `LogBuffer::with_capacity(0)` in `log_buffer.rs`; verify with symlink/FIFO and zero-capacity unit tests.
- [x] 3.2 Require `m.is_file()` in `is_executable`, ignore empty/non-absolute `PATH` entries in `find_in_path`, and set `.stdin(Stdio::null())` in `run_with_probe_timeout` (`crates/core/src/backend.rs`); verify with unit tests.
- [x] 3.3 Filter `XDG_RUNTIME_DIR`/`XDG_STATE_HOME` to non-empty absolute paths in `AppPaths::for_profile_with_env`, avoid symlink following and preserve subdirectories in `relocate_legacy_dir` (`persistence/mod.rs`), validate `iface` in `legacy_recovery_pending_error` (`persistence/tun_session.rs`), cap `slugify` length and skip unreadable entries in `load_custom_presets` (`persistence/presets.rs`), and map only `EWOULDBLOCK` to `InstanceError::LockHeld` (`instance.rs`); verify with unit tests.
- [x] 3.4 Use `DirBuilder::new().mode(0o700).recursive(true)` in `writer.rs`, `geodata.rs`, and `geodata_index.rs`; fix `needs_update` `u64 -> i64` saturation, pass owned `Vec` to `publish_rule_sets` with pre-validated target paths and `persist()`, deduplicate canonical tags in `rule_sets_to_fetch`, and gate `geodata-fetch`-only helpers to eliminate all `--no-default-features` warnings (`crates/core/src/geodata.rs`); verify with unit tests.

## 4. Verification

- [x] 4.1 Run `timeout 5m cargo clippy --locked -p v2ray-rs-core --all-targets -j 2 -- -D warnings`.
- [x] 4.2 Run `timeout 5m cargo clippy --locked -p v2ray-rs-core --no-default-features --lib -j 2 -- -D warnings` and confirm zero warnings.
- [x] 4.3 Run `timeout 5m cargo test --locked -p v2ray-rs-core -j 2 -- --test-threads=4` and verify all tests pass (including `singbox_check` and `xray_check` when installed).

## Workflow follow-up

- Archive the change after implementation, review, and verification pass.
