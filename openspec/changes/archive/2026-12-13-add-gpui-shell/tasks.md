# Tasks

## 1. Prepare the build

- [x] 1.1 Verify the accepted qualification record and controller trace results. Apply the tested Rust floor and pin consistently across manifests, CI, packaging and contributor docs. Check the GTK workspace and static helper builds before introducing GPUI.
- [x] 1.2 Add the temporary UI features, conditional build script, assets and dependency pins. Check default, GTK-only, GPUI-only and combined builds with `cargo check --locked --workspace --all-targets` and the appropriate feature flags. Inspect the resolved crate identities and audit the lock diff.
- [x] 1.3 Add the fixture-only GPUI entry and CI commands. Verify the default binary remains GTK, `cargo test --locked -p v2ray-rs-ui --lib --no-default-features` runs controller tests, and a GPUI-only build works without GTK build tools and cannot open real profiles at this stage.

## 2. Establish Linux ownership and lifetime

- [x] 2.1 Preserve early CLI and locale order. Run help, version, invalid profile and protected reset cases with no display. Verify EN/RU messages, decimal formatting, icon installation opt-in and unchanged fixture contents on refusal.
- [x] 2.2 Implement profile-scoped activation and locking with disposable bus and XDG fixtures. Test GTK and GPUI as primary in both orders, concurrent starts, independent overrides, missing bus, exit 0 or 75 as appropriate and unchanged secondary stamp.
- [x] 2.3 Implement guarded graphical startup and explicit quit mode. Confirm a required native display produces an interactive frame and a missing display or adapter leaves no listener, owner or service behind.
- [x] 2.4 Wire tray actions and window recreation. Test no host, registered host, watcher loss, concurrent reopen and repeated close/restore. Verify one owner, one window, distinct tray IDs, retained drafts and remasked fields.
- [x] 2.5 Simulate host loss and failed recreation during failed saves and pending cleanup. Verify bounded retries, a diagnostic, retained recovery evidence and successful retry on renewed activation.
- [x] 2.6 Exercise all quit sources with held writes, simulated cleanup failures and delayed success beyond 200 ms. Assert a responsive retry control, a single final exit and clean listener shutdown.

## 3. Render and verify

- [x] 3.1 Render header, source selector, split view, navigation to all six fixture pages, wizard and repair states. Verify keyboard navigation, focus restoration, scaling and screen reader access in both locales.
- [x] 3.2 Bind status, health, pending cleanup, restart and tray actions to shared state. Replay crash, reconnect, direct target, Starting cancellation, recovery, Discard intent and Stopping cases and compare outputs with controller traces.
- [x] 3.3 Add bounded selectable logs. Test overflow, Clear, stopped history and a simultaneous control action during a sustained burst. Compare persisted diagnostic output before and after Clear.
- [x] 3.4 Document the fixture command and run it in required-display CI under X11 and native Wayland. Verify missing display fails, `cargo clippy --locked --workspace --all-targets --all-features -- -D warnings` passes and the existing GTK tests remain green. Include the split view and retained logs in the documentation, and flag the stale GTK-only purpose lines for synchronization at archive.
