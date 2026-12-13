# Proposal

## Why

The shell becomes a usable replacement only when the full set of editing, probing and recovery workflows passes the same tests as GTK. Settings, list identity and asynchronous dialog failures are especially easy to regress.

## What Changes

- Port onboarding, subscription and manual node management, previews, all six Preferences pages and connected edits to the opt-in GPUI build.
- Specify toolkit-independent control behavior, stable row identity, input validation, isolated preview requests and accessible reorder actions.
- Require parity checks before enabling the real GPUI entry point. Keep GTK as the default until distribution checks pass.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `ui-lists` covers expansion, keyed updates, row actions and wizard controls.
- `ui-drag-and-drop` covers stable targets, invalid drops and keyboard moves.
- `network-preferences-ui` preserves apply and validation behavior without Adwaita.
- `dns-preferences-ui` separates user edits from programmatic updates.
- `tun-preferences-ui` preserves parsing, background probes and rollback without GTK.
- `config-preview` scopes reveal and asynchronous reads to the active document.

## Impact

Stage 4 of 5 requires `add-gpui-shell`. Existing domain models, files, service APIs, helpers and default distribution remain unchanged. The parity matrix in [design.md](design.md) includes unchanged capabilities that still need end-to-end coverage.
