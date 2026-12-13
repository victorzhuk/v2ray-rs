# Proposal

## Why

A working GPUI view is only useful if it can observe a session, remain responsive under load and return from the tray on Linux. Those behaviors can be tested before the client can edit a real profile.

## What Changes

- Add a compile-time GPUI preview driven by fixtures and the shared controller. Keep GTK as the normal build and published application.
- Exercise profile activation, tray recovery, translated controls, cleanup, status and retained logs through disposable desktop sessions.
- Replace stale four-tab and empty-on-stop contracts with the split layout and retained history used today. Keep the existing restart and cleanup obligations.
- **BREAKING** for contributors if required by the accepted dependency set. Change the Rust build floor and CI pins together before enabling workspace GPUI builds.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `main-window` covers the split surface, preferences navigation, recovery actions and accessible controls.
- `ui-chrome` defines navigation and restart feedback independently of Adwaita.
- `ui-statusbar-logs` specifies state actions and bounded, readable history.
- `system-tray` covers restoring a hidden window and losing the host.
- `runtime-profiles` covers activation and lock handling across frontend builds.
- `release-packaging` ties the documented Rust floor to the tested manifest and CI pins.

## Impact

Stage 3 of 5 requires a passing `qualify-gpui-linux` report and completed `extract-desktop-controller`. Changes affect `crates/ui`, Cargo resolution, toolchain, CI and build documentation. No production GPUI session or release switch.
