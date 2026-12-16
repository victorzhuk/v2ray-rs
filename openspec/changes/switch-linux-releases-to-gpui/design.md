# Design

## Context

Stage 5 follows `port-gpui-workflows`. Reuse the toolchain and dependency revisions accepted in `add-gpui-shell`, the shared controller, and the Linux matrix and budgets from `qualify-gpui-linux`. Test the packaged application against the GTK baseline. A prototype result cannot qualify a release.

## Goals / Non-Goals

Ship one desktop executable per channel with a tested path back to GTK. Preserve the current Linux targets, installer verification, package identities, helper privileges, CLI and persisted formats. Exclude new distribution channels, protocol work, schema changes and runtime frontend switching.

## Decisions

### Separate release promotion from source builds

| Phase | Source default | Additional verification |
| --- | --- | --- |
| Unpublished candidate | `gpui-ui,geodata-fetch` | Keep published GTK `v0.22.1` available. Verify the explicit GTK build separately. |
| First GPUI release | `gpui-ui,geodata-fetch` | Test `--no-default-features --features gtk-ui,geodata-fetch` and compile both features together |
| After observation | `gpui-ui,geodata-fetch` | Continue GTK-only builds and tests on a GTK host and verify GTK-free GPUI packages |

Use the existing `v2ray-rs-ui` target and install it as `v2ray-rs`. A second published binary or automatic fallback could claim the same profile or duplicate session cleanup. Keep packaging tests on single-frontend builds. Combined features only exercise compatibility during development.

### Test each artifact on a clean host

Run the candidate packaging jobs without publication while the last published version remains GTK. Keep the trixie builder and `GLIBC_MAX=2.41` check. Inspect ELF dependencies and test dynamically loaded libraries, fonts, graphics drivers and desktop services on runtime-only hosts. Derive build and runtime package lists from these results. Leave host graphics drivers out of the AppImage. Replace the GTK plugin, theme staging and GTK library assertions in the GPUI path with a verified dependency list and executable helper checks. Keep pinned packaging tools and the verified runtime.

Use the existing desktop entry, installed icon names and compiled gettext catalogs. Test both languages outside the source tree. Preserve the three static tarball helpers and exactly the two existing AppImage helpers. Keep `v2ray-rs-run` out of the image. Exercise each installer with current and previous versions so a downgrade checks the correct host dependencies.

### Bind publication to qualification

The release workflow currently depends on quality and packaging jobs. A tag alone does not establish hardware qualification.
Require the complete passing report for the tagged revision and verify the tested candidate digest against the staged executable.
Record each package digest separately. Reject stale, partial or mismatched evidence before publication.
Exercise this rejection without publishing. A branch dispatch skips publication by design and cannot alone prove the check.

### Require evidence of interaction

Keep the no-display CLI check separate. Run the installed tarball on Debian 13 and the verified AppImage on Ubuntu 24.04 under X11 and a native Wayland compositor with X11 unavailable. Use the qualified renderer setup, record the actual renderer, and exercise the hardware matrix before promotion. Capture a populated window and a visible change after opening Preferences on a synthetic, initialized profile. For the image, signal the extracted `AppRun` directly. Keep the existing 35-second smoke deadline and clean exit requirement. Test tray activation separately with a registered host because the default development profile disables it.

## Risks / Trade-offs

- A working build can fail on the older AppImage host. Keep both compatibility checks blocking. Revisit the build baseline if needed, with any support reduction subject to a separate decision.
- A distribution package may pick a different dependency graph. Check the Arch source build with frozen dependencies in a clean chroot and install the binary recipe from the staged tarball.
- A successful launch can hide a corrupt downgrade. Compare persisted fixture contents and stable IDs, including unchanged entries. Check the lock and session cleanup before switching builds.

## Migration Plan

1. Retain the last shipped GTK version, artifact URLs and digests. Install both versions in separate prefixes. Use a disposable XDG tree, no live subscriptions and one process at a time. Create the fixture with GTK, save edits in GPUI, then reopen and verify it with the original GTK artifact. Never reset the profile to make the test pass.
2. Record the candidate revision, package digests, matrix results and downgrade evidence. If any gate fails, leave the published version unchanged. Verify the existing source default, release jobs, metadata, installers and docs together. Repeat the checks against the actual release revision before publication. Keep the existing GitHub Release then AUR order.
3. Observe the first public GPUI version through the next release candidate review. For a blocking regression, pause rollout, cleanly stop the active session and restore the verified GTK package and its matching helpers using the documented package channel. Preserve the profile and recovery journals. If cleanup is pending, resolve it before switching. Rehearse again after fixes.
4. Keep both Cargo features and the GTK implementation as specified in `retain-gtk-linux-source-build`. Preserve rollback instructions and historical installer checks.
