# Workspace compiler trial

The proposed Rust 1.100.0 compiler must pass against the same source and lockfile as GTK at `6d669059bf8ce951f6701f5c68cb925c12bab143`. This trial leaves the manifest MSRV at 1.93. A passing run establishes that the proposed compiler can build this revision. It does not establish a new minimum or authorize a pin change.

## Preparation

- Use the Arch CI image for GTK checks and an unprivileged user for tests. Install the native packages, Xvfb, D-Bus and Russian locale named by [CI](../../../../../.github/workflows/ci.yml).
- Provision the three backend archives and both geodata files from CI. Verify their SHA-256 digests before extraction. Use an isolated test host because some checks prefer binaries in `/usr/bin` or `/usr/local/bin` over `PATH`.
- Preinstall Rust 1.100.0 with Clippy, rustfmt and the `x86_64-unknown-linux-musl` target. Cache the locked crates before running offline. Use the same provisioning for Rust 1.93.1 if a comparison is needed.

## Run from the repository root

Run in Bash. Keep the output and record the shell exit status. Cargo builds use two jobs. Tests use two threads.

```bash
set -euo pipefail
revision=6d669059bf8ce951f6701f5c68cb925c12bab143
compiler=1.100.0
timeout 10s rustup run "$compiler" rustc --version --verbose
trial_dir=$(mktemp -d)
printf 'Compiler trial directory %s\n' "$trial_dir"
git archive "$revision" | tar -xf - -C "$trial_dir"
cd "$trial_dir"

export RUSTUP_TOOLCHAIN="$compiler"
export CARGO_TARGET_DIR="$trial_dir/target"
export CARGO_NET_OFFLINE=true
export XDG_CONFIG_HOME="$trial_dir/xdg/config"
export XDG_DATA_HOME="$trial_dir/xdg/data"
export XDG_CACHE_HOME="$trial_dir/xdg/cache"
export XDG_STATE_HOME="$trial_dir/xdg/state"
export XDG_RUNTIME_DIR="$trial_dir/xdg/run"
install -d -m 0700 "$XDG_RUNTIME_DIR"

sha256sum Cargo.toml Cargo.lock rust-toolchain.toml
```

Run each check independently in that shell environment. Strict Clippy currently fails. Keep the later results separate.

```bash
set +e
timeout 1m cargo fmt --check --all
timeout 10m make clippy CARGO_FLAGS='--locked -j 2'
timeout 10m make check-all CARGO_FLAGS='--locked -j 2 --features v2ray-rs-process/privileged-tests,v2ray-rs-netctl/privileged-tests,v2ray-rs-antidpi/privileged-tests'
timeout 3m make test-installers
V2RAY_RS_REQUIRE_BACKENDS=1 V2RAY_RS_REQUIRE_DISPLAY=1 \
  timeout -k 15s 11m xvfb-run -a dbus-run-session -- \
  make test CARGO_FLAGS='--locked -j 2 --no-fail-fast' TEST_TIMEOUT=10m TEST_THREADS=2

set -e
timeout 15m cargo build --release --locked -j 2 --target x86_64-unknown-linux-musl \
  -p v2ray-rs-netctl -p v2ray-rs-run -p v2ray-rs-antidpi
for helper in v2ray-rs-netctl v2ray-rs-run v2ray-rs-antidpi; do
  dynamic_section=$(readelf -d "target/x86_64-unknown-linux-musl/release/$helper")
  if [[ "$dynamic_section" == *NEEDED* ]]; then
    printf 'Shared library dependency in %s\n' "$helper" >&2
    exit 1
  fi
done
```

Run the dedicated routing acceptance and dependency audit jobs from CI as separate gates with the same compiler pin. The compile check above does not exercise privileged tests. Run the GUI release build and the glibc 2.41 check from [release CI](../../../../../.github/workflows/release.yml) on its Debian image. Keep publishing disabled. Remove trial build outputs after retaining the evidence.

## Decision

**Hold.** Rust 1.100.0 (`0ef1bc386059596dada8fb65b50425aab2ea637a`, LLVM 23.1.5) builds the workspace with the gated test features on CachyOS. Strict Clippy fails at `crates/tray/src/icons.rs:26` on `clippy::chunks_exact_to_as_chunks`. The CI lint contract still applies.

The local trial archived the revision under `tmp/gpui-qualification/workspace` and used an isolated Rustup home. Cargo ran offline.

| Check | Result |
| --- | --- |
| `cargo fmt --check --all` | Passed |
| `make clippy CARGO_FLAGS='--locked -j 2'` | Failed. Cargo exited 101 and Make exited 2. |
| `make check-all` with the three gated test features | Passed. The compiler reported unused imports and variables in test targets. |
| `bash scripts/test-installers.sh` | 42 checks passed |
| `bash scripts/test-arch-hook.sh` | 24 checks passed with stubbed privileged operations |
| musl release build with `-j 1` and `readelf -d` | Passed. All three release helpers have no `NEEDED` entries. |
| GTK lifecycle tests under required X11/Xvfb and private D-Bus | 12 passed, 0 failed, 0 ignored |
| `timeout 90s cargo audit --file Cargo.lock` with CI version 0.22.2 | Exit 1. Three vulnerabilities and 12 warnings on the original lock. |

For the GTK subset, compile with `cargo test --locked -j 2 -p v2ray-rs-ui --no-run --message-format=json`. Select the test artifact for the `v2ray_rs_ui` library. Execute it under `timeout -k 15s 8m xvfb-run -a dbus-run-session` with `V2RAY_RS_REQUIRE_DISPLAY=1`, `GDK_BACKEND=x11`, and the arguments `app::lifecycle_recovery:: --test-threads=1`. The local run set `GTK_A11Y=none` and used disposable profiles with stub backends and helpers. An earlier filter selected zero tests. Only the corrected run counts.

The workspace pins `serde_json 1.0.154`. The affected package matches [RUSTSEC-2026-0649](https://rustsec.org/advisories/RUSTSEC-2026-0649.html), [RUSTSEC-2026-0650](https://rustsec.org/advisories/RUSTSEC-2026-0650.html) and [RUSTSEC-2026-0659](https://rustsec.org/advisories/RUSTSEC-2026-0659.html). Version 1.0.157 covers all three fixes. The audit checks dependency versions. Application exposure was outside this trial.

The host backend binaries lack verified CI provenance. The pinned backend integration tests, namespace hook, routing acceptance and Debian glibc release check still need their prepared CI environments.

The archived and production copies of `Cargo.toml`, `Cargo.lock` and `rust-toolchain.toml` had matching SHA-256 digests after the compile checks.

If qualification passes and the project accepts the new floor, update the toolchain pins together in CI and release jobs. Trial the new compiler in the current Arch and Debian images before deciding whether either image needs changes. Verify the Arch package build accepts the new floor and confirm static helpers and the glibc ceiling before adopting it.
