# Proposal

## Why

A failed save can replace data without updating visible state, and startup, restart, and quit can race persistence or session teardown. Unchecked inputs can reach a backend or privileged helper, and existing package checks miss some installed launch paths.

## What Changes

- Make persistence outcomes consistent with installed bytes. Preserve unreadable data and validate imports before publication.
- Serialize connection starts, restart, recovery, and ordinary exit. Bound probes, child shutdown, and log delivery.
- Share connection prerequisites and import-link decoding across GPUI and GTK.
- Validate privileged operations before mutation. Bind recovery to verified session ownership.
- Require installed graphical checks before publication. Keep historical installers compatible.
- Correct the architecture maps and complete the v0.23.0 changelog.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `app-persistence`, `runtime-profiles`, `subscription-update`, `routing-rules`, `dns-configuration`, `config-generator`, `proxy-node-models`, `geodata-management`, `config-preview`, and `diagnostic-logs`: validate inputs and preserve committed data.
- `connection-auto-resolve`, `connection-health`, `process-lifecycle`, `tun-mode`, `tun-process-bypass`, `antidpi-engine-correctness`, `antidpi-integration`, `backend-detection`, `observatory-real-delay`, and `real-delay-latency-test`: verify ownership, sequence teardown, and bound background work.
- `workspace-architecture`, `onboarding-wizard`, `dns-preferences-ui`, `ui-chrome`, `ui-lists`, `system-tray`, and `release-packaging`: reconcile both frontends and qualify installed packages.

## Impact

Core, subscription, process, desktop, helpers, installers, and release jobs change. GPUI stays the packaged frontend. GTK stays available from source. A journal forged by the same UID remains possible until a privileged broker exists.
