# Tasks

Use the approved annex for each ID. Run its red and green checks unless the annex specifies different evidence. Record the commit SHA and check name with the disposition. For a refuted or skipped ID, record the reason instead. Run each wave's gate before continuing.

## 1. Wave 1: Core and release scripts

### Core persistence (Annex B)

- [ ] 1.1 CP-01: Return success with a warning if directory sync fails after rename.
- [ ] 1.2 CP-02: Preserve legacy files when relocation paths alias.
- [ ] 1.3 CP-03: Validate and publish each geodata set together.
- [ ] 1.4 CP-10: Tighten mode to `0600` for existing logs and relocated generated configs.
- [ ] 1.5 CP-04: Preserve legacy identity references while subscriptions are unreadable.
- [ ] 1.6 CP-05: Reject duplicate rule IDs and validate all preset rules before mutation. Migrate every caller in the same commit.
- [ ] 1.7 CP-06: Publish routing edits only after the write commits.
- [ ] 1.8 CP-07: Validate active settings before every save.
- [ ] 1.9 CP-08: Let new URL feeds inherit the global update interval.
- [ ] 1.10 CP-09: Include version-probe output draining within the probe deadline.
- [ ] 1.11 CP-11: Flatten and cap backend log records. Export `MAX_RECORD_BYTES`.
- [ ] 1.12 CP-14: Index node membership for via-node resolution. Add `ConnectionPlanner::preview_candidate`.
- [ ] 1.13 CP-15: Skip writes of unchanged routing and latency snapshots.
- [x] 1.14 CP-16: Refuted in Annex B. No separate fix.

### Core configuration (Annex C, including the security addendum)

- [ ] 1.15 CC-01: Reject legacy H2 on Xray. Skip unsupported candidates in probe batches.
- [ ] 1.16 CC-13: Reject DNS server port zero.
- [ ] 1.17 CC-12: Tighten rule validators after CP-05.
- [ ] 1.18 CC-11: Validate node fields before backend emission. Do not include any field value in validation errors.
- [ ] 1.19 CC-10: Redact credentials in previews and diagnostics. Redact headers under any key name. Do not fall back to raw text on redaction parse failure.
- [ ] 1.20 CC-04: Select the split-horizon server by identity.
- [ ] 1.21 CC-03: Resolve Xray excluded domains through a direct scope.
- [ ] 1.22 CC-05: Honor explicit DNS detours outside Xray TUN or report unsupported dispatch.
- [ ] 1.23 CC-06: Keep bang GeoSite categories and report unrepresentable rules. Use the canonical tag contract from CP-03.
- [ ] 1.24 CC-07: Enable SOCKS and HTTP sniffing when protocol rules require it.
- [ ] 1.25 CC-08: Treat matcher-prefixed keywords literally.
- [ ] 1.26 CC-09: Reject unsupported V2Fly TLS fingerprints instead of emitting them.
- [ ] 1.27 CC-02: Give the sing-box derived DNS path a direct dial-time resolver.
- [ ] 1.28 CC-14: Confirm the access-log behavior before editing. If confirmed, send access logs to the captured stream.

### Release scripts (Annex D)

- [ ] 1.29 RL-01: Make the AUR workflow callable only.
- [ ] 1.30 RL-02: Self-check the staged AppImage before modifying the prefix.
- [ ] 1.31 RL-07: Encode the AppImage launcher path as a single desktop-entry argument.
- [ ] 1.32 RL-05: Accept tagged versions and historical GTK hosts with runtime dependencies only.
- [ ] 1.33 RL-06: Validate both recipes before stamping release checksums.
- [ ] 1.34 RL-03: Verify rendered interaction and translated text in smoke checks.
- [ ] 1.35 RL-04: Smoke the installed AppImage and each installed Arch package.
- [x] 1.36 RL-08: Out of scope. No in-scope release edit touches its functions.

## 2. Wave 2: Privileged helpers, process, and subscription

### Privileged helpers and anti-DPI (Annex E)

- [ ] 2.1 PV-01: Bind device adoption to the live reservation. Preserve the same-UID residual in the design.
- [ ] 2.2 PV-02: Validate all netctl arguments before opening netlink.
- [ ] 2.3 PV-03: Refuse cleanup under a live foreign controller. Share controller identity verification with PV-07.
- [ ] 2.4 PV-04: Harden the bypass run wrapper.
- [ ] 2.5 PV-05: Trust only protected helper locations. Confirm the condition for edit 6 and record its disposition.
- [ ] 2.6 PV-06: Make the instance lock private and safe to preserve during reset.
- [ ] 2.7 PV-07: Harden PID file reads and orphan signals.
- [ ] 2.8 AD-01: Release installed rules on every engine exit. Confirm the condition for edit 4 and record its disposition.
- [ ] 2.9 AD-02: Bound and validate hostlist inputs.
- [ ] 2.10 AD-03: Ignore unknown inbound packets and evict flows in one pass.
- [ ] 2.11 PR-AD: Remove owned rules after unverified engine exit. Update teardown and the cleanup gate in one commit.

### Process and tray (Annex F)

- [ ] 2.12 PR-01: Preserve the replacement PID record across failover.
- [ ] 2.13 PR-02: Bound stop escalation and require confirmed child exit.
- [ ] 2.14 PR-03: End failover early only on a classified host-wide failure.
- [ ] 2.15 PR-10: Retain only the newest matches in the DNS failure window.
- [ ] 2.16 PR-11: Deliver log batches through a bounded lossy lane. Migrate both UI receivers and runner tests in the same commit.
- [ ] 2.17 PR-04: Give Stop priority over respawn and terminal give-up.
- [ ] 2.18 PR-05: Cap failed relaunches within one recovery episode.
- [ ] 2.19 PR-06: Bound the host-tools lookup and honor Stop.
- [ ] 2.20 PR-07: Reject ordinary Start on a live manager.
- [ ] 2.21 PR-08: Publish `Running` only while the owned child is alive.
- [ ] 2.22 PR-09: Move notification delivery off the awaited runtime.
- [ ] 2.23 PR-12: Batch backend log file writes.
- [ ] 2.24 PR-13: Keep node addresses out of info logs.
- [ ] 2.25 PR-14: Abort undrained log readers on cancellation. Land after PR-01, PR-02, and PR-AD.

### Subscription (Annex G)

- [ ] 2.26 SB-01: Bound lines, retained failures, and imported collections. Migrate every decoder and result caller in the same commit.
- [ ] 2.27 SB-04: Reject prohibited resolver literals and `+local` DNS schemes. Check the bundle fixture.
- [ ] 2.28 SB-09: Drop empty ALPN tokens at parse time. Check the bundle fixture.
- [ ] 2.29 SB-02: Index exact connection identity during reconciliation.
- [ ] 2.30 SB-03: Require absolute file sources and bound raw excerpts. Migrate the UI fixtures in the same commit.
- [ ] 2.31 SB-05: Refuse Xray directives as domain keywords.
- [ ] 2.32 SB-07: Bound every observatory RPC and retry by the deadline.
- [ ] 2.33 SB-06: Hold the probe slot until reap. Land after the process slice updates `ProbeRunner::stop`.
- [ ] 2.34 SB-08: Allocate probe ports in one bind batch. Include this in the first SB-06 or SB-07 commit that edits `run_probe_batch`. Otherwise record it as skipped. Verify with `make test-subscription`.

Run privileged network namespace cases in CI only.

## 3. Wave 3: GPUI controller and view (Annex H)

- [ ] 3.1 UI-23: Cap application file log records at 16 KiB.
- [ ] 3.2 UI-07: Preserve the instance lock and its ancestors during reset.
- [ ] 3.3 UI-15: Allow geodata auto-update for a usable backend found on `PATH`.
- [ ] 3.4 UI-16: Carry the health failover budget across replacement sessions.
- [ ] 3.5 UI-08: Block ordinary saves over routing JSON that failed to load.
- [ ] 3.6 UI-12: Restore discarded edits through the writer. Use `diverges_from` for the banner.
- [ ] 3.7 UI-18: Decode import links through `desktop::decode_import_link`.
- [ ] 3.8 UI-17: Evaluate prerequisites through `desktop::check_connect_prerequisites`.
- [ ] 3.9 UI-09: Return the committed collection with each successful receipt.
- [ ] 3.10 UI-03: Gate all Connect paths until startup recovery resolves.
- [ ] 3.11 UI-04: Submit Preferences edits in order and reconcile from receipts.
- [ ] 3.12 UI-05: Apply a subscription refresh to the latest matching source.
- [ ] 3.13 UI-06: Route quit and recovery outcomes through the controller.
- [ ] 3.14 UI-01: Send all ordinary exit paths through one quit action.
- [ ] 3.15 UI-02: Stop the current generation before Apply & Restart starts another.
- [ ] 3.16 UI-10: Retry activation on lock contention and forward the activation token through `platform::acquire_lock_or_activate`.
- [ ] 3.17 UI-11: Hold the instance lock until runtime shutdown completes.
- [ ] 3.18 UI-13: Retain a bounded log view. Coalesce activation and bound the subscription ticker lifecycle.
- [ ] 3.19 UI-14: Reject obsolete probe samples and report persistence failures.
- [ ] 3.20 UI-19: Validate the Real Delay URL before saving.
- [ ] 3.21 UI-21: Cache list work by input revision. Apply UI-24 in this commit.
- [ ] 3.22 UI-24: Apply the edit-bar filter inside UI-21. Verify through the UI-21 check.
- [ ] 3.23 UI-22: Bound pending writes and skip superseded latency transactions.
- [ ] 3.24 UI-20: Plan one preview candidate.

Adopt the earlier geodata, recovery, bypass, lock, atomic-write, and log contracts. Add the GTK Connect barrier variants only if the shared admission gate does not already cover the recovery case. Leave UI-25 and UI-26 out of scope.

## 4. Wave 4: GTK frontend (Annex I)

If `DnsServerConfig` lacks `PartialEq`, add it in the first wave commit for GT-06. Then follow Annex I order. Use the CI Xvfb job for GT-05, GT-08, and the handler part of GT-07.

- [ ] 4.1 GT-01: Defer Connect during config regeneration. Preserve the active launch file.
- [ ] 4.2 GT-02: Flush accepted edits before Connect and rebuild the plan from committed inputs.
- [ ] 4.3 GT-03: Reconcile subscription rows from the committed snapshot.
- [ ] 4.4 GT-04: Finish onboarding only after a durable import or explicit Skip.
- [ ] 4.5 GT-06: Compare the original DNS server before save. Report stale saves as conflicts.
- [ ] 4.6 GT-07: Enable DNS through the validated mutation.
- [ ] 4.7 GT-08: Reset the preview buffer and reveal state when the path changes.
- [ ] 4.8 GT-05: Require a verified backend before the wizard advances.
- [ ] 4.9 GT-09: Adopt deadline-bound tray notifications. Finish runtime shutdown before dropping the runtime.
- [ ] 4.10 GT-10: Adopt shared preflight, import decoding, startup recovery, and lock activation.

## 5. Waves 5 and 6: Integration and documentation

Finish the Wave 5 local gates and record green CI for the pushed SHA before documentation lands.

- [ ] 5.1 Rebuild both module maps and correct stale docs, README, and the `0.23.0` changelog. Verify against the source and landed changes. Run the strict change check and record the docs commits.

## 6. Wave 7: Requalification

- [ ] 6.1 Requalify the exact final candidate after docs land. Record 19 passing gates, the qualified report, and the passing non-publishing rehearsal.

## 7. Wave 8: Publication

- [ ] 7.1 Publish the annotated `v0.23.0` tag. Verify the tag run, public assets, release flags, and both AUR versions.

## 8. Wave 9: Archive readiness

- [ ] 8.1 Verify upgrade and rollback from the published artifacts. Record both linked task results. Fix the archive-relative links and verify all three changes are ready to archive.

## Workflow follow-up

- Merge each delta into the main specs and run the full strict check. Archive `release-audit-fixes`, `switch-linux-releases-to-gpui`, and `retain-gtk-linux-source-build` in that order, in separate commits.
