# Design

## Context

The UI crate already selects the frontend at compile time. Keep that choice across releases, including after the first GPUI release review.

## Goals / Non-Goals

Support GTK source builds from the current revision. Keep one installed desktop command per channel. Exclude runtime switching, automatic fallback and separate GTK release packages.

## Decisions

### Select GTK explicitly

On a host with GTK4 and libadwaita development files, build from the workspace root.

```sh
cargo build --locked --release -p v2ray-rs-ui --no-default-features --features gtk-ui,geodata-fetch
```

Disabling defaults excludes GPUI after promotion. Explicitly enable geodata fetching to preserve standard behavior. The resulting `v2ray-rs-ui` executable starts GTK. Enabling both features selects GPUI at startup, so an all-features check alone cannot verify GTK selection.

### Keep dependencies separate

Keep Relm4 and the GResource build step behind `gtk-ui`. Run GTK checks and tests on a GTK-capable host. Verify the promoted default and its packages on a GTK-free host.

## Risks / Trade-offs

Shared changes can break the optional frontend. Keep its CI checks and a documented build command. A current GTK build cannot prove downgrade compatibility with the last published GTK version.

## Migration Plan

Verify the source build independently of release promotion. Continue to use the versioned GTK artifact for rollback rehearsals. Keep the same source build checks after the observation window.
