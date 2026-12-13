# Design

## Context

Start after the renderer and GTK controller checks in stages 1 and 2 pass. `app/bootstrap.rs` currently relies on GApplication, GLib resources and the GTK window lifetime. The existing `ksni` service, process supervisor and workspace writer already run outside the view.

## Goals / Non-Goals

Prove the Linux desktop shell with real windows, isolation, visible state changes and a deterministic controller fixture. Keep normal GTK launches and public artifacts working. No partial production GPUI client, background daemon, automatic renderer fallback, parallel writers or persistence schema changes.

## Decisions

### Select one frontend per process

Keep `crates/ui`, `v2ray-rs-ui` and `v2ray-rs`. Declare shared dependencies at the root. Gate Relm4, `glib-build-tools`, every GResource build call and GTK test module on `gtk-ui`. Gate the measured GPUI pins and control adapter on `gpui-ui`. Build stages 3–4 as follows.

| Cargo selection | Entry point |
| --- | --- |
| Default `gtk-ui,geodata-fetch` | Current GTK application |
| `--no-default-features --features gpui-ui,geodata-fetch` | Stage 3 runs the shell only through a fixture example or integration test. The unfinished production entry fails explicitly without reading profiles. Stage 4 enables the real entry only after parity. |
| Both UI features | Compile and test both adapters. Normal binary runs GTK until promotion and GPUI after promotion. No second main loop. |
| Neither UI feature | Desktop decision library and tests remain usable without a display or toolkit. A graphical invocation reports that a frontend is required. |

The examples and injected services are test-only. Never ship a user-facing switch to replace a service or helper. An optional dependency still enters `Cargo.lock`, audits and all-features CI. Make the accepted toolchain change and all build image changes one reviewable prerequisite. Do not mask failures with an XOR feature check or a skipped display job. Verify the isolated GPUI artifact without GTK packages present.

### Bootstrap and activation

1. Preserve clap output and error codes, profile and override precedence, and early help/version. Resolve paths and read language without settings migration. Call `init_process_locale` before logging, Tokio, GPUI or D-Bus worker threads. Keep `LC_NUMERIC` unchanged.
2. On default paths, probe the existing profile bus name with a bounded call compatible with GApplication's `org.freedesktop.Application.Activate` and object path. Carry activation metadata when available. Skip bus uniqueness for directory overrides. A successful handoff exits 0 before workspace warming or GPU initialization.
3. Otherwise acquire the existing runtime lock. Preserve exit 75 with the holder PID or unknown. Handle confirmed reset before GUI setup. After lock acquisition, register the primary endpoint for default paths and queue activation during startup. Recheck ownership on a race and never create two controllers. A missing bus falls back to the lock. Test both launch orders with GTK in a private bus.
4. Complete platform-specific environment setup before launching worker threads. Keep early bus calls bounded and avoid process-wide environment mutations once workers exist. Use the tested platform path with explicit error handling. A missing display can select headless mode, and an unreachable named display can fail during initialization. [Linux selection rules](https://gpui.rs/docs/platforms/linux/) give Wayland priority over X11 without automatic retry. Trial explicit attachment via `request_windowing` before opening any windows, checking the activation token and inherited Wayland socket. Reject an invisible headless launch in graphical mode.
5. The lock owner alone checks the stamp, warms the workspace, handles recovery and attaches services. Preserve parent-only journal and orphan handling. Establish usable presentation before admitting Connect or autostart. If initialization fails, release the bus name and lock and exit with a useful diagnostic. No implicit restart with another renderer.

Use a small Linux adapter (evaluate `zbus` against the existing dependency graph) instead of embedding GTK's application loop. Preserve `AppProfile::app_id()`, desktop class, per-profile tray identifiers and override suffixes. Embed existing SVG bytes, resolve profile aliases explicitly and honor icon opt-out. Continue pixmap-only tray registration.

### Close, hide and shutdown are different operations

The published 0.3.0 [Linux platform](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui_platform_linux/src/linux/platform.rs#L754-L760) logs and ignores app-level hide and activate. The [application implementation](https://github.com/zed-industries/gpui/blob/531fd5df2f7fb9c6f8406f885c5254dfa5755ba9/crates/gpui/src/app.rs) defaults to last-window exit on Linux and budgets 200 ms for shutdown handlers. Neither behavior can own a proxy session.

- Use `QuitMode::Explicit`. Keep the controller, view drafts, subscriptions and runtime rooted at application lifetime. Keep GPUI entities and focus handles on the foreground thread. Forward typed results from Tokio, invalidate affected entities only, and cancel obsolete view tasks on close.
- Veto immediate close, check tray service and watcher host asynchronously with a timeout, then remove the presentation only if hiding is safe. Track visible, opening, hidden and quitting states. Recheck host loss, newer activation and pending recovery before completing a hide.
- For tray Open, host loss or D-Bus activation, reuse the existing window or await exactly one `open_window` task. Restore drafts, focus and split position. Keep sensitive drafts in memory only, remask their fields and reset preview reveal on recreation. Use window-level activation with the profile app ID. Respect Wayland focus policy. A compositor may request attention instead of granting focus without a recent input serial.
- On a failed reopen, keep the tray retry action available if possible. Without a tray host, retry once after a short delay, expose the error through the existing diagnostic path and retain activation for another attempt. If no draft or failed write needs attention, request orderly shutdown. Never force exit on a failed restore. If cleanup or editing still needs the user, preserve the controller and journal and reopen on renewed activation, host availability or display recovery. Treat an unreachable recovery path as a release blocker.
- Route Quit, SIGINT, SIGTERM and SIGHUP through the existing controller. Wait for save receipts, cleanup and tray shutdown before calling `cx.quit()`. Keep failure recovery interactive. The existing repeated-signal emergency exit remains explicit. Never rely on `on_app_quit` for durable work.

### Match the current layout

Use a single titled header, two upper source choices, a resizable lower log pane and a persistent connection bar. Preferences owns System, Network, Routing, DNS, TUN and Anti-DPI. Keep the health detail, restart reasons, disconnected placeholders, cleanup banner and recent logs. Use a virtualized log tail with selectable text and one update per batch. Do not recreate the old four-tab switcher or hide retained lines after stop. Stage 3 exercises navigation and state with fixtures. Stage 4 fills in all workflows.

`ui-chrome` and `single-connection-management` require Discard, but the GTK banner in `app/mod.rs` only wires Apply & Restart. Keep the contract. Exercise both intents in the fixture, then prove a confirmed, revision-checked restore in stage 4. A restore needs explicit confirmation and protection against concurrent changes.

## Risks / Trade-offs

- A GPUI test context can pass with no visible pixels. Keep deterministic input tests and required real desktop sessions separate. Verify a frame after an action and verify the backend in use.
- Development profile defaults can disable the tray. Explicitly enable it on an isolated fixture and simulate watcher registration independently from actual host presence.
- A new compiler may change unrelated locked dependencies. Review the lock diff, RustSec output and release helper builds before merge.

## Migration Plan

Keep fixture startup separate from the installed entry. Prove the feature matrix in CI and document the selected compiler, dependencies and run commands. Revert the optional adapter and its dependency/toolchain changes together if the matrix fails. The controller and production profile stay usable with GTK.
