# Proposal

## Why

Linux users who build from source need to keep the GTK frontend after GPUI promotion. A previous GTK release can restore an installation, but it cannot run current code.

## What Changes

- Keep GTK views, Relm4, GTK resources and the existing Cargo features in the source tree.
- Keep GTK build and test coverage in CI. Document the GTK selection flags alongside the default build.
- Ship a single GPUI frontend per Linux package after qualification. Preserve the verified GTK rollback artifacts and historical installer checks.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `release-packaging` gains a permanent Linux GTK source build requirement.

## Impact

This covers the UI crate, its optional dependencies, CI and build documentation. Package identities, profile formats and session ownership stay unchanged.
