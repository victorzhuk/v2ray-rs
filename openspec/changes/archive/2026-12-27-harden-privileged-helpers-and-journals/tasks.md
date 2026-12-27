# Tasks

## 1. `v2ray-rs-run` Setuid-Root Hardening

- [x] 1.1 In `crates/run/src/main.rs`, set `prctl(PR_SET_DUMPABLE, 0)`, close inherited FDs `>= 3`, and scrub environment via `libc::clearenv()` + allowlist BEFORE `resolve_bypass_user()`, injecting `PATH`/`HOME`/`USER`/`LOGNAME` after lookup; replace `eprintln!` in `die()` with `libc::write(2, ...)` + `libc::_exit(1)`; verify with unit tests covering closed/full stderr and malformed `envp` entries.

## 2. `v2ray-rs-tun-session` PID-Namespace and Pinned I/O

- [x] 2.1 Add `/proc/self/ns/pid` `(dev, ino)` to `Ownership` in `crates/tun-session/src/lib.rs`, reject `pid <= 1` / `pid > i32::MAX` and `ppid <= 1`, confirm `/proc/<pid>/stat` `NotFound` via `kill(pid, 0) == ESRCH` (failing closed on ambiguous errors), and switch `read_with_owner()` to `libc::geteuid()`; verify with unit tests.
- [x] 2.2 Upgrade `tun-session::write()` to pin a verified `0700` parent dir (`O_DIRECTORY | O_NOFOLLOW`, rejecting empty/relative parents) and atomically create+`renameat` through the pinned dirfd; verify with symlink/permissive-dir/relative-path unit tests.

## 3. `v2ray-rs-netctl` Locking, TAP Rejection, Cleanup, and Recovery

- [x] 3.1 Move `mutation_lock` (`crates/netctl/src/ownership.rs`) after CLI validation to a per-euid, per-netns lock under a verified `0700` runtime dir with `fstat` checks (`is_file`, `uid == euid`, `nlink == 1`, `0600`); verify with lock-path-collision and mode/owner rejection tests.
- [x] 3.2 Require `IFF_TUN` (`0x0001`) and reject `IFF_TAP` (`0x0002`) in `validate.rs`, `ownership.rs`, and `net.rs`; reject `/0`, link-local, and IPv4-mapped IPv6 in `parse_tun_address()`; verify with unit tests.
- [x] 3.3 In `crates/netctl/src/ownership.rs`, bind `verify_device()` and treat `ENODEV` on `link().del(index)` as `Ok(())` in `Owner::cleanup()`, verify `InfoKind::Dummy` + empty/matching `IfAlias` before `link().set` in `Owner::reserve()`, persist `device_ifindex` + `Phase::Applying` before marking `IfAlias` in `Owner::attach()`, and compare parsed semantic fields in `verify_inventory()` ignoring volatile flags (`RTNH_F_LINKDOWN`, `RTA_CACHEINFO`); verify with unit tests.
- [x] 3.4 Guard legacy IPv6 flushers in `crates/netctl/src/net.rs` with `host_has_ipv6()`, decouple `recover_singbox()` from `xray_down()` (flushing table 2022 only), and pass `ifindex` + check `is_kernel_tun_link()` in legacy `xray_down()`; verify with unit tests.

## 4. `v2ray-rs-antidpi` QUIC v2, UDP Cap, and State Hardening

- [x] 4.1 Fix `looks_like_quic_initial()` in `crates/antidpi/src/quic.rs` for RFC 9369 §3.2 (`0x10` Initial, rejecting `0x00` Retry) and bound UDP/443 nftables rules in `crates/antidpi/src/nft.rs` with `ct packets 1..=12`; verify with unit tests and rule-expression assertions.
- [x] 4.2 In `crates/antidpi/src/main.rs`, `state.rs`, `nft.rs`, and `censor.rs`, strip one trailing `.` before checking `HOSTLIST_MAX_LINE_BYTES` in `load_hosts()`, tighten `owner_pid_valid` to `2..=i32::MAX`, require `is_absolute()` on `V2RAYRS_ANTIDPI_STATE`, unlink journals via pinned parent `unlinkat`, use `checked_add` in `nft.rs` parsing, and guard `censor.rs` `decode_hex` with `is_ascii()`; verify with unit tests.

## 5. Verification

- [x] 5.1 Run `timeout 5m cargo clippy --locked -p v2ray-rs-run -p v2ray-rs-tun-session -p v2ray-rs-netctl -p v2ray-rs-antidpi --all-targets -j 2 -- -D warnings`.
- [x] 5.2 Run `timeout 5m cargo test --locked -p v2ray-rs-run -p v2ray-rs-tun-session -p v2ray-rs-netctl -p v2ray-rs-antidpi -j 2 -- --test-threads=4` and verify privileged `ip netns` suites (`--features privileged-tests`) pass in CI. (Local unit/integration tests and `--features privileged-tests` compile passed; CI `routing-acceptance` `ip netns` execution pending push/CI.)

## Workflow follow-up

- Archive the change after implementation, review, and verification pass (including CI privileged `ip netns` runs).
