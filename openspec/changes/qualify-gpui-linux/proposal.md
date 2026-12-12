# Proposal

## Why

The Linux client could benefit from virtualized lists and independent rendering of busy logs. A framework switch also puts input, GPU compatibility, desktop integration and the build floor at risk, with no measured improvement yet.

## What Changes

- Compare a disposable standalone GPUI harness against the shipped GTK interface on the same hosts and synthetic profiles. Keep the harness outside the Cargo workspace and release artifacts.
- Verify a reproducible Rust and component combination, editable controls, screen reader support, tray recovery and real frames on Wayland and X11.
- Record a pass, hold or reject decision, including measurements, failures and the cost of maintaining the required controls. A failed trial is a valid result.

## Capabilities

### New Capabilities

- `linux-renderer-compatibility` covers the evidence required before adopting or upgrading a desktop renderer.

### Modified Capabilities

None.

## Impact

Stage 1 of 5. Only the trial and its evidence are in scope. No production profile access, privileged operations, workspace lockfile changes or package changes. See [the decision record and rollout order](design.md).
