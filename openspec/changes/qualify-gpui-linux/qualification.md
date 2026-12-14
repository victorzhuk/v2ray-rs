# Linux renderer qualification

**Hold (overridden by project owner 2026-12-13).** Original qualification held GTK and Rust 1.93.1 pending full hardware benchmarks and compatible controls. On 2026-12-13 the project owner explicitly overrode the hold to proceed through Stages 3–5 (pre-release) with Rust `1.100.1` (`rust-version = "1.100"`) and published `gpui-kit = "=0.13.0"` (the `gpui-pre 0.3.16` family). Remaining desktop/hardware verification items stay recorded below as open pre-publication gates rather than claimed measurements.

| Requirement | Verdict | Reason |
| --- | --- | --- |
| Reproducible renderer qualification | Overridden (Hold) | Owner accepted Rust `1.100.1` floor and published `gpui-kit = "=0.13.0"` (`gpui-pre 0.3.16` family) with `component`, `assets`, `wayland`, `x11`. |
| Real Linux desktop compatibility | Hold (open pre-release) | No complete native Wayland and hardware X11 matrix, Orca and IME verification, or tray and renderer recovery proof yet. |
| Comparable evidence | Hold (open pre-release) | No five-run hardware comparison with the faster GTK baseline or ten matched launches per build. No speedup established. |

## Fixed inputs and method

Use revision `6d669059bf8ce951f6701f5c68cb925c12bab143` on x86_64 CachyOS. GTK 4.24.2 and libadwaita 1.10.0 are installed. Use fresh temporary XDG directories and a private session bus. Keep the GTK copy offline. The standalone candidate has no application dependencies, profile paths, backends or helper commands.

The [workload](trial/trace.rs) uses seed 42, 100 sources with 100 nodes each and duplicate labels. Every 10 ms it supplies one keyed probe and two log lines. Every 250 ms it cycles through expand, scroll, edit, cancel and retry. Over 60 s expect 6,000 probe events, 48 of each control and 12,000 lines. A 10,000-line ring ends at `line-2000` through `line-11999`. Last edit is `edit-5925`. The trace test checks determinism and counts. It cannot verify delivery to a window.

Freeze the [design budgets](design.md#trial-design-and-proposed-acceptance-budgets) for both builds before collecting results. Match font, viewport, scale and release settings. Time external input to the first captured frame with the expected change. Count dropped and late inputs. Measure five p95s per hardware backend. The median must be at most 50 ms and improve by at least 20% over the better GTK median, with zero lost controls. Measure ten launches per build, post-load RSS and 60 s of tray-only idle. Limits are 1.2× GTK startup, 1.25× RSS and one extra percentage point of one core. Record cold build time, binary bytes and GPU memory separately. Software frames and dispatch timings cannot establish a hardware improvement.

## Locked dependency check

The [isolated manifest](trial/gpui/Cargo.toml) has its own workspace and [lock](trial/gpui/Cargo.lock). Cargo 1.93.1 resolved it once with `cargo +1.93.1 generate-lockfile` from `trial/gpui`. Reuse the lock for subsequent checks. Its SHA-256 is `00f94361ef22f9b418bd122f4031057ffa8c3925a646c07dc20c40f06f9744ae`.

```bash
export CARGO_TARGET_DIR="$(mktemp -d)"
timeout 4m cargo +1.93.1 fetch --locked --target x86_64-unknown-linux-gnu
cargo +1.93.1 tree --locked -i oo7
timeout 12m cargo +1.93.1 check --lib --locked -j 2 --target x86_64-unknown-linux-gnu
timeout 12m cargo +1.95.0 check --lib --locked -j 3 --target x86_64-unknown-linux-gnu
timeout 20m cargo +1.100.0 check --lib --locked -j 4 --target x86_64-unknown-linux-gnu
cargo +1.100.0 metadata --locked --format-version 1 --filter-platform x86_64-unknown-linux-gnu
cargo +1.100.0 tree --locked -e features -i gpui_platform_linux
timeout 90s cargo audit --file Cargo.lock
```

Run the checks independently. The first two failures below are expected. The local Rust 1.95.0 toolchain is named `1.95`.

| rustc | Library check on the same lock |
| --- | --- |
| 1.93.1 (01f6ddf75) | `oo7@0.7.3 requires rustc 1.95` via `gpui_platform` → `gpui_platform_linux`. |
| 1.95.0 (59807616e) | E0658 in `gpui-macros 0.3.0`, `derive_inspector_reflection.rs:169:29`. The call to `trim_prefix` requires unstable `trim_prefix_suffix`. |
| 1.100.0 (0ef1bc386) | Passed the library check. The initial library-only consumer warned about unused `gpui_platform`. See [workspace results](trial/workspace/README.md) for the separate CI checks. |

Linux metadata returned 486 packages including the trial. All 12 packages with the `gpui` prefix came from crates.io at 0.3.0 under Apache-2.0. Linux features include `x11`, `wayland` and `gpui_renderer_wgpu`. The graph includes renamed dependencies such as `http_client` for `gpui_http_client`. Other licenses include MPL-2.0 for `option-ext 0.2.0` and Apache-2.0 OR GPL-2.0-only for `self_cell 1.3.0`.

Cargo Audit 0.23.0 scanned 638 entries against RustSec revision `9af89d8dc6de67777f9d58b78106c8add835ea2b` and exited 0. Five unmaintained dependencies remain. They are `paste 1.0.15` (RUSTSEC-2024-0436), `ttf-parser 0.25.1` (RUSTSEC-2026-0192), `zbus_names 4.3.5` (RUSTSEC-2026-0371), `zvariant 5.15.1` (RUSTSEC-2026-0370) and `zvariant_derive 5.15.1` (RUSTSEC-2026-0372).

Use plain GPUI for the trial only. [Kit 0.13.0](https://docs.rs/crate/gpui-kit/0.13.0) aliases `gpui-pre` and `gpui-pre-platform` 0.3.16 as `gpui` and `gpui_platform`. [Component 0.13.0](https://docs.rs/crate/gpui-component/0.13.0) also uses that family. The Rust types differ from official 0.3.0. A direct text field would require maintaining grapheme selection, platform text ranges, composition, clipboard, focus and accessible editing across both backends. The [upstream input example](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui/examples/input.rs) illustrates that work. Recheck a compatible published kit before adopting the renderer.

## Desktop checks

Follow the [GTK instructions](trial/gtk/README.md) from the repository root. The GTK reference used 1.93.1, a 1000×720 replay window, Xvfb at 1280×800×24, GLX disabled and Cairo. Bubblewrap isolated the network, PID namespace, home, runtime and profile directories. The stock release (21,192,776 bytes) opened the expected window and exited 0 on SIGTERM. A first GLX launch failed and an incomplete settings fixture entered repair. The corrected run used a complete disposable settings file. The release driver also failed on an unreachable required display. Its test setup needed the same TLS provider as the application.

Run the following from `trial/gpui` with Xvfb, xauth, D-Bus, xdotool, FFmpeg with x11grab, Weston 15 and the Mesa software Vulkan driver. The host linked libxcb, libxkbcommon, libxkbcommon-x11, libgcc_s, libm and libc. Use an installed software ICD and a short temporary directory for the Wayland socket.

```bash
export CARGO_TARGET_DIR="$(mktemp -d)"
timeout 20m cargo +1.100.0 build --release --locked --offline -j 4
timeout 20m cargo +1.100.0 test --release --lib --locked --offline -j 2 -- --test-threads=1
timeout 20m cargo +1.100.0 clippy --locked --offline --all-targets -j 2 --target x86_64-unknown-linux-gnu -- -D warnings
binary="$CARGO_TARGET_DIR/release/renderer-trial"
sha256sum "$binary"
export VK_DRIVER_FILES=/usr/share/vulkan/icd.d/lvp_icd.json
out=$(mktemp -d)
bash display.sh x11 "$binary" "$out/x11"
bash display.sh wayland "$binary" "$out/wayland"
bash display.sh wayland-2x "$binary" "$out/wayland-2x"
bash display.sh replay "$binary" "$out/replay"
```

The [display checks](trial/gpui/display.sh) use a private bus and Xvfb. Weston uses the X11 backend with Pixman and a kiosk shell. The Wayland client runs with `DISPLAY` unset. Space expands the first source, E opens the draft, X and Return append a character and save. Pointer clicks cancel and retry the simulated probe. Check the source rows and status region separately. Comparing entire frames gave a false failure from Weston's pointer overlay. The interactive checks stop the process after capture. Only replay checks application exit.

| GPUI backend | Scale | Adapter | Space key |
| --- | --- | --- | --- |
| X11 on Xvfb | 1× | llvmpipe | [Collapsed](trial/frames/x11/before.png) → [Expanded](trial/frames/x11/after.png) |
| Wayland on nested Weston | 1× | llvmpipe | [Collapsed](trial/frames/wayland/before.png) → [Expanded](trial/frames/wayland/after.png) |
| Wayland on nested Weston | 2× | llvmpipe | [Collapsed](trial/frames/wayland-2x/before.png) → [Expanded](trial/frames/wayland-2x/after.png) |

All three reported software rendering on Mesa 26.3.2 and LLVM 23.1.5. Selecting the host Radeon ICD under Weston still yielded llvmpipe. These results cover neither hardware X11 nor a native GPU session at fractional scale. The fixture uses basic English key events. It has no production text editor, Russian catalog, tray host or simulated pending writer. Selection, IME, clipboard, accessible roles and actions, focus return, portal cancellation, themes, tray loss, suspend and renderer recovery remain open. The private sessions emitted portal and accessibility warnings.

### Failure checks

Run each negative case separately. An outer timeout, a surviving process or a successful headless launch is a failure.

```bash
timeout 3s env -u WAYLAND_DISPLAY -u DISPLAY "$binary" --replay
timeout 3s env -u WAYLAND_DISPLAY DISPLAY=:9996 "$binary" --replay
VK_DRIVER_FILES="$out/missing-icd.json" __EGL_VENDOR_LIBRARY_FILENAMES="$out/missing-gl.json" \
    timeout 25s env -u WAYLAND_DISPLAY xvfb-run -a dbus-run-session -- "$binary"
```

The initial no-display run hung after printing an error. Moving the check before platform startup produced exit 1 for absent or empty displays and explicit `GPUI_HEADLESS`. Unreachable X11 produced an upstream connection panic and exit 101. Disabling both Vulkan and EGL gave a surface creation diagnostic and exit 1. Disabling Vulkan alone allowed EGL fallback.

### Comparison limits

The [GTK driver](trial/gtk/replay.rs) applies one probe per tick through the existing row refresh and sends log pairs to the real log component. Production can receive batched probe results. The keyed variant refreshes only the affected latency label. Neither variant includes network or backend work. In both renderers, replay injects control actions directly. This checks state delivery separately from external input and capture. The two split views use different orientations. Their timings do not qualify a renderer change.

### Replay results

The two GTK reference runs and the keyed variant returned identical results. Each compared all latency labels, the complete retained text and the unmodified subscription file. The GPUI replay checked the same probe values and log contents, recorded every control in a paint callback and checked the last row at the scroll limit. The [final frame](trial/frames/final.png) shows the pending state, collapsed source `edit-5925` and `line-11999`. The external X11 test also captured the [editable draft](trial/frames/x11/edit.png) and [saved name](trial/frames/x11/saved.png).

```text
RESULT ticks=6000 probes=6000 latency_sum=1503000 logs=10000 first=line-2000 last=line-11999 label=edit-5925 actions=[48, 48, 48, 48, 48] pending=true expanded=false
RENDERED actions=[48, 48, 48, 48, 48] label=true tail=true
```

| GTK run | Probe dispatch p95 (µs) | Total dispatch (ms) | Elapsed (ms) | Ticks ≥10 ms late |
| --- | ---: | ---: | ---: | ---: |
| Full refresh 1 | 17,033 | 81,279 | 181,369 | 5,999 |
| Full refresh 2 | 20,922 | 83,492 | 192,782 | 5,999 |
| Keyed label | 163 | 363 | 59,991 | 1,093 |

Use the keyed variant as the faster diagnostic baseline. Full refresh visited 10,000 rows per probe. Updating one label removed most of that work. The remaining late ticks and the lack of matched hardware runs prevent any end-to-end performance conclusion. Keep that experiment in the disposable GTK copy.

Both locked GPUI release links succeeded on Rust 1.100.0. Formatting, strict all-target Clippy and the release trace test passed for the standalone crate. The two target directories produced different digests. Byte-for-byte reproducibility remains unproven. Both final X11 replays exited 0 with identical results and the same final PNG SHA-256, `a2559ec55e7b4727a52ed0e3089a4a6ded2f311c7c56ec5efa02d7f30e432b34`.

| Link | Bytes | SHA-256 |
| --- | ---: | --- |
| Frame capture | 29,807,040 | `bfe3e1e444c7221f926e187b018b434f767b53d0766adbb9ed8ee110bfb09c7b` |
| Separate target | 29,807,072 | `680a444ac482aa37232641176f6bbd3b1fbde50241a7030a28351642cf93253f` |

An earlier build printed the expected counts but the session ended with exit 2. That run does not count. The final replay requires a successful application exit after rendering and capture. The check covers synthetic actions only. No matched launch, RSS, hidden CPU or hardware latency measurements are available.

### Full application on Wayland (2026-12-14)

Tested GPUI revision `ad6ff37eec34a1755a481821a443c603dcd39af3` against
the published GTK `v0.22.1` binary.

| Artifact | SHA-256 |
| --- | --- |
| GPUI release binary | `c6385d1b8a2476c73027fe42f859ffee2367822b03344adfc8b755e6f5378364` |
| GTK rollback binary | `3cc77a6e76b2b29ee546d953059105df9a00f8f53fd7629828ba20c1a4d772c0` |
| GTK rollback tarball | `82a5f38f8e90e2147b4aaf394ff450d58dc3a76d17d87c65d171c1317b423e3b` |

Both binaries ran in bounded Arch containers with private D-Bus and fresh
XDG directories. They used native Wayland on niri 26.04 (8ed0da4).
The outputs were 3840 x 2160 at 165 Hz (scale 1.25) and 3440 x 1440 at
99.982 Hz (scale 1.0). Only the AMD render node was exposed. The running
desktop app and its backend retained their process identities.

| Check | Status | Method and result |
| --- | --- | --- |
| R: GTK rollback | Pass | Published tarball matched the sidecar and documented digest. ELF linked GTK4 and libadwaita. Displayless `--help` exited 0. The Wayland window mapped in 336 ms, remained present after 10 s, and exited 0 within 16 ms of SIGTERM. |
| Q1: GPUI hardware launch | Pass | The Wayland window mapped in 167 ms and remained present after 10 s. The app showed AMD GPU engine activity and exited 0 within 16 ms of SIGTERM. |
| Q2: Missing display | Pass | With `DISPLAY` and `WAYLAND_DISPLAY` unset, startup exited 1 in 25 ms. |
| Q3: Tray restore | Fail | The app entered tray-only mode and re-registered after the private watcher restarted. `Activate` did not restore a window on either attempt. |
| Q4: Keyboard | Unverified | Host virtual keyboard events could not be bound to the test window. No keys were sent. |
| Q5: Performance | Unverified overall | Ten launches per build: median startup 167 ms GPUI vs. 337 ms GTK (limit 1.20x). Five samples: median RSS 144,060 vs. 133,128 KiB (limit 1.25x). Over 60 s with the window open, GPUI used 0 ticks and GTK used 1 tick (limit GTK + 1 percentage point). All three measured budgets passed. Input-to-frame latency was not measured. |
| Q6: Screen reader registration | Pass for registration | With screen reader status enabled on the private bus, AT-SPI registry children matched the GPUI PID. No end-to-end screen reader interaction was tested. |

Full qualification remains open: restore from the tray, keyboard shortcuts,
input-to-frame latency, tray-only idle CPU, and actual screen reader use.
This run also does not cover hardware X11 or the NVIDIA GPU.

## Isolation

The workspace audit and candidate Clippy failures recorded for the original baseline were addressed separately in `38edbb8` and `f09e961`. Neither fix changes the accepted compiler floor. Check each of the three rows against the [requirements](specs/linux-renderer-compatibility/spec.md) before starting the [GPUI shell](design.md#migration-plan). Missing measurements alone would keep this decision on hold.

Before and after dependency resolution, `cargo metadata --locked --no-deps --format-version 1` returned the same nine workspace members. The production SHA-256 values stayed unchanged.

| File | SHA-256 |
| --- | --- |
| Cargo.toml | `3a62fd7061ecffa8b0e1a8dcf089221f80dc0842fb414c72592485c41c32e681` |
| Cargo.lock | `fe5bfb492d1e33d49e20f88198f6378e1a74cf5b3c434d8499ba1c16f642778e` |
