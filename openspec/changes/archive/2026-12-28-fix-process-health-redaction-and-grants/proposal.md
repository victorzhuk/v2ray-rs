# Proposal

## Why

The default HTTPS health probe in `crates/process/src/session/probe.rs` accepts bare `HTTP/1.x 200 Connection established` replies before backends dial upstream, causing dead proxies to report `Healthy` permanently. `StreamRedactor::push()` slices chunks before redacting, leaking split credentials in long backend lines. Relocating `pkexec` grants discard stderr and recovery state on `BrokenPipe`, fail their first retry after rollback, and have mount-escaping and canonicalization gaps, while `ProbeRunner` can deadlock on an undrained `stderr` pipe and helper CLI args allow hyphen-prefixed values to be parsed as `clap` flags.

## What Changes

- Replace bare `CONNECT` `200` acceptance for `https://` health probes with an injectable async `HealthProber` seam on `SessionRequest` (keeping `v2ray-rs-process` HTTP/TLS/gRPC-free), backed by a verified TLS+HTTP proxy probe implementation in `v2ray-rs-subscription` wired from both GPUI and GTK.
- Fix `StreamRedactor::push()` (`crates/process/src/manager/logs.rs`) to append chunk, sanitize the combined buffer first, and hold back only the tail of the redacted buffer on a floor UTF-8 char boundary; stop `read_bounded_line` (`spawn.rs`) from slicing inside multi-byte UTF-8 sequences.
- Fix relocating grant `BrokenPipe` handling, recovery retry `check_prior` mismatch, atomic `$STATE` writes, and `rollback_failed` cleanup gating (`crates/process/src/privilege/grant.rs`).
- Fix `ProbeRunner` (`crates/process/src/probe.rs`) by draining `stderr` continuously into a bounded ring buffer and bounding `TcpStream::connect` by `deadline`.
- Pass `--strategy=`, `--host=`, `--hosts=`, and `--journal=` as single `=`-joined `OsString` arguments in `antidpi.rs`, `tun.rs`, and `manager/lifecycle.rs` so leading-`-` values (including `--help`) cannot be parsed as `clap` flags.
- Fix `GETCAP_FALLBACK` (`/usr/sbin/getcap`, `/sbin/getcap`, `/usr/bin/getcap`), byte-safe `unescape_mount()`, canonical-path `file_caps_supported` checks in `grant()`, and `getgrouplist` enrollment checks in `verify.rs`.
- Harden lifecycle, device waits, PID checks, DNS pinning, and supervisor cancellation: `wait_engine_ready` deadline arm, unconditional `antidpi_log_handles` drain and unverified-exit teardown alignment, `wait_for_device` transient miss retry + early `xray` exit detection, `supervisor.rs` `cmd_rx == None` shutdown and lagged-log counting, normalized DNS pin domains and off-Tokio `getaddrinfo`, `" (deleted)"` exe stripping in orphan cleanup, clamped `wait_exit` poll timeout, owner/mode checks in `PidFile::read_entry`, prerelease `parse_semver_triple`, `run_command` reader abort on cancel, and avoiding premature PID deletion in `ProcessManager::drop`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `connection-health`: require end-to-end TLS and HTTP status verification through the `CONNECT` tunnel for `https://` health probes instead of accepting bare `200 Connection established`.
- `diagnostic-logs`: prevent `StreamRedactor` from splitting secrets across 16 KiB chunk boundaries, count broadcast lag drops, and preserve UTF-8 codepoints in `read_bounded_line`.
- `process-lifecycle`: add `cmd_rx == None` stop fallback, early `xray` exit detection during `wait_for_device`, transient `ifindex` retry, `" (deleted)"` orphan exe matching, clamped `wait_exit`, owner/mode checks in `PidFile::read_entry`, prerelease semver parsing, cancel-safe `run_command` reader abort, and safe `ProcessManager::drop` PID handling.
- `tun-mode`: retain stderr/post-mortem on relocating grant `BrokenPipe`, fix first-retry rollback reconciliation and atomic `$STATE`, fix `GETCAP_FALLBACK`, byte-safe `unescape_mount()`, canonical `nosuid` preflight in `grant()`, `getgrouplist` verification, `=`-joined `--journal=` args, and normalized off-Tokio DNS pin lookups.
- `antidpi-integration`: pass `=`-joined `--strategy=`, `--host=`, and `--hosts=` args, enforce deadline during `wait_engine_ready` drain, drain `antidpi_log_handles` unconditionally, and handle unverified exits when `antidpi_rules_installed` is false.
- `real-delay-latency-test`: continuously drain `ProbeRunner` stderr into a bounded buffer and bound `wait_ready()` TCP connect by deadline.
- `workspace-architecture`: add the `HealthProber` trait/callback seam on `SessionRequest` so `v2ray-rs-process` stays free of HTTP/TLS/gRPC dependencies.

## Impact

Primarily `crates/process/`, with the concrete TLS+HTTP `HealthProber` implementation in `crates/subscription/` and injection wiring in `crates/ui/` (no new Cargo dependencies in any crate).
