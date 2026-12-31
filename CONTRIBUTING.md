# Contributing to v2ray-rs

Thank you for your interest in contributing to `v2ray-rs`. This document describes how to build, verify, and contribute to the project.

---

## Code of Conduct

- Be respectful and inclusive.
- Assume good intentions and focus on constructive feedback.
- Welcome newcomers and document technical decisions clearly.

---

## Getting Started

### Prerequisites and Compiler Floor

All tooling floors are kept aligned across `Cargo.toml`, `rust-toolchain.toml`, CI workflows, Arch Linux packaging, `README.md`, and `docs/RELEASE.md`:

- **Rust `1.100` or newer**: `Cargo.toml` sets `edition = "2024"` and `rust-version = "1.100"`, with release profile `lto = "thin"`, `codegen-units = 1`, and `strip = "debuginfo"`. `rust-toolchain.toml` pins `channel = "1.100.1"` with `clippy` and `rustfmt`. CI (`.github/workflows/ci.yml` and `.github/workflows/release.yml`, including the Arch package job) pins `1.100.1`, while `pkg/archlinux/PKGBUILD` honors `RUSTUP_TOOLCHAIN` (defaulting to `stable` for local `makepkg`).
- **Protocol Buffers compiler**: `protobuf-compiler` (Debian/Ubuntu) or `protobuf` (Arch Linux) providing `protoc`.
- **GPUI development libraries**: `pkgconf` and development headers for `xcb`, `xkbcommon`, `xkbcommon-x11`, and `fontconfig`.
- **Optional GTK4 build libraries**: `gtk4` and `libadwaita` development files are required only when building or testing with `--features gtk-ui,geodata-fetch` or `--all-features`.
- **Distribution packaging tools**: `gettext` (`msgfmt` and `msgunfmt`) and the `x86_64-unknown-linux-musl` Rust target (`rustup target add x86_64-unknown-linux-musl`) are required for `make dist`. `dpkg-deb` is required for `make deb` (`scripts/build-deb.sh`).
- **Git** and a Linux desktop environment (X11 or Wayland) for running the GUI.

### First-time Setup

```bash
# Fork and clone your fork
git clone https://github.com/YOUR_USERNAME/v2ray-rs.git
cd v2ray-rs

# Add upstream remote
git remote add upstream https://github.com/victorzhuk/v2ray-rs.git

# Install development dependencies
# Ubuntu/Debian (default GPUI build)
sudo apt install build-essential pkgconf libxcb1-dev libxkbcommon-dev \
  libxkbcommon-x11-dev libfontconfig1-dev protobuf-compiler

# Arch Linux (default GPUI build)
sudo pacman -S base-devel pkgconf libxcb libxkbcommon libxkbcommon-x11 fontconfig protobuf

# Build the workspace (default features: gpui-ui, geodata-fetch)
cargo build

# Run the default GPUI client (requires Wayland or X11 display)
cargo run -p v2ray-rs-ui

# Run the GPUI shell with fixture data
cargo run -p v2ray-rs-ui --example gpui_shell

# Run workspace tests with explicit deadline and thread cap
timeout 5m cargo test --workspace --all-targets -- --test-threads=4
```

The default features are `gpui-ui` and `geodata-fetch`. Use `--no-default-features` for a headless build. To run or test the optional GTK4/Relm4 frontend, install the GTK4 and libadwaita development packages and run:

```bash
cargo build --locked --release -p v2ray-rs-ui --no-default-features --features gtk-ui,geodata-fetch
cargo run -p v2ray-rs-ui --no-default-features --features gtk-ui,geodata-fetch
timeout 10m cargo test -j 2 -p v2ray-rs-ui --no-default-features \
  --features gtk-ui,geodata-fetch -- --test-threads=2
```

### Development Environment

```bash
# Install useful optional developer tools
cargo install cargo-watch cargo-edit cargo-nextest

# Watch mode for rebuilds and tests
cargo watch -x check -x test

# Faster test runner
cargo nextest run
```

### Local Development Profiles

By default, debug builds use the `development` profile (`v2ray-rs-dev`), storing data under `~/.config/v2ray-rs-dev/`, `~/.local/share/v2ray-rs-dev/`, `~/.cache/v2ray-rs-dev/`, `$XDG_RUNTIME_DIR/v2ray-rs-dev/`, and `~/.local/state/v2ray-rs-dev/` so they never collide with a production install. Runtime logs are written under the state directory's `logs/` folder.

```bash
# Run with development profile (default for debug builds)
cargo run -p v2ray-rs-ui

# Run with a throwaway test profile
cargo run -p v2ray-rs-ui -- --profile test

# Reset a non-production profile to clean state
cargo run -p v2ray-rs-ui -- --profile development --reset-instance

# Override individual XDG directories for isolated testing
cargo run -p v2ray-rs-ui -- \
  --data-dir /tmp/v2ray-test/data \
  --cache-dir /tmp/v2ray-test/cache \
  --runtime-dir /tmp/v2ray-test/runtime
```

Integration tests construct isolated paths under temporary directories with `AppPaths::for_profile_in(AppProfile::Test, tmp.path())`. No feature flags are needed - the constructor is always available. The legacy `V2RAY_RS_DEV=1` environment variable still selects the development profile but is deprecated; prefer `--profile development` or `V2RAY_RS_PROFILE=development`.

---

## Workspace Architecture and Runtime Boundaries

### The Twelve Workspace Crates

The workspace contains twelve crates under `crates/*`:

| Crate | Package name | Role | Direct workspace Cargo dependencies |
| --- | --- | --- | --- |
| `crates/core` | `v2ray-rs-core` | Domain models, effective DNS config and host-override rendering, config generation, XDG atomic persistence (`AppPaths`, `subscription_blobs/`, TUN session journal) | `tun-session` |
| `crates/subscription` | `v2ray-rs-subscription` | Subscription fetching, protocol parsing, sing-box/Xray JSON import, Real Delay probe support | `core`, `process` |
| `crates/process` | `v2ray-rs-process` | Backend process lifecycle, PID file management, route/Anti-DPI orchestration, pre-launch TUN DNS pinning, and session supervision | `core` |
| `crates/netctl` | `v2ray-rs-netctl` | Privileged route helper binary (`CAP_NET_ADMIN`) for TUN address, split routes, and policy rules | `tun-session` (`core` is dev-only) |
| `crates/run` | `v2ray-rs-run` | Minimal setuid-root wrapper (`libc` only) that drops privileges to `v2ray-rs-bypass` for xray TUN bypass commands | None |
| `crates/tun-session` | `v2ray-rs-tun-session` | Shared TUN ownership journal and fail-closed recovery state machine | None (leaf crate) |
| `crates/tray` | `v2ray-rs-tray` | StatusNotifierItem desktop tray integration | `core` |
| `crates/ui` | `v2ray-rs-ui` | Desktop client (`v2ray-rs` when packaged), with a shared controller, default GPUI frontend, and optional GTK frontend | `core`, `protocol`, `tray` |
| `crates/antidpi` | `v2ray-rs-antidpi` | NFQUEUE DPI-circumvention library and `v2ray-rs-antidpi` helper binary | `tun-session` |
| `crates/protocol` | `v2ray-rs-protocol` | Daemon wire types and client transport | `core` |
| `crates/daemon` | `v2ray-rs-daemon` | `v2ray-rsd`, the workspace and backend session owner | `core`, `process`, `subscription`, `protocol` |
| `crates/cli` | `v2ray-rs-cli` | `v2ray-rsctl`, the command-line daemon client | `core`, `protocol` |

**Direct Cargo dependencies vs external executables**:

The desktop and CLI talk to `v2ray-rsd` over a Unix socket rather than linking to the daemon crate. The privileged helpers (`v2ray-rs-antidpi`, `v2ray-rs-netctl`, and `v2ray-rs-run`) and proxy backends (`v2ray`, `xray`, and `sing-box`) also run as separate executables.

### Key Runtime Boundaries

- **Desktop and daemon:** GPUI and GTK share the desktop controller. The daemon owns `WorkspaceStore`, session orchestration, and persisted settings, subscriptions, routing rules, and custom nodes. The desktop and CLI use the protocol crate to access that state.
- **Process supervision and pre-launch TUN DNS pinning**: `crates/process/src/session/` (`supervisor.rs`, `builders.rs`, `health.rs`, `probe.rs`, `cleanup.rs`, `backend_warning.rs`) supervises running proxy backends, delegates `https://` health probes to `v2ray-rs-subscription::HttpHealthProber` (`health_probe.rs`), delivers control events reliably while bounding log channels (dropping excess lines rather than growing memory without bound), tracks health and DNS failure windows for optional failover, and enforces fail-closed cleanup (`CleanupPending`, `CleanupRecoveryRequired`, and `EngineDegraded`) for TUN and Anti-DPI helpers. The same session layer owns pre-launch TUN hostname DNS pinning (`pins_enabled`, `resolve_pins`, `pin_hosts_for`, `pin_hosts`, `apply_pins`, `unpinned_host`, `probe_pins`): it runs **only** when `settings.tun.enabled && settings.backend.backend_type != BackendType::V2ray` (TUN mode with `xray` or `sing-box`, never proxy-only mode and never `v2ray`), resolves node hostnames via OS lookup, writes `HostOverride` entries into `effective_settings.dns.hosts`, and gates xray TUN `capture_dns`.
- **Effective DNS and host-override rendering**: `crates/core/src/resolve.rs` does not perform DNS pinning (`resolve_via_nodes`, `ConnectionCandidate`, `LatencySnapshot`, `ConnectionPlanner`); `crates/core/src/config/` consumes `settings.dns.hosts` (`HostOverride`), `EffectiveDns`, and `effective_dns_strategy` (enforcing IPv4-only when TUN has no IPv6 tunnel address, protecting reserved server tags `hosts`, `fakeip`, `sys-dns-bootstrap`, `tun-dns-fallback`, and normalizing sing-box domain suffixes via `normalize_domain_suffix`) when emitting generated backend configs for `v2ray`, `xray`, and `sing-box`.
- **Subscription config bundles (`subscription_blobs/`):** `AppPaths::subscription_blobs_dir()` resolves to `<data-dir>/subscriptions/` for persisted JSON config bundles. User-added local `File` sources outside that directory are not managed bundle files.
- **Release assets:** `make dist` stages `v2ray-rs`, `v2ray-rsd`, `v2ray-rsctl`, the static helpers, desktop assets, catalogs, the license, and all five templates under `share/v2ray-rs/services/`. `make deb` (`scripts/build-deb.sh`) repacks that tarball with `pkg/debian/` into `v2ray-rs-amd64.deb` and `v2ray-rs-amd64.deb.sha256` (`[package.metadata.deb]` is removed from `crates/ui/Cargo.toml`). The tarball installer requires the daemon, CLI, and templates for releases after the stable `0.23.1` baseline. Both Arch recipes ship the two systemd units and the `sysusers.d` and `tmpfiles.d` fragments. Debian also ships conffile `/etc/init.d/v2ray-rsd`. The AppImage bundles the desktop, daemon, and CLI but omits `v2ray-rs-run`. Its installer does not install host services.
- **Service assets:** Edit the canonical templates in `pkg/services/`. Do not add `NoNewPrivileges` or a directive that implies it to either systemd unit. This would block the privileged helper paths that rely on file capabilities or setuid. Run `sudo systemd-tmpfiles --create` (required on Debian/Ubuntu because `postinst` leaves FHS workspace directories uncreated) and `v2ray-rsd import-user-data` before enabling a new system service when moving an existing user workspace. See the [release runbook](docs/RELEASE.md#service-opt-in-upgrades-and-rollback) for explicit systemd and SysV opt-in.

Use the per-crate targets and static service checks for changes in this area:

```bash
make build-protocol build-daemon build-cli
make test-protocol test-daemon test-cli
make test-services
```

Run systemd lifecycle smoke only in a clean, disposable VM running systemd. Run `V2RAY_RS_SYSV_SMOKE=1 make test-sysv-init` only as an unprivileged user in a disposable Debian container with `start-stop-daemon`, built debug binaries, and an empty `/run/v2ray-rs` owned by that user. See [local verification](docs/RELEASE.md#local-build-and-verification-commands) for package binaries and the default socket parent setup.

---

## Development Workflow

### 1. Check for Existing Issues

Search [GitHub Issues](https://github.com/victorzhuk/v2ray-rs/issues) to avoid duplicate work.

### 2. Create a Branch

```bash
git checkout master
git pull upstream master
git checkout -b feature/description-or-issue-number
```

Branch naming conventions:

- `feature/` - New features
- `fix/` - Bug fixes
- `refactor/` - Code refactoring
- `docs/` - Documentation updates
- `test/` - Test additions or improvements

### 3. Build, Test, and Verify Changes

All test runs carry explicit timeouts and worker limits so developer workstations and CI runners stay bounded:

```bash
make build          # release build (target/release/v2ray-rs-ui)
make build-dev      # debug build
make check          # cargo check --workspace
make check-all      # cargo check --workspace --all-targets
make fmt            # cargo fmt -- --check
make fmt-fix        # cargo fmt
make clippy         # locked clippy -- -D warnings across all feature combinations
make lint           # fmt + clippy
make test           # timeout 5m cargo test --workspace --all-targets -- --test-threads=4
```

Per-crate bounded tests and release harnesses:

```bash
make test-core
make test-ui
make test-tray
make test-process
make test-subscription
make test-netctl
make test-run
make test-tun-session
make test-antidpi
make test-installers     # scripts/test-installers.sh, test-arch-hook.sh, test-arch-hook-namespace.sh, test-deb-hooks.sh, test-deb-hook-namespace.sh
make test-qualification  # scripts/test-qualification.sh (negative-fixture self-test of check-qualification.py)
```

To run the bounded workspace suite directly:

```bash
timeout 5m cargo test --workspace --all-targets -- --test-threads=4
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo fmt --all
```

**Verification boundaries**:

- Do not run destructive network-namespace (`netns`) or setuid hook tests directly on a developer host unless inside an isolated disposable environment. CI runs isolated routing acceptance (`singbox_routing`, `v2ray-rs-antidpi` privileged tests in `unshare`, `v2ray-rs-netctl` privileged tests in disposable namespaces, `scripts/test-arch-hook-namespace.sh`, `dash -n` + `shellcheck` + `scripts/test-deb-hook-namespace.sh`, and fixture `scripts/build-deb.sh` checks) and compiles gated privileged integration tests (`--features privileged-tests`).
- When editing documentation, verify all referenced paths, manifests, scripts, and commands statically against the worktree. Documentation may be prepared in advance, but release documentation must not land before CI passes on the target revision.

### 4. Commit Changes

Stage explicit repository-relative paths (`git add -- <paths>`) and write Conventional Commit messages:

```bash
git add -- <paths>
git commit -m "feat: add support for VLESS protocol"
```

Commit message types: `feat:`, `fix:`, `refactor:`, `docs:`, `test:`, `chore:`. Do not add AI or tool trailers and never bypass commit or repository guards.

### 5. Push and Create Pull Request

```bash
git push origin feature/description
```

Open a pull request from your fork's branch against `upstream/master`, then respond to reviewer feedback and push updates.

---

## Coding Standards

### Rust Conventions

- Use natural, concise names; keep fields and helpers private by default unless part of a crate's public domain API.
- Use `thiserror` for library error types and propagate errors with `?`:

```rust
#[derive(Debug, thiserror::Error)]
pub enum ProxyError {
    #[error("invalid proxy URL: {0}")]
    InvalidUrl(String),

    #[error("backend not found: {0}")]
    BackendNotFound(String),
}
```

- Write clear Rustdoc comments on public items, noting arguments, return values, and error conditions.

### Architecture and UI Conventions

- Keep domain types in `v2ray-rs-core` and backend config emission in `crates/core/src/config/`.
- Keep `crates/ui/src/desktop/` shared across the GPUI and optional GTK frontends; avoid embedding toolkit-specific widget types in shared controller state.
- Wrap user-facing UI strings in `tr(...)` and keep `locale/en_US/LC_MESSAGES/v2ray-rs.po` and `locale/ru_RU/LC_MESSAGES/v2ray-rs.po` synchronized.
- Keep functions focused and small, prefer `Result<T, E>` over panicking, avoid `unwrap()` in production code, and use `cargo fmt` plus `cargo clippy --workspace --all-targets --all-features -- -D warnings` before committing.

### Testing

Write unit tests alongside each module, including table-driven tests for parsers and validators:

```rust
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_subscription_parsing() {
        let raw = "vless://uuid@example.com:443?encryption=none#node1";
        let node = parse_proxy_uri(raw).unwrap();

        assert_eq!(node.protocol, ProxyProtocol::Vless);
        assert_eq!(node.address, "example.com");
    }
}
```

### Adding New Features

1. **Domain changes**: add or update models in `crates/core/src/models/`.
2. **Protocol support**: extend `ProxyNode` in `crates/core/src/models/proxy.rs`.
3. **Backend config**: update config generators in `crates/core/src/config/`.
4. **Tests**: add focused unit and regression tests alongside implementation.

---

## OpenSpec Workflow and Repository Skills

We use OpenSpec for spec-driven development. Canonical specifications live in `openspec/specs/<capability>/spec.md` and active changes live in `openspec/changes/<change>/` (`proposal.md`, `design.md`, `tasks.md`, and `specs/<capability>/spec.md`).

### OpenSpec CLI Commands

```bash
# Scaffold a new change
openspec new change feature-name

# Inspect active changes and artifact status
openspec list
openspec show feature-name
openspec status --change feature-name

# Fetch template and context instructions for the next ready artifact
openspec instructions <artifact-id> --change feature-name

# Validate specs and change deltas
openspec validate
openspec validate --strict

# Archive a completed change after merging deltas
openspec archive feature-name
```

### Agent and Workflow Skills (`.agents/skills/`)

Repository agent workflows live under `.agents/skills/`:

- OpenSpec skills:
  - `.agents/skills/openspec-new-change/SKILL.md`
  - `.agents/skills/openspec-continue-change/SKILL.md`
  - `.agents/skills/openspec-ff-change/SKILL.md`
  - `.agents/skills/openspec-apply-change/SKILL.md`
  - `.agents/skills/openspec-sync-specs/SKILL.md`
  - `.agents/skills/openspec-verify-change/SKILL.md`
  - `.agents/skills/openspec-archive-change/SKILL.md`
  - `.agents/skills/openspec-bulk-archive-change/SKILL.md`
  - `.agents/skills/openspec-explore/SKILL.md`
  - `.agents/skills/openspec-onboard/SKILL.md`
- Command adapters and planning workflows:
  - `.agents/skills/source-command-opsx-*/SKILL.md`
  - `.agents/skills/spego-*/SKILL.md`

When contributing agent-driven changes, follow `.agents/skills/openspec-apply-change/SKILL.md` and `.agents/skills/openspec-verify-change/SKILL.md`.

---

## Reporting Issues

### Bug Reports

Include in your issue:

1. **Description**: clear explanation of the bug.
2. **Reproduction steps**: numbered steps to reproduce.
3. **Expected behavior** and **actual behavior**.
4. **Environment**: Linux distribution and version, `v2ray-rs` version, and installed proxy backend versions (`v2ray`, `xray`, or `sing-box`).
5. **Logs and screenshots**: relevant log output and UI screenshots if applicable.

Do not report security vulnerabilities in public issues; contact the maintainers privately.

### Feature Requests

For larger features, discuss scope in an issue or GitHub Discussions first, create an OpenSpec change under `openspec/changes/`, break down tasks, and implement incrementally.

---

## Getting Help and Resources

### Communication Channels

- **GitHub Issues**: bug reports and feature requests
- **GitHub Discussions**: questions, ideas, and community topics

### Resources

- [`README.md`](README.md) - overview, installation, and configuration
- [`AGENTS.md`](AGENTS.md) - development and agent guidelines
- [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) - crate map, runtime boundaries, and data layout
- [`docs/RELEASE.md`](docs/RELEASE.md) - release packaging, qualification, and AUR publication
- [`docs/antidpi-registry.md`](docs/antidpi-registry.md) - Anti-DPI strategies and setup
- [`docs/TUN_ACCEPTANCE.md`](docs/TUN_ACCEPTANCE.md) - isolated VM TUN and routing acceptance procedure
- [`openspec/`](openspec/) - active changes and canonical specifications

### Common Issues

**Default build cannot find XCB, xkbcommon, or fontconfig**

Install the development packages listed in [First-time Setup](#first-time-setup).

**Building on macOS**

`v2ray-rs` is Linux-only. Use a Linux machine, VM, or WSL2 for development.

---

## License

By contributing, you agree that your contributions will be licensed under the Apache License 2.0.

Contributors are recognized in GitHub release notes and project documentation. Thank you for contributing to `v2ray-rs`!
