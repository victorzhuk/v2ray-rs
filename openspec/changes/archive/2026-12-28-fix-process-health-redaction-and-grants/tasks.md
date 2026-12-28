# Tasks

## 1. End-to-End HTTPS Health Probe Seam

- [x] 1.1 Add an injectable async `HealthProber` trait/callback on `SessionRequest` in `crates/process/src/session/` (rejecting bare `CONNECT 200` as proof of `https://` reachability when no TLS-capable prober is supplied); verify with unit tests in `crates/process/src/session/probe.rs` asserting a proxy returning only `200 Connection established` fails `https://` checks.
- [x] 1.2 Implement the verified TLS+HTTP proxy `HealthProber` in `crates/subscription/` reusing `reqwest` + `rustls` with `Proxy::all`, `.no_proxy()`, redirect refusal, and timeout; wire it from both GPUI (`crates/ui/src/gpui_app/live.rs`) and GTK (`crates/ui/src/connection.rs`); verify with loopback TLS-proxy integration tests covering dead tunnel, TLS error, and HTTP 204 success.

## 2. Credential Redaction and ProbeRunner Pipe Fixes

- [x] 2.1 Fix `StreamRedactor::push()` (`crates/process/src/manager/logs.rs`) to append `chunk` to `self.held`, sanitize the combined buffer first, and retain the trailing `hold` bytes of the redacted buffer on a floor UTF-8 boundary; update `read_bounded_line` (`crates/process/src/spawn.rs`) to back up <= 3 bytes at UTF-8 codepoint boundaries; verify with regression tests placing secrets across `16384 - hold`, `16384`, and multi-byte UTF-8 boundaries.
- [x] 2.2 Spawn a continuous bounded `stderr` drainer (64 KiB ring) in `ProbeRunner::start()` (`crates/process/src/probe.rs`), abort it on `stop()`/`Drop`, and wrap `wait_ready()` `TcpStream::connect` with `timeout_at(deadline, ...)`; verify with a test writing > 64 KiB to `stderr`.

## 3. Privilege Grant, Mount Parsing, and Helper Argument Fixes

- [x] 3.1 In `crates/process/src/privilege/grant.rs`, handle `ErrorKind::BrokenPipe` inside `stream_payloads()` by closing stdin, waiting on the child, joining output readers, and returning `Ok(Output)` when `!status.success()`; reconcile `check_prior` after `recover_interrupted` rolls back a target; write `$STATE` atomically via `$txdir/state` + `mv -f`; gate `$STATE` removal in `publish_failed` on `rollback_failed`; verify with tests using payloads larger than 64 KiB.
- [x] 3.2 In `crates/process/src/privilege/probes.rs`, scope `GETCAP_FALLBACK` to `name == "getcap"` checking `["/usr/sbin/getcap", "/sbin/getcap", "/usr/bin/getcap"]` with executable-file checks, and fix `unescape_mount()` to decode strict 3-digit octal escapes into `Vec<u8>` before UTF-8 conversion; call `file_caps_supported` on canonical paths in `grant.rs`; switch `verify.rs::account_enrolled()` to `getgrouplist`; verify with unit tests including `/mnt/Диск\0401`.
- [x] 3.3 Switch `antidpi.rs` (`--strategy=`, `--host=`, `--hosts=`), `tun.rs`, and `manager/lifecycle.rs` (`--journal=`) to single `=`-joined `OsString` arguments; verify with unit tests passing `"--help"` and `"-hosts.txt"`.

## 4. Lifecycle, Device Wait, PID, and Supervisor Hardening

- [x] 4.1 In `crates/process/src/manager/tun.rs`, add `sleep_until(deadline)` to `wait_engine_ready`'s drain `select!`, drain `antidpi_log_handles` unconditionally on `teardown_antidpi` and `start_antidpi_engine` error, handle `antidpi_exit_unverified` when `antidpi_rules_installed == false`, and align comments; verify with unit tests.
- [x] 4.2 Poll `read_device_ifindex` until deadline in `crates/process/src/tun.rs` and poll `self.child.try_wait()` during `wait_for_device` in `manager/lifecycle.rs`; abort `spawn_reader` on `run_command` cancel (`tun.rs`); stop on `cmd_rx.recv() == None` and count `RecvError::Lagged(n)` into `batcher.dropped` (`session/supervisor.rs`); verify with unit tests.
- [x] 4.3 Normalize DNS pin domains ASCII-lowercase without trailing dot and isolate blocking `getaddrinfo` off Tokio's pool (`session/builders.rs`); strip `" (deleted)"` in `pid.rs` orphan matching, clamp `wait_exit` poll timeout `.clamp(1, i32::MAX as u128)`, enforce `uid == getuid()` and `mode & 0o077 == 0` in `PidFile::read_entry`, accept prerelease semver on line 1 in `manager/mod.rs`, and avoid premature PID file removal in `ProcessManager::drop`; verify with unit tests.

## 5. Verification

- [x] 5.1 Run `timeout 5m cargo clippy --locked -p v2ray-rs-process -p v2ray-rs-subscription --all-targets -j 2 -- -D warnings`.
- [x] 5.2 Run `timeout 5m cargo test --locked -p v2ray-rs-process -j 2 -- --test-threads=4` and verify all tests pass.

## Workflow follow-up

- Archive the change after implementation, review, and verification pass.
