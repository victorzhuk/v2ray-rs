# Tasks

Use the approved annex for each ID. Run its red and green checks unless the annex specifies different evidence. Record the commit SHA and check name with the disposition. For a refuted or skipped ID, record the reason instead. Run each wave's gate before continuing.

## 1. Wave 1: Core and release scripts

### Core persistence (Annex B)

- [x] 1.1 CP-01: Return success with a warning if directory sync fails after rename. `ca45fc37b9` - `atomic_write_returns_ok_when_parent_dir_is_not_readable`, `write_returns_ok_when_parent_dir_is_not_readable`.
- [x] 1.2 CP-02: Preserve legacy files when relocation paths alias. `f034a1d512` - `relocate_legacy_dir_keeps_files_when_paths_alias`.
- [x] 1.3 CP-03: Validate and publish each geodata set together. `44e469a6ba` - `publish_geodata_rejects_invalid_file_and_installs_nothing`.
- [x] 1.4 CP-10: Tighten mode to `0600` for existing logs and relocated generated configs. `60c67038f5` - `open_tightens_existing_log_to_0600`, `relocation_tightens_moved_file_to_0600`.
- [x] 1.5 CP-04: Preserve legacy identity references while subscriptions are unreadable. `63d788ed6a` - `load_settings_keeps_legacy_last_success_when_subscriptions_are_unreadable`, `load_latency_snapshot_keeps_legacy_samples_when_subscriptions_are_unreadable`.
- [x] 1.6 CP-05: Reject duplicate rule IDs and validate all preset rules before mutation. Migrate every caller in the same commit. `8b86a008e9` - `load_routing_rules_rejects_duplicate_ids`.
- [x] 1.7 CP-06: Publish routing edits only after the write commits. `9c1b4ee6e9` - `add_rule_keeps_rules_when_the_write_fails`.
- [x] 1.8 CP-07: Validate active settings before every save. `9f90656ca4` - `save_settings_rejects_equal_proxy_ports`, `save_settings_rejects_ipv6_cidr_in_tun_address_v4`.
- [x] 1.9 CP-08: Let new URL feeds inherit the global update interval. `865881b062` - `new_url_subscription_inherits_the_global_interval`.
- [x] 1.10 CP-09: Include version-probe output draining within the probe deadline. `df8c4acbd1` - `join_drain_times_out_on_an_open_pipe`.
- [x] 1.11 CP-11: Flatten and cap backend log records. Export `MAX_RECORD_BYTES`. `3b96a75ab4` - `append_line_flattens_and_caps_a_record`, `push_flattens_and_caps_a_record`.
- [x] 1.12 CP-14: Index node membership for via-node resolution. Add `ConnectionPlanner::preview_candidate`. `7fd69d9f98` - `resolve::` (25 passed).
- [x] 1.13 CP-15: Skip writes of unchanged routing and latency snapshots. `d4c6da6877` - `save_routing_rules_skips_an_unchanged_set`, `save_latency_snapshot_skips_an_unchanged_snapshot`.
- [x] 1.14 CP-16: Refuted in Annex B. No separate fix.

### Core configuration (Annex C, including the security addendum)

- [x] 1.15 CC-01: Reject legacy H2 on Xray. Skip unsupported candidates in probe batches. `771dace` - `xray_refuses_h2_transport_node`, `xray_probe_omits_h2_candidates`.
- [x] 1.16 CC-13: Reject DNS server port zero. `f74f01b` - `validate_rejects_zero_port`.
- [x] 1.17 CC-12: Tighten rule validators after CP-05. `db5f041` - `rejects_empty_and_non_ldh_labels`, `port_range_start_zero_rejected`, `rejects_control_characters`.
- [x] 1.18 CC-11: Validate node fields before backend emission. Do not include any field value in validation errors. `12bcedd` - `validate_rejects_backend_breaking_values`, `xray_probe_skips_invalid_nodes`.
- [x] 1.19 CC-10: Redact credentials in previews and diagnostics. Redact headers under any key name. Do not fall back to raw text on redaction parse failure. `f39c4bebed` - `debug_hides_header_values_and_short_id`, `config::redact`.
- [x] 1.20 CC-04: Select the split-horizon server by identity. `c4beb8bd87` - `xray_excluded_scope_targets_the_direct_server`.
- [x] 1.21 CC-03: Resolve Xray excluded domains through a direct scope. Without a direct resolver, excluded names use the selected resolver outside the tunnel. `8255243e9b` - `xray_excluded_domains_get_direct_scope_without_direct_resolver`.
- [x] 1.22 CC-05: Honor explicit DNS detours outside Xray TUN or report unsupported dispatch. Direct queries now leave V2Ray and Xray outside the tunnel. `618161c6ca` - `v2ray_direct_dns_detour_applies_without_tun`.
- [x] 1.23 CC-06: Keep bang GeoSite categories and report unrepresentable rules. Use the canonical tag contract from CP-03. `5efc054` - `singbox_keeps_bang_geosite_rules`.
- [x] 1.24 CC-07: Enable SOCKS and HTTP sniffing when protocol rules require it. `547a58c` - `protocol_rule_enables_sniffing_on_socks_and_http`.
- [x] 1.25 CC-08: Treat matcher-prefixed keywords literally. `1512c51` - `keyword_with_matcher_prefix_stays_literal`.
- [x] 1.26 CC-09: Warn and omit unsupported V2Fly TLS fingerprints without rejecting the node. `96036f0` - `v2ray_omits_ignored_tls_fingerprint`.
- [x] 1.27 CC-02: Give the sing-box derived DNS path a direct dial-time resolver. The existing bootstrap resolver sees the unpinned proxy hostname directly. `c13a6ed` - `derived_tun_dns_pins_unpinned_hostname_dial`.
- [x] 1.28 CC-14: Refuted. The loopback SOCKS check found no `access.log` and counted 9 Xray and 10 V2Ray matching lines on stdout.

### Release scripts (Annex D)

- [x] 1.29 RL-01: Make the AUR workflow callable only. `6685d7ccc0` - `release-gating`.
- [x] 1.30 RL-02: Self-check the staged AppImage before modifying the prefix. `2363a86` - `appimage-selfcheck-fails-before-install`.
- [ ] 1.31 RL-07: Encode the AppImage launcher path as a single desktop-entry argument. `7f0f84a`, `c3faaa9` - `appimage-launcher-special-prefix`, `appimage-launcher-escapes`. Blocked for `%`: desktop validation requires `%%`, but GLib 2.90.2 checks the doubled path before expansion. Decide whether to reject these prefixes before installation or change the launcher contract.
- [x] 1.32 RL-05: Accept tagged versions and historical GTK hosts with runtime dependencies only. `b60e65e` - `tar-gtk-runtime-without-dev-metadata`, `appimage-version-v-prefix-uses-baked-digest`.
- [x] 1.33 RL-06: Validate both recipes before stamping release checksums. `a3ac5e8` - `stamp-bad-source-recipe-leaves-bin-untouched`, `parity-space-in-root`.
- [ ] 1.34 RL-03: Verify rendered interaction and translated text in smoke checks. Blocked: can the release workflow run on a temporary branch before the first master push?
- [x] 1.35 RL-04: Smoke the installed AppImage and each installed Arch package. `b51f7ed` - `release-gating`. Installed package execution awaits the release workflow.
- [x] 1.36 RL-08: Out of scope. No in-scope release edit touches its functions.

### Wave 1 verification

- `make fmt`, `make clippy`, `make test-core`, `make test-installers`, and `make test-qualification` passed. The installed AppImage and Arch package smoke checks still require CI. The GTK preset dialog passed compilation only.
- Path and file protections: `83e050e`, `fe1458c`, `632ce90`, `d29c8d8` cover aliasing and unchanged writes. `9d5925e`, `6c7cac4`, `6f89aeb` cover all retained log generations. `e0d1c04`, `7ee9eb4` bound plain UTF-8 records and their retained allocations.
- Routing: `a9c5a57` rejects duplicate IDs before saving. `bcef4f1`, `52f7b4c` preserve first-match behavior. `5bb7b2a` reports preset errors in GTK.
- Backend behavior: `c0a5798` checks GeoSite scope. `55b6069`, `9767729` cover terminal Xray exclusions, V2Fly sniffing without destination overrides, and literal Unicode keywords.
- Preview and diagnostics: `782c9d2`, `d02645b`, `fadafd7`, `23d6ef4` cover validation and masking, including bare URLs in DNS server arrays.
- Packaging: `65b5ad6` checks partial GTK metadata with real pkgconf. `f420784` passed a synthetic AppRun shutdown test, not an installed GUI run.
- Low findings: an extra `SKIP` token can fail validation after both staged recipes change. Legacy preset and relocation paths can follow symlinks. Local geodata indexing lacks a size bound and accepts unchecked protobuf tags.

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
