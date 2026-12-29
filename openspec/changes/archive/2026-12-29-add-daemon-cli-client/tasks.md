# Tasks

## 1. Reusable Protocol Client and CLI Crate Setup

- [x] 1.1 Add or finalize the async UDS `DaemonClient` helper in `crates/protocol` (connect, `hello` handshake, typed unary RPCs with timeouts, dual-lane event/log stream subscription) so `v2ray-rsctl` and `v2ray-rs` share one transport layer.
- [x] 1.2 Create `crates/cli` (`v2ray-rs-cli`, binary `v2ray-rsctl`) in root `Cargo.toml` with direct workspace dependencies limited to `v2ray-rs-core` and `v2ray-rs-protocol`. Use `clap`, `serde_json`, `toml`, `libc`, and minimal `tokio` for the CLI. Wire global flags (`--socket`, `--profile`, `--*-dir`, `--json`) to shared socket discovery and deterministic exit codes (`0`, `1`, `2`, `3`, `4`).

## 2. Operational and Headless Management Subcommands

- [x] 2.1 Implement connection and daemon commands: `connect [--node <target>]`, `disconnect`, `status`, `logs [--tail N] [--follow]` (with dropped-line accounting and clean `SIGINT`/`SIGTERM` exit), and `daemon status|stop`.
- [x] 2.2 Implement node and subscription commands: `node list|add|rm|enable|disable|ping|real-delay` (supporting UUID, `sub/name`, or unique name with ambiguity errors) and `sub list|add|refresh|rm`.
- [x] 2.3 Implement operational utility commands: `geodata status|update`, `tun recover [--operator-release]`, `config preview` (redacted JSON), and `settings export|import` (TOML/JSON validated by daemon with baseline conflict checks and optional `--force`).
- [x] 2.4 Implement consistent human-readable table/status formatting and `--json` stdout serialization (NDJSON for `logs --follow`) with all errors routed to stderr.

## 3. Verification

- [x] 3.1 Add headless integration tests in `crates/cli/tests/` executing the compiled `v2ray-rsctl` binary against an isolated `v2ray-rsd` instance: unreachable socket (exit `3`), auth/version error (exit `4`), invalid URI/settings validation (exit `2`), `sub add`/`refresh`, `node list`/`add`/`enable`/`disable`/`rm`, `config preview`, `settings export`/`import`, `--json status`, `logs --follow` cancellation, and `daemon stop`.
- [x] 3.2 Verify `cargo metadata --no-deps` confirms `v2ray-rs-cli` has only these direct normal workspace dependencies — `v2ray-rs-core` and `v2ray-rs-protocol`, and run bounded `cargo test --locked -p v2ray-rs-cli` and `cargo clippy --locked -p v2ray-rs-cli --all-targets -- -D warnings`.
- [x] 3.3 Test ambiguous selectors, active node selection, disconnect, failed probe, geodata and recovery commands, settings conflicts and dropped logs. Assert exit codes, stdout shape, stderr redaction and unchanged state on rejection.
