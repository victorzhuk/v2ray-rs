# GTK reference trial

The replay uses the GTK subscription and log components from the baseline commit. It writes deterministic subscriptions into a disposable store and drives widget updates from the shared trace. The keyed variant changes the latency label for the affected node only. The baseline uses the existing full node refresh. The trial leaves service processes and persistence out of its timed updates.

Run this from the repository root with Bubblewrap, Xvfb, xauth, xprop and D-Bus installed. Set `XVFB_BIN_DIR` if Xvfb and xvfb-run are outside `/usr/bin`.

```bash
trial=openspec/changes/archive/2026-12-18-qualify-gpui-linux/trial/gtk
copy=scratchpad/gtk-reference
bash "$trial/prepare.sh" "$copy"
timeout -k 15s 20m make -C "$copy" build-ui CARGO_FLAGS='--locked --offline --jobs 2'
bash "$trial/stock.sh" "$copy/target/release/v2ray-rs-ui"
timeout -k 15s 12m cargo test --manifest-path "$copy/Cargo.toml" --release --locked --offline -j 2 -p v2ray-rs-ui --lib --no-run
```

Use the test executable printed by Cargo in the next commands.

```bash
bash "$trial/stock.sh" "$binary" baseline
bash "$trial/stock.sh" "$binary" baseline
bash "$trial/stock.sh" "$binary" keyed
```

Expect one passing replay per command. The two baseline `RESULT` lines must agree, and the keyed line must match them. The test checks every final latency label, the complete retained log tail, each control action and the untouched subscription file. The stock smoke checks the X11 window title and PID before testing SIGTERM shutdown.

`TIMING` measures synchronous probe dispatch through widget updates. Elapsed time includes the replay schedule and GTK event processing. A late tick began at least one 10 ms interval after its scheduled time. These measurements cover the private Xvfb run and cannot establish hardware input-to-frame latency.
