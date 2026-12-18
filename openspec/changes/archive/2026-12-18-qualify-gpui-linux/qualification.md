# Linux renderer qualification

**Hold (overridden by project owner 2026-12-13).** Original qualification held GTK and Rust 1.93.1 pending full hardware benchmarks and compatible controls. On 2026-12-13 the project owner explicitly overrode the hold to proceed through Stages 3–5 (pre-release) with Rust `1.100.1` (`rust-version = "1.100"`) and published `gpui-kit = "=0.13.0"` (the `gpui-pre 0.3.16` family). Remaining desktop/hardware verification items stay recorded below as open pre-publication gates rather than claimed measurements.

| Requirement | Verdict | Reason |
| --- | --- | --- |
| Reproducible renderer qualification | Hold (G15 fail) | Tested revision `331677e3ca`; G17 and the full application matrix ran with recorded evidence. G15 hardware Xwayland latency failed the predeclared 50 ms p95 budget. |
| Real Linux desktop compatibility | Hold | G1-G14 and G17 passed on the tested revision. G15 failed on hardware Xwayland, niri latency was unmeasured, and G16/G18 were not run after the G15 stop. |
| Comparable evidence | Fail | Median hardware Xwayland p95 was 69.95 ms against a 50 ms limit; the candidate was faster than GTK but missed the absolute budget. |

**Final qualification attempt (2026-12-15): FAIL.** Full application gates ran
on revision `331677e3ca` with candidate `fccb1a02e34c`; G1-G14 and G17 passed,
G15 failed the predeclared absolute hardware Xwayland p95 budget, and G16/G18
were not run after the stop condition. See
[Final qualification (2026-12-15)](#final-qualification-2026-12-15).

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

*Superseded by the final qualification attempt on revision `331677e3ca` below.*

## Isolation

The workspace audit and candidate Clippy failures recorded for the original baseline were addressed separately in `38edbb8` and `f09e961`. Neither fix changes the accepted compiler floor. Check each of the three rows against the [requirements](specs/linux-renderer-compatibility/spec.md) before starting the [GPUI shell](design.md#migration-plan). Missing measurements alone would keep this decision on hold.

Before and after dependency resolution, `cargo metadata --locked --no-deps --format-version 1` returned the same nine workspace members. The production SHA-256 values stayed unchanged.

| File | SHA-256 |
| --- | --- |
| Cargo.toml | `3a62fd7061ecffa8b0e1a8dcf089221f80dc0842fb414c72592485c41c32e681` |
| Cargo.lock | `fe5bfb492d1e33d49e20f88198f6378e1a74cf5b3c434d8499ba1c16f642778e` |

## Full qualification attempt (2026-12-15)

Attempted on commit `8f77501` on CachyOS 7.3.8-1 x86_64, AMD Ryzen 9
9950X with Radeon graphics, after the GTK tray, release bump and first-window
fix commits. Candidate binary SHA-256 `58986d0e123f0eb5c56f0339a811c2cced700740adb31c1538b551f0d16faf7b`;
GTK 0.22.1 rollback binary SHA-256 `3cc77a6e76b2b29ee546d953059105df9a00f8f53fd7629828ba20c1a4d772c0`.
The full application harness ran in Arch containers with private session buses
and fresh XDG directories. Host sessions used niri 26.04 native Wayland at
scale 1.0 and 1.25, Xwayland for hardware X11, Xvfb with llvmpipe for software
X11, and nested headless sway for the Wayland software path. Raw logs, frames
and JSON summaries remain in disposable scratch storage.

| Gate | Requirement | Result | Evidence |
| --- | --- | --- | --- |
| G1 | Native Wayland 1x and 1.25 | Pass | Window on both outputs; captured 1698x1376 at 1x and 2123x1720 at 1.25x, ratio within 1 px. |
| G2 | Hardware X11 via Xwayland | Pass | GLX adapter radeonsi on Ryzen 9 9950X; Ctrl+, changed 66,968 pixels. |
| G3 | Software X11 | Pass | Xvfb llvmpipe; Ctrl+, changed 61,788 pixels. |
| G4 | Nested headless Wayland | Pass | sway exposed `zwp_text_input_v3` and `zwp_virtual_keyboard_v1`; Ctrl+, changed 66,887 pixels. |
| G5 | Failure paths | Pass | Missing/dead display and bad ICD exited nonzero with diagnostics on X11 and Wayland (rc 1/101/1). |
| G6 | English and Russian keyboard | Pass | Ctrl+, Escape, Ctrl+Q, focus order, Space/Enter toggles passed in Xvfb, Xwayland, sway and niri. |
| G7 | Screen reader | Pass | AT-SPI tree exposed 202 nodes and window title; Orca log 660,201 bytes with 24 title speech lines and all focused control names; AT-SPI action opened preferences. |
| G8 | IME preedit and commit | Pass | fcitx5 pinyin preedit changed 3,338 pixels, committed `你好` without premature commit. |
| G9 | Clipboard | Pass | Paste and copy preserved `qual-source-42` and replaced the sentinel. |
| G10 | Portal cancel fallback | Pass | Baseline 526 ms, cancel startup 746 ms within +2 s, one window, fallback light, portal dark frame delta 724,874. |
| G11 | Light, dark and system theme | Pass | Startup 525/522 ms; light/dark/system frames differed as expected; system followed color-scheme=1. |
| G12 | Tray restore paths | Pass | SNI registration, Activate, D-Bus activation, menu event, 10 close/restore cycles, triple Activate, watcher loss and re-register passed on niri, sway, Xvfb and Xwayland; close with no host exits. |
| G13 | Suspend/resume and renderer loss | Unmeasured | Resume input changed 66,967 pixels, tray restore worked, SIGTERM exited 0 within 5 s, display loss exited within 5 s with diagnostic. Network-loss scenario UNMEASURED: `CAP_NET_ADMIN` unavailable (`ip link set lo down` refused). |
| G14 | SIGTERM during writes | Unmeasured | Save loop produced writes and settings/state parsed after SIGTERM with no stranded process; same network-loss scenario UNMEASURED. |
| G15 | Input-to-frame latency | Fail | See table below. |
| G16 | Startup, RSS and idle budgets | Pass | Ten launches each: median 677 ms vs GTK 4,914 ms (limit 1.2x); RSS 292,992 KiB vs 1,329,212 KiB (limit 1.25x); window-open idle 0.00% vs 2.05% (+1 pp limit); tray-only idle 0.00% vs 0.00%. Binary 65,869,712 vs 21,155,160 bytes (reported, no threshold). |
| G17 | Dependency control set and reproducible build | Fail | Locked metadata, feature tree and `cargo audit` exit 0 (915 deps, 14 allowed warnings; 882 crates, 9 workspace members). Two clean release builds produced different binary digests `f1ce120b...` and `7bb592b2...`. |
| G18 | Compiler 1.100.0 workspace | Unmeasured (CI) | Toolchain/target install, workspace check, workspace tests and musl release builds (netctl `961237ea...`, run `32b9980d...`, antidpi `c966fc82...`) passed. The first clippy run exited 1 only because the minimal toolchain lacked clippy; after `rustup component add clippy --toolchain 1.100.0`, `cargo +1.100.0 clippy --workspace --all-features -- -D warnings` passed with no issues in 13.7 s. CI status recorded no runs for the local commit, so CI green on 1.100.1 is unverified. |

### G15 latency detail

One 60 s Xvfb run per build used ffmpeg x11grab at 120 fps with signalstats
frame difference, corrected click coordinates, Escape cancel/retry and capped
240/s backend access traffic. Shorter 12 s runs covered software sway and
hardware Xwayland with grim capture.

| Backend | Candidate p95 | GTK p95 | Lost candidate / GTK | Outcome |
| --- | ---: | ---: | ---: | --- |
| Xvfb software, 60 s | 9.0 ms | 8.1 ms | 0 / 0 | p95 <= 50 ms and zero lost pass; 20% faster requirement fails (candidate 11% slower). |
| Sway software, 12 s | 810.1 ms | 592.7 ms | 0 / 184 | p95 > 50 ms and 20% faster requirement fail. |
| Hardware Xwayland, 12 s | 586.0 ms | 977.3 ms | 3 / 13 | p95 > 50 ms and zero lost controls fail; candidate was 40% below GTK p95. |

Harness fixes tried: wall-clock frame timestamps and 120 fps capture for X11,
corrected screenshot coordinates, lowered frame-change threshold, Escape
cancel/retry, removed synthetic typing delays, 240/s load cap, and full-screen
grim capture for the outer sway surface under Xwayland. Re-runs still failed
the predeclared gate: at Xvfb both renderers are below one 120 fps frame and
candidate is not faster than GTK; software sway and hardware Xwayland exceed
the 50 ms p95 budget, and hardware Xwayland lost controls. Five matched
hardware runs per build were not run because the single probe already failed
the hard p95 and lost-control criteria.

**Disposition: Hold.** Predeclared latency criteria (G15), missing
`CAP_NET_ADMIN` network-loss coverage (G13/G14), non-identical release binary
digests (G17), and unverified CI green status for the local candidate (G18)
keep renderer qualification open. Do not start the release/retirement steps
before the project owner accepts a revised predeclared budget or the candidate
demonstrates the required latency, coverage, reproducibility and CI evidence.

## Final qualification (2026-12-15)

Tested revision `331677e3ca51e93c90fd39a506eab9f3d4be2ad8` on CachyOS
7.3.8-1 x86_64, AMD Ryzen 9 9950X with Radeon graphics. Candidate binary
SHA-256 `fccb1a02e34c8f2c5318ffad6f639436e233de5e758781bcd328ca5e7f3cf0c1`;
GTK 0.22.1 rollback binary SHA-256
`3cc77a6e76b2b29ee546d953059105df9a00f8f53fd7629828ba20c1a4d772c0`.
Harness commit `e9a970daa2`; gate evidence is under
[trial/fullapp/evidence](trial/fullapp/evidence/). Containers ran with private
session buses and fresh XDG directories. Host sessions used niri 26.04 native
Wayland at scale 1.0 and 1.25, Xwayland for hardware X11, Xvfb with llvmpipe for
software X11, and nested headless sway for software Wayland.

**Predeclared latency budget.** The frozen [design budget](design.md#trial-design-and-proposed-acceptance-budgets)
requires the median of five per-run p95 input-to-visible-update latencies to be
at most 50 ms on both hardware backends, at least 20% faster than the best GTK
run set, and to lose zero control actions. G15 measured a 240 access-lines/s
feed with no synthetic keyed probe stream, a deviation from the design's
200 lines/s plus 100 keyed probe updates/s. This deviation does not relax the
50 ms or zero-lost criteria.

| Gate | Rungs | Verdict | Evidence |
| --- | --- | --- | --- |
| G1 | niri 1x, 1.25x | Pass | [G1.log.txt](trial/fullapp/evidence/G1.log.txt), [g1/](trial/fullapp/evidence/g1/) |
| G2 | Xwayland | Pass | [G2.log.txt](trial/fullapp/evidence/G2.log.txt), [g2/](trial/fullapp/evidence/g2/) |
| G3 | Xvfb llvmpipe | Pass | [G3.log.txt](trial/fullapp/evidence/G3.log.txt), [g3/](trial/fullapp/evidence/g3/) |
| G4 | sway | Pass | [G4.log.txt](trial/fullapp/evidence/G4.log.txt), [g4/](trial/fullapp/evidence/g4/) |
| G5 | failure paths | Pass | [G5.log.txt](trial/fullapp/evidence/G5.log.txt), [g5/](trial/fullapp/evidence/g5/) |
| G6 | Xvfb, Xwayland, niri, sway | Pass | [G6.log.txt](trial/fullapp/evidence/G6.log.txt), [G6-xvfb/](trial/fullapp/evidence/G6-xvfb/), [G6-xwayland/](trial/fullapp/evidence/G6-xwayland/), [G6-niri/](trial/fullapp/evidence/G6-niri/), [G6-sway/](trial/fullapp/evidence/G6-sway/) |
| G7 | Xvfb, Xwayland, niri, sway | Pass | [G7.log.txt](trial/fullapp/evidence/G7.log.txt), [a11y-xvfb/](trial/fullapp/evidence/a11y-xvfb/), [a11y-xwayland/](trial/fullapp/evidence/a11y-xwayland/), [a11y-niri/](trial/fullapp/evidence/a11y-niri/), [a11y-sway/](trial/fullapp/evidence/a11y-sway/) |
| G8 | ime, Xvfb, Xwayland, niri, sway | Pass | [G8.log.txt](trial/fullapp/evidence/G8.log.txt), [G8-xvfb/](trial/fullapp/evidence/G8-xvfb/), [G8-xwayland/](trial/fullapp/evidence/G8-xwayland/), [G8-niri/](trial/fullapp/evidence/G8-niri/), [G8-sway/](trial/fullapp/evidence/G8-sway/) |
| G9 | clipboard, Xvfb, Xwayland, niri, sway | Pass | [G9.log.txt](trial/fullapp/evidence/G9.log.txt), [G9-xvfb/](trial/fullapp/evidence/G9-xvfb/), [G9-xwayland/](trial/fullapp/evidence/G9-xwayland/), [G9-niri/](trial/fullapp/evidence/G9-niri/), [G9-sway/](trial/fullapp/evidence/G9-sway/) |
| G10 | portal, Xvfb, Xwayland, niri, sway | Pass | [G10.log.txt](trial/fullapp/evidence/G10.log.txt), [portal-xvfb/](trial/fullapp/evidence/portal-xvfb/), [portal-xwayland/](trial/fullapp/evidence/portal-xwayland/), [portal-niri/](trial/fullapp/evidence/portal-niri/), [portal-sway/](trial/fullapp/evidence/portal-sway/) |
| G11 | theme, Xvfb, Xwayland, niri, sway | Pass | [G11.log.txt](trial/fullapp/evidence/G11.log.txt), [theme-xvfb/](trial/fullapp/evidence/theme-xvfb/), [theme-xwayland/](trial/fullapp/evidence/theme-xwayland/), [theme-niri/](trial/fullapp/evidence/theme-niri/), [theme-sway/](trial/fullapp/evidence/theme-sway/) |
| G12 | Xvfb, Xwayland, niri, sway | Pass | [G12.log.txt](trial/fullapp/evidence/G12.log.txt), [G12-xvfb/](trial/fullapp/evidence/G12-xvfb/), [G12-xwayland/](trial/fullapp/evidence/G12-xwayland/), [G12-niri/](trial/fullapp/evidence/G12-niri/), [G12-sway/](trial/fullapp/evidence/G12-sway/) |
| G13 | lifecycle, network loss | Pass | [G13.log.txt](trial/fullapp/evidence/G13.log.txt), [lifecycle/](trial/fullapp/evidence/lifecycle/) |
| G14 | lifecycle, SIGTERM writes | Pass | [G14.log.txt](trial/fullapp/evidence/G14.log.txt), [lifecycle/](trial/fullapp/evidence/lifecycle/) |
| G15 | Xvfb, sway, Xwayland, niri | Fail | [G15-soft.log.txt](trial/fullapp/evidence/G15-soft.log.txt), [G15-hard.log.txt](trial/fullapp/evidence/G15-hard.log.txt), [latency/](trial/fullapp/evidence/latency/) |
| G16 | launch, RSS, idle, size | Not run | Not run on `fccb1a02e34c`; the stale earlier log is not reused. |
| G17 | dependency set, clean builds | Pass | [G17.log.txt](trial/fullapp/evidence/G17.log.txt), [deps/](trial/fullapp/evidence/deps/) |
| G18 | compiler and CI | Not run | Not run after the G15 stop; no CI run exists for this revision. |

### G15 latency detail

Five 60 s runs per build per rung alternated candidate and GTK under the 240/s
feed. The Xwayland controls passed: the 10 s input-free noise window produced
zero detections (107/107 control stamps lost as expected), the sensitivity
control detected all five steps for both builds, and the negative control lost
the omitted action. Xvfb selftests also passed. Sway GTK selftest was
`baseline_unavailable` because `Ctrl+comma` did not open preferences there; the
sway candidate ran five times without a GTK comparison. Niri selftest was
unmeasured because no visible window matched `com.github.v2ray-rs.dev` or
`V2Ray Manager`.

| Rung | Class | Candidate p95 | GTK p95 | Lost candidate / GTK | Late candidate / GTK | Verdict |
| --- | --- | ---: | ---: | ---: | ---: | --- |
| Xvfb | software, recorded | 70.157 ms | 260.560 ms | 0 / 263 | 299 / 578 | Recorded; absolute budget fails, relative pass. |
| sway | software, recorded | 44.104 ms | not measured | 0 / 0 | 6 / 0 | Recorded; absolute budget passes, relative unmeasured. |
| Xwayland | hardware, gating | 69.953 ms | 259.479 ms | 0 / 255 | 529 / 586 | **Fail**; absolute budget fails, zero lost passes, relative passes. |
| niri | hardware, gating | not measured | not measured | 0 / 0 | 0 / 0 | Unmeasured at selftest; no window visible. |

Xwayland check: `absolute=false` (69.953 ms > 50 ms), `zero_lost=true`,
`relative=pass` (69.953 ms <= 0.8 x 259.479 ms), `gate=fail`. The G15 hard
gate fails, so the verdict is **FAIL** and the qualification stops without a
`crates/` edit.

### G16, G17 and G18

- **G16:** no run on `fccb1a02e34c`. The earlier attempt's launch, RSS, idle and
  size numbers belong to the old candidate and are not reused.
- **G17:** metadata, feature tree and `cargo audit --file Cargo.lock` exited 0
  (915 crate dependencies, 14 allowed warnings). Two clean locked release
  builds linked and exited 0 on `--help`; digests were
  `b96e76cf01014f23f2f906bfbbbc83400c3fac6715eea0a9c1ed26a97f478dfd`
  and `94ee7a89ac0359a2c18fe214115ce5168763c0a72d8efd0df4f75a13d4eb1ca2`
  (recorded, byte identity not required). The control set has 882 crates, 39
  direct, 873 registry, 9 workspace members, 245 renamed edges, 94
  duplicate-version groups, 9 workspace crates without a license field, and no
  non-registry source.
- **G18:** no run and no CI run for `331677e3ca`; the local compiler check from
  the earlier attempt is not claimed for this revision.

### Control set and ownership cost

Under `crates/ui/src/gpui_app/` there is 1 `impl Render for`
(`ShellView`, `crates/ui/src/gpui_app/shell.rs:2678`) and 0
`impl RenderOnce for`. Direct `gpui_component::` references are 0; imports use
the published `gpui_kit::component` namespace. The workspace pins
`gpui-kit = "=0.13.0"` with `gpui-pre`, `component`, `assets` and `x11`
(`Cargo.toml:59`, `crates/ui/Cargo.toml:13`). Direct kit controls are
`Button`, `Input`/`InputState`, `Label`, `Switch`, resizable panels,
`ScrollableElement`, and `Theme`/`ThemeRegistry`/`ThemeMode`; the subscription
list and dialogs are implemented in `shell.rs`.

Renamed packages include `gpui` -> `gpui-pre`,
`gpui_linux` -> `gpui-pre-linux`, `derive_refineable` ->
`gpui-pre-derive-refineable`, `reqwest` -> `gpui-pre-reqwest`, and
`http_client` -> `gpui-pre-http-client`. The [license table](trial/fullapp/evidence/deps/licenses.csv)
has 40 rows; the largest are `MIT OR Apache-2.0` (401 crates), `MIT` (194),
`Apache-2.0 OR MIT` (64), `Apache-2.0` (48), `MIT/Apache-2.0` (31),
`Unicode-3.0` (22), `Zlib OR Apache-2.0 OR MIT` (20), `Unlicense OR MIT` (18),
`BSD-3-Clause` (9), and `UNKNOWN` (9 workspace crates without a license field).

### Limitations and retained artifacts

- Hardware X11 evidence is Xwayland on the container's GLES sway with the AMD
  render node; this host has no Xorg session. Xorg measurement is out of scope.
- The GTK baseline is the published 0.22.1 full refresh; the keyed-label
  variant never shipped. Sway GTK baseline was unavailable for the latency
  comparison.
- A locked screen or user input during a host-session rung invalidates that
  rung. The desktop stayed idle during the host-session runs.
- G13/G14 ran with ambient `cap_net_admin` inside the container; assertions
  cover liveness and input response only.
- G16 and G18 were not run after the G15 fail. Niri hardware latency was
  unmeasured at its selftest.
- Evidence files larger than 2 MiB were retained in disposable scratch only:
  `deps/cargo-metadata.json`, `g1/frames/g1-empty-b.png`,
  `a11y-niri/frames/prefs-before.png`, and
  `a11y-niri/frames/prefs-after.png`.

**Final disposition: FAIL (Hold).** Predeclared G15 hardware Xwayland p95
criteria fail on revision `331677e3ca`. Do not push the release switch,
archive the qualification, run the release rehearsal, or tag `v0.23.0`.
Resolve the hardware Xwayland latency under the 50 ms budget or obtain an
explicit project-owner budget decision before continuing.

## Full application requalification (2026-12-18)

Attempt `89a9d78433a0-03368ddd2a45` measured the tree of revision
`89a9d78433a0a8af8718b9cd1c11a9b82df108ba` plus the uncommitted work of this
change. The measured sources are committed as `4e1573f300f6` (virtualized
lists), `9a2dfb93c49f` (workload feeder and GTK `Ctrl+comma` shortcut) and
`1e6583354f2a` (harness). The review fixes that follow are not part of the
measured tree and have no latency measurement.

Candidate binary SHA-256 `03368ddd2a452197751130384c3d8f80111158fa258c93c89322e818ab29e9f6`.
GTK baselines are the keyed-label build `8a8a2ba190d92ea84eb017d64ee149e3c1dbed71db1ca1c925e2a472e44187ec`
for G15 and the earlier keyed build `a485e2ed228077c2d1f748f8ef4af7f49accf9174bd977a5a4f0538a485cbc2b`
for G16. Hardware is unchanged from the 2026-12-15 attempt. Evidence is under
[trial/fullapp/evidence/89a9d78433a0-03368ddd2a45](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/):
[records.tsv](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/records.tsv),
[summary.json](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/summary.json), one
gate log per gate, and the latency, performance, dependency and compiler
results. Frames, build logs and `cargo-metadata.json` stay in scratch.

| Gate | Verdict | Evidence |
| --- | --- | --- |
| G1-G5 | Pass | [G1](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G1.log.txt), [G2](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G2.log.txt), [G3](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G3.log.txt), [G4](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G4.log.txt), [G5](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G5.log.txt) |
| G6-G12 | Pass on Xvfb, Xwayland, niri and sway | [G6](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G6.log.txt), [G7](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G7.log.txt), [G8](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G8.log.txt), [G9](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G9.log.txt), [G10](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G10.log.txt), [G11](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G11.log.txt), [G12](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G12.log.txt) |
| G13, G14 | Pass | [G13](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G13.log.txt), [G14](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G14.log.txt) |
| G15 | Soft leg fail, hard leg unmeasured | [G15-soft](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G15-soft.log.txt), [G15-hard](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G15-hard.log.txt), [latency/](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/latency/) |
| G16 | Pass | [G16](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G16.log.txt), [perf/](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/perf/) |
| G17 | Pass | [G17](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G17.log.txt), [deps/](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/deps/) |
| G18 | Fail on the CI leg | [G18](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/G18.log.txt), [compiler/](trial/fullapp/evidence/89a9d78433a0-03368ddd2a45/compiler/) |

### G15 latency detail

The workload was the design workload: 200 log lines and 100 keyed probe updates
per second. The harness clock starts when the injector returns. The upper bound
starts before the injection and is computed offline from the retained
per-action results. Values are the median of per-run p95.

| Rung | Candidate, harness clock | Candidate, upper bound | GTK, harness clock | Lost candidate / GTK | Harness verdict |
| --- | ---: | ---: | ---: | ---: | --- |
| Xwayland, hardware, gating | 35.5 ms, 5 runs | 294 to 297 ms; 33 to 38 ms without the scroll step | 133.8 ms | 0 / 256 | Pass |
| niri, hardware, gating | 56.7 to 61.7 ms, 3 of 5 runs | 117 to 126 ms | 212 to 233 ms | 0 / 97 to 103 | Unmeasured |
| sway, software | 49.6 ms, 5 runs | 105 ms | 191.4 ms | 0 / 608 | Recorded, pass |
| Xvfb, software | Not measured | Not measured | Not measured | Not measured | Fail: the noise control detected a step without input |

Niri fails the 50 ms budget under the most favorable clock on all three
measured runs, and two of five runs are missing. The Xwayland pass depends on
the clock: the scroll injection takes 264 ms of tool time that the harness
subtracts. This record claims no absolute pass on Xwayland. The candidate is
2.4 to 3.9 times faster than GTK under both clocks on every measured rung, so
the relative criterion holds.

### G16, G17 and G18

- **G16:** startup median 466 ms against 4493 ms. RSS after 60 s 243 MB against
  1277 MB. Window-open idle 0.00% against 2.23%. Tray-only idle 0.00% against
  0.00%. Binary 66.6 MB against 22.1 MB. G16 used the earlier keyed GTK build
  `a485e2ed`; G15 used `8a8a2ba1`.
- **G17:** 918 crates, 39 direct, 246 renamed edges, 99 duplicate groups, no
  non-registry source. Audit exited 0. Two clean release builds started with
  exit 0.
- **G18:** check, test, clippy and musl builds passed on toolchain 1.100.0.
  The CI leg has no run for the revision, so the gate fails.

### Deviations

- GTK ran at 198.4 to 199.6 log lines per second against 208.4 for the
  candidate. The harness of this attempt accepted a lower GTK load floor.
- The sway and Xvfb viewport checks of this attempt did not verify the window
  size before capture.

### Fixes after the measured tree

The two reviews of this session produced findings on the shell, the feeder and
the harness. They are fixed in later commits and are not latency-measured:

- Shell: Tab and Shift+Tab reach the next control outside the mounted range,
  focus survives reorder and deletion, the log pane follows the tail only while
  the reader is at the tail, search covers the 500 newest matches, synthetic
  lines skip the second history and row caches are reused.
- Feeder: stats snapshots use one background writer, the bounded slot is
  released after both consumers, only applied probes count, and the module is
  gated on a UI feature.
- Harness: the score uses the pre-injection clock with the injector duration
  recorded separately, both builds must meet the 200 lines/s and 100 updates/s
  floors, a rung is unmeasured below 200 scored actions or without a detector
  for every required control, a zero-candidate summary fails, each invocation
  writes its own files, a failed resize fails the setup, both builds must share
  one viewport, each gate records the digest of the binary it executes, G16 is
  unmeasured without a baseline or comparator, and the niri frame capture
  requires a fresh image.
- Commit history: the shell fix commit `63ca5b1` also carries the harness
  fixes and most evidence of this attempt, and the sway viewport fix
  `71d897d` also carries the four record documents.

The fixed build `c07d9e493c2fdf3893ae41958ac733037a5ba346aa66cec4e26a2510c9fda898`
passed the keyboard (G6) and screen reader (G7) scripts on Xvfb and sway in
containers. One sway G15 rung with the corrected scorer measured the fixed
build against GTK `8a8a2ba1` on the pre-injection clock: candidate 77.6 ms,
GTK 262.8 ms, 5 runs each, zero lost candidate actions against 606 for GTK.
These runs verify the fixes and do not enter the record. They are the first
numbers free of the harness clock and they sit above the 50 ms budget on a
software backend.

### Compiler and CI leg on the recorded revision

Revision `13aec6cb` passed CI run `50281517739` (format, test, clippy, advisory
audit, isolated routing acceptance). G18 then ran on that revision in a clean
checkout: check, test, clippy and the musl builds of `v2ray-rs-netctl`,
`v2ray-rs-run` and `v2ray-rs-antidpi` exited 0 on toolchain 1.100.0. The
decision is proceed, with no blockers. Evidence:
[compiler/](trial/fullapp/evidence/13aec6cb9993-c07d9e493c2f/compiler/),
[summary.json](trial/fullapp/evidence/13aec6cb9993-c07d9e493c2f/summary.json).
This leg closes task 1.5. It does not change the verdict, which rests on the
measured attempt `89a9d78433a0-03368ddd2a45`.

### Disposition

**FAIL (Hold).** Niri latency is above the 50 ms budget, the Xvfb rung failed,
the niri rung is incomplete, and the CI leg of G18 had no run for the measured
revision. Publication of the GPUI release stays blocked. The 2026-12-15
disposition kept a failed change out of the archive. On 2026-12-18 the
maintainer ordered the archive of this change with the failure recorded; the
archive is not a pass. The next requalification needs a new change, a new
candidate and the corrected harness, which scores from the pre-injection clock.
