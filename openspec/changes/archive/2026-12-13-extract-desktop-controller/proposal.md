# Proposal

## Why

The Relm4 application owns save ordering, reconnects, cleanup and quit decisions alongside widgets. A second implementation of those decisions could lose edits or leave a backend running after the window closes.

## What Changes

- Separate plain Rust desktop state, commands and effects from widget state inside `crates/ui`. Keep the current GTK interface as the first adapter.
- Reuse the existing supervisor, workspace writer and tray service. Exercise races without a display and keep the GTK integration tests as a behavioral reference.
- Make the non-blocking stop guarantee explicit for any UI thread.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `workspace-architecture` defines one desktop controller shared across renderers, including persistence and event delivery.
- `process-lifecycle` extends the repeated-stop scenario to any frontend.

## Impact

Stage 2 of 5 can proceed on GTK while `qualify-gpui-linux` is on hold. The GPUI shell, migration and release switch remain gated. Confined to the existing nine crates. No GUI dependency additions, user-facing changes, schema migrations, new service or helper protocol.
