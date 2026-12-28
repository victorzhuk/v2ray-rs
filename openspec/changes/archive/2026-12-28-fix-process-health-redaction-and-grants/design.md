# Design: Process Health, Redaction, and Grant Fixes

## Context

`crates/process/` intentionally carries no HTTP, TLS, or gRPC crates. All three supported proxy backends respond `HTTP/1.x 200 Connection established` to `CONNECT` before dialing upstream, breaking the raw-socket `https://` health probe. Separately, chunked credential masking, relocating `pkexec` streaming, `ProbeRunner` stderr piping, helper flag encoding, and mount/getcap probes each have concrete verified bugs.

## Goals / Non-Goals

**Goals:**
- Make `https://` health probes prove real upstream TLS+HTTP reachability while preserving zero HTTP/TLS/gRPC dependencies in `v2ray-rs-process`.
- Prevent any secret splitting across 16 KiB backend output chunks.
- Surface real stderr and state on relocating grant `BrokenPipe` and fix interrupted-grant rollback recovery.
- Eliminate `ProbeRunner` stderr deadlocks, hyphen-prefixed helper arg injection, non-ASCII mount escape corruption, and Debian `/usr/sbin/getcap` lookup failures.

**Non-Goals:**
- Adding TLS/HTTP crates (`reqwest`, `rustls`, `hyper`) to `v2ray-rs-process`.
- Modifying privileged helper binaries (`crates/netctl`, `crates/antidpi`, `crates/run`), which are covered in `harden-privileged-helpers-and-journals`.

## Decisions

### 1. `HealthProber` seam keeping `v2ray-rs-process` lean
Define a small async trait or boxed closure (`HealthProber`) on `SessionRequest` in `v2ray-rs-process`. Retain `probe_via_http_proxy` for plain `http://` probes and tests, and refuse bare `CONNECT 200` as proof of `https://` reachability when no TLS-capable `HealthProber` is supplied. Implement the TLS+HTTP proxy prober in `v2ray-rs-subscription` reusing its existing `reqwest` + `rustls` client builder with `Proxy::all(local_http_inbound)`, `.no_proxy()`, redirect refusal, and the configured timeout; pass it from both GPUI and GTK in `crates/ui`.

### 2. Redact-before-hold in `StreamRedactor`
Append the incoming chunk to `self.held`, run `sanitize` on the combined buffer **first** so every complete credential inside the buffer is masked, and only when the chunk reached `MAX_LOG_LINE_BYTES` keep the trailing `hold` bytes of the redacted buffer sliced on a **floor** UTF-8 char boundary. Adjust `read_bounded_line` to back up at most 3 bytes when cutting a raw stream so multi-byte UTF-8 sequences are not split into `U+FFFD`.

### 3. Relocating grant `BrokenPipe`, atomic `$STATE`, and rollback recovery
In `stream_payloads()`, treat `ErrorKind::BrokenPipe` while streaming stdin as a potential early script exit rather than a stream I/O failure: close stdin, wait on the child, join stdout and stderr readers, and return `Ok(Output)` when `!status.success()` so `grant()` reports the actual polkit cancellation/refusal and `confirmed_grant_state`. Inside the elevated script, record whether `recover_interrupted` rolled back a target before running `check_prior`, write `$STATE` to `$txdir/state` and atomically `mv -f` into place, and gate `$STATE` removal in `publish_failed` on an explicit `rollback_failed` flag.

### 4. Continuous bounded `stderr` drain in `ProbeRunner`
On `ProbeRunner::start()`, spawn a background task draining `stderr` into a bounded ring buffer (64 KiB) until EOF, and abort/join it on `stop()`/`Drop`. Wrap `TcpStream::connect` in `wait_ready()` with `tokio::time::timeout_at(deadline, ...)`.

### 5. Single-token `=`-joined helper flags
Switch `antidpi.rs` (`--strategy=`, `--host=`, `--hosts=`), `tun.rs`, and `manager/lifecycle.rs` (`--journal=`) to single `=`-joined `OsString` arguments so hyphen-prefixed values (including `"-hosts.txt"` and `"--help"`) are never parsed by `clap` as flags and preserve non-UTF-8 paths losslessly.

### 6. Privilege probe and lifecycle hardening
- `probes.rs`: probe `["/usr/sbin/getcap", "/sbin/getcap", "/usr/bin/getcap"]` (only when `name == "getcap"`) with executable-file checks; decode `/proc/self/mounts` escapes into `Vec<u8>` (requiring 3 strict octal digits `0..=7`, value `<= 0o377`) before `String::from_utf8_lossy`.
- `grant.rs` & `verify.rs`: call `file_caps_supported` on canonical paths (`validate_mutation_target` output or canonical deepest ancestor for `dest_dir`); use `getgrouplist` in `account_enrolled()` matching `tun.rs::account_membership()`.
- `manager/tun.rs`, `tun.rs`, `manager/lifecycle.rs`, `session/`, `pid.rs`: add `sleep_until(deadline)` to `wait_engine_ready`'s drain `select!`; drain `antidpi_log_handles` unconditionally; check `antidpi_exit_unverified` even when `antidpi_rules_installed == false` and align comments; poll `read_device_ifindex` until deadline while checking `self.child.try_wait()`; stop on `cmd_rx.recv() == None`; count `RecvError::Lagged(n)` into `batcher.dropped`; normalize DNS pin domains ASCII-lowercase without trailing dot and isolate blocking `getaddrinfo` off Tokio's pool; strip `" (deleted)"` in `pid.rs` orphan matching; clamp `wait_exit` poll timeout `.clamp(1, i32::MAX as u128)`; enforce `uid == getuid()` and `mode & 0o077 == 0` in `PidFile::read_entry`; accept prerelease semver on line 1 only; abort `spawn_reader` on `run_command` cancel; avoid deleting the PID file in `ProcessManager::drop` before confirmed exit.

## Risks / Trade-offs

- Switching `https://` health probes to full TLS+HTTP verification adds one TLS handshake per 30s health check (negligible) and will surface previously masked broken proxies immediately (desired).
- Holding `self.held` up to `hold` bytes in `StreamRedactor` increases per-line latency on saturated >=16 KiB single-line output by at most one chunk; lines ending cleanly flush immediately.
- Isolating `getaddrinfo` off Tokio's blocking pool uses detached OS threads matching `HostLookupSlot`, avoiding stalled shutdowns during quit.
