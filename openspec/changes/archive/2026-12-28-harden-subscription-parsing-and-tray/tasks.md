# Tasks

## 1. Bounded DNS and Non-HoL TCP Ping

- [x] 1.1 Refactor `crates/subscription/src/ping.rs` to hold a bounded DNS concurrency permit until `getaddrinfo` returns (with per-batch hostname dedup) and replace `.buffered()` with indexed `.buffer_unordered()`; verify with concurrency and stalled-DNS unit tests.

## 2. Subscription Fetch, SSRF, and Refresh Hygiene

- [x] 2.1 In `crates/subscription/src/fetch.rs`, classify `e.is_redirect()` as `FetchError::InvalidUrl`, add non-transient `ResponseTooLarge`/`InvalidEncoding`, check `data.len().saturating_add(chunk.len())` before extending, map mid-stream timeouts to `Timeout`, format `PrivateTargetRejected` from `.host`, and add `fec0::/10`, `2001::/32`, `100::/64`, `2001:2::/48`, `192.0.0.0/24` to `ip_is_private_or_local`; verify with unit tests.
- [x] 2.2 Configure `.no_proxy()` on `SubscriptionService`'s production client and share a process-wide default refresh semaphore (`crates/subscription/src/manager.rs`); verify with unit tests.

## 3. Fail-Closed Parsers and JSON Import Hardening

- [x] 3.1 In `crates/subscription/src/parser.rs` and `json_import.rs`, reject unknown `security`/`tls` values across VLESS, VMess, Trojan, and JSON import; preserve `:` in Trojan passwords; filter empty optional strings and default empty `scy` to `"auto"`; parse string/checked `u32` `alterId`; call `ProxyNode::validate()` inside `parse_uri()`; reject SIP002 `?plugin=`; read object-form DNS `port` in `map_dns_config`; and share one whitespace/padding-tolerant base64 decoder; verify with parser unit tests.
- [x] 3.2 In `crates/subscription/src/json_import.rs`, enforce early element/node caps without cloning `routing`/`dns` per element, require config objects before bundle mode, switch `unsupported_rule_match` to an allowlist of supported keys (rejecting non-string `type`), and reject `host_is_private_or_local(domain)` for imported `dns.hosts` keys; verify with unit tests including `[1,2,3]`, `sourceIP`, and `localhost`.

## 4. Observatory API Isolation and Probe Batch Settling

- [x] 4.1 Replace public `impl From<tonic::...>` on `ObservatoryError` (`crates/subscription/src/observatory.rs`) with `pub(crate)` helpers and remove/wire unused `Timeout`; verify `tonic` no longer appears in public signatures.
- [x] 4.2 Pre-mark omitted probe indices as settled in `observatory_delays`, skip Clash API requests for omitted indices in `singbox_delays`, and return diagnostics on total Clash API failure (`crates/subscription/src/real_delay.rs`); verify with mixed-batch unit tests.

## 5. Tray Notifications, Lifecycle, Tooltip, and Icon Fixes

- [x] 5.1 Replace `Notifier`'s 2s suppression + `std::thread::spawn` in `crates/tray/src/notification.rs` with a single dedicated worker thread, bounded queue (cap 8), and D-Bus timeout; escape markup only on `body` (leaving `summary` unescaped); verify with unit tests covering rapid transitions and special characters.
- [x] 5.2 Initialize `AppTray` from `snapshot_rx.borrow_and_update().clone()`, add `Drop` on `TrayHandle`, exit `spawn_listener` when `handle.update` returns `None`, escape HTML in `ToolTip.description` (`crates/tray/src/tray.rs`), and demultiply `resvg` premultiplied RGBA pixels to straight ARGB32 (`crates/tray/src/icons.rs`); verify with unit tests for all 3 embedded SVGs and tooltip escaping.

## 6. Verification

- [x] 6.1 Run `timeout 5m cargo clippy --locked -p v2ray-rs-subscription -p v2ray-rs-tray --all-targets -j 2 -- -D warnings`.
- [x] 6.2 Run `timeout 5m cargo test --locked -p v2ray-rs-subscription -p v2ray-rs-tray -j 2 -- --test-threads=4` and verify all tests pass.

## Workflow follow-up

- Archive the change after implementation, review, and verification pass.
