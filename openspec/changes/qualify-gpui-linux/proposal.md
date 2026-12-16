# Proposal

## Why

The Linux client could benefit from virtualized lists and independent rendering of busy logs. A framework switch also puts input, GPU compatibility, desktop integration and the build floor at risk, with a failed hardware latency check on the full application.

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

The original stage 1 trial is historical. The remaining work covers full application qualification and its evidence.
The [recorded failure](qualification.md#final-qualification-2026-12-15) blocks release promotion.
Keep each attempt separate. A completed report does not qualify the candidate. No production profile access, privileged operations, workspace lockfile changes or package changes. See [the decision record and rollout order](design.md).
