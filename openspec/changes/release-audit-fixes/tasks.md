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
- [x] 1.31 RL-07: Encode the AppImage launcher path as a single desktop-entry argument. `7f0f84a`, `c3faaa9`, `627b357` - `appimage-launcher-special-prefix`, `appimage-launcher-escapes`, `appimage-desktop-direct`, `appimage-launcher-glib`. Desktop validation and headless GLib launch verified the exact path and URL, including a prefix containing both `%` and `=`.
- [x] 1.32 RL-05: Accept tagged versions and historical GTK hosts with runtime dependencies only. `b60e65e` - `tar-gtk-runtime-without-dev-metadata`, `appimage-version-v-prefix-uses-baked-digest`.
- [x] 1.33 RL-06: Validate both recipes before stamping release checksums. `a3ac5e8` - `stamp-bad-source-recipe-leaves-bin-untouched`, `parity-space-in-root`.
- [x] 1.34 RL-03: Verify rendered interaction and translated text in smoke checks. `ab825c3`, Release run `51644936611`: installed Debian 13 tarball and Ubuntu 24.04 AppImage passed X11 and native Wayland. Both packages changed 3,014,451 and 3,766,409 pixels on `Ctrl+,` respectively. English and Russian frames differed by 52,883 and 52,887 pixels.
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

- [x] 2.1 PV-01: Bind device adoption to the live reservation. `1dd5fd9` - `attach_refuses_a_device_older_than_the_reservation`. The privileged case compiled but did not run. Same-UID journal forgery remains possible.
- [x] 2.2 PV-02: Validate all netctl arguments before opening netlink. `5634879` - `tun_address_requires_the_requested_family`, `tun_address_refuses_non_unicast_addresses`, `bypass_uid_other_than_the_bypass_account_is_refused`.
- [x] 2.3 PV-03: Refuse cleanup under a live foreign controller. `7019115` - `controller_gate_refuses_only_a_live_foreign_controller`.
- [x] 2.4 PV-04: Harden the bypass run wrapper. `773ac82` - `command_argv_rejects_a_relative_path`, `sanitize_env_drops_unknown_lc_names`. The descriptor failure and working directory changes lack runtime evidence.
- [x] 2.5 PV-05: Trust only protected helper locations. `7e1b34c`, `c7ab162` - `path_lookup_uses_absolute_entries_only`, `elevated_script_sets_umask_before_creating_the_destination`, `getcap_prefixes_only_leading_dash_operands`. Edit 6 applied: `pinned_source` compares the open file's `(dev, ino)` with `symlink_metadata`, and both script `id` calls pass `--`. Installed `getcap` rejects `--`, so dash-leading paths receive a literal `./` prefix.
- [x] 2.6 PV-06: Make the instance lock private and safe to preserve during reset. `543be00` - `lock_file_is_owner_only_and_not_a_symlink`, `acquire_refuses_a_symlinked_lock_file`, `acquire_refuses_a_group_writable_runtime_dir`, `reset_keeps_the_held_lock_files`.
- [x] 2.7 PV-07: Harden PID file reads and orphan signals. `db1ec72`, `c43c32e` - `read_refuses_a_symlinked_pid_file`, `read_refuses_an_oversized_pid_file`, `record_of_another_user_is_never_signaled`, `process_uid_matches_the_real_uid_of_this_process`, `controller_alive_matches_recorded_start_ticks`.
- [x] 2.8 AD-01: Release installed rules on every engine exit. `20a080f` - `make test-antidpi` passed without privileges. Signal and rule removal behavior still needs privileged execution. Edit 4 applied: `nfq::Queue::unbind` exists in `nfq` 0.2.6.
- [x] 2.9 AD-02: Bound and validate hostlist inputs. `291b924`, `72509ff` - `hostlist_accepts_10000_distinct_domains`, `hostlist_rejects_more_than_10000_entries`, `inline_domains_refuse_129_entries`, `hostlist_rejects_an_overlong_line`, `hostlist_rejects_a_line_that_is_not_a_domain`.
- [x] 2.10 AD-03: Ignore unknown inbound packets and evict flows in one pass. `0c118eb` - `inbound_packet_without_an_outbound_flow_creates_no_flow`, `outbound_syn_creates_the_flow_a_reply_updates`, `eviction_pivot_is_the_nth_oldest`.
- [x] 2.11 PR-AD: Remove owned rules after unverified engine exit. `48d89b5` - `teardown_removes_rules_after_an_unverified_exit`, `teardown_keeps_gate_when_unverified_rule_removal_fails`. Teardown clears the gate on success. The launch check still refuses a pending cleanup.

### Process and tray (Annex F)

- [x] 2.12 PR-01: Preserve the replacement PID record across failover. `5618c48` - `failover_keeps_the_replacement_pid_record` compares the stored PID with the replacement process. The shell fixture becomes `sleep`, so orphan detection cannot verify the backend executable.
- [x] 2.13 PR-02: Bound stop escalation and require confirmed child exit. `ee3d3ce403` - `stop_retries_from_error_while_the_child_is_alive`. Escalation timeout has no deterministic unprivileged test.
- [x] 2.14 PR-03: End failover early only on a classified host-wide failure. `8356dfa` - `untried_candidate_runs_after_two_matching_failures`, `host_wide_failure_ends_failover_after_one_candidate`.
- [x] 2.15 PR-10: Retain only the newest matches in the DNS failure window. `bd1e450` - `dns_window_keeps_only_the_newest_matching_lines`.
- [x] 2.16 PR-11: Deliver log batches through a bounded lossy lane. `4fd58c0624` - `full_log_lane_drops_batches_and_reports_the_count`, `receiver_drains_terminal_event_and_final_logs_after_senders_drop`. Both UI receivers and runner tests migrated; receiver drains both lanes to closure, prioritizing control.
- [x] 2.17 PR-04: Give Stop priority over respawn and terminal give-up. `3945b8a` - `stop_queued_before_an_empty_cleanup_tail_reports_stopped`.
- [x] 2.18 PR-05: Cap failed relaunches within one recovery episode. `207ef2a` - `slow_relaunch_failures_end_the_episode`.
- [x] 2.19 PR-06: Bound the host-tools lookup and honor Stop. `d4a6b29` - `host_lookup_yields_to_a_queued_stop`, `host_lookup_times_out`.
- [x] 2.20 PR-07: Reject ordinary Start on a live manager. `c3582ee` - `second_start_on_a_running_manager_is_rejected`.
- [x] 2.21 PR-08: Publish `Running` only while the owned child is alive. `44919fb` - `publish_running_rejects_an_exited_child`.
- [x] 2.22 PR-09: Move notification delivery off the awaited runtime. `52768b7` - `make test-tray` passed 17 tests with no desktop session.
- [x] 2.23 PR-12: Batch backend log file writes. `7a10304` - `make test-process` passed; guards `backend_log_captures_all_lines_under_load`, `session_record_precedes_spawn`, `startup_failure_writes_one_session_and_no_crash`.
- [x] 2.24 PR-13: Keep node addresses out of info logs. `75ef8be` - `info_log_names_an_unremarked_candidate_by_placeholder`; targeted failover tests pass.
- [x] 2.25 PR-14: Abort undrained log readers on cancellation. `d2a5a4a` - `cancelled_exit_drain_aborts_the_remaining_readers`. Both the awaited reader and queued handles abort on cancellation.

### Subscription (Annex G)

- [x] 2.26 SB-01: Bound lines, retained failures, and imported collections. `29bb352` - `uri_list_over_line_cap_is_rejected`, `failures_over_record_cap_are_summarized`, `routing_rules_over_cap_drops_profile_rules`, `dns_collections_over_cap_drop_dns_profile`, `skipped_entries_over_cap_are_summarized`, `decode_refuses_more_lines_than_cap`.
- [x] 2.27 SB-04: Reject prohibited resolver literals and `+local` DNS schemes. `e77e3e2`, `c80a6e3` - `imported_dns_refuses_non_public_literals_and_local_detour`, `imported_hosts_refuse_non_public_literals`, `imported_dns_zero_port_is_dropped`.
- [x] 2.28 SB-09: Drop empty ALPN tokens at parse time. `1e850ea` - `alpn_empty_tokens_are_dropped`, `tls_alpn_empty_tokens_are_dropped`. The bundle fixture uses non-empty tokens.
- [x] 2.29 SB-02: Index exact connection identity during reconciliation. `82bffbd` - `reconcile_shared_endpoint_is_linear`.
- [x] 2.30 SB-03: Require absolute file sources and bound raw excerpts. `368976d` - `local_import_refuses_relative_paths_and_symlinks`, `long_line_is_recorded_cut`. SB-01 already bounded long lines. Both UI fixtures now use absolute paths.
- [x] 2.31 SB-05: Refuse Xray directives as domain keywords. `bcf570c` - `xray_directives_and_control_characters_are_not_keywords`, `dns_directives_and_control_characters_are_not_keywords`.
- [x] 2.32 SB-07: Bound every observatory RPC and retry by the deadline. `7022f5e` - `poll_past_the_deadline_is_cut`, `poll_sleep_is_clamped_to_the_deadline`. The 2,000 ms minimum rules out a 1,950 ms upper bound. The test permits less than 100 ms of scheduling delay.
- [x] 2.33 SB-06: Hold the probe slot until reap. `ea956c9`, `c2a2fdf` - `cancelled_stop_keeps_child_for_retry`, `cancelled_session_keeps_slot_until_backend_is_reaped`.
- [x] 2.34 SB-08: Allocate probe ports in one bind batch. `c2a2fdf` - `make test-subscription` passed. Port reuse has no deterministic red test.

Run privileged network namespace cases in CI only.

### Wave 2 review

- `d10d18a`, `23463eb`: reset preserves nested runtime locks. Lock adoption rejects hard links. Holder reads reject unsafe files.
- `4c821f8`, `cccf3da`: legacy setup marks the TUN. The privileged fixture supplies the bypass account in a private mount namespace. CI must run the round trips.
- `504686a`, `9a8d7a4`: orphan cleanup handles disappearance after pinning. Descriptor enumeration fails closed on read errors. The error branch lacks fault injection.
- `b0122a7`, `fa3d0f2`: retain ownership after wait errors, report failed readiness, and omit raw candidate failure details at info level.
- `96086fd`, `1642844`, `d23bcc9`: preserve nested connection identity, validate before counting rules, and bound provider diagnostics.
- `ec06d1b`: a failed probe stop retains the runner and config until cleanup succeeds.
- `85908ee`, `b781600`: stop settles pending PID writes. A stalled host lookup no longer blocks runtime shutdown.
- `ac60715`, `63509ec`, `cb54eab`: verify persisted reservations and kernel link type, handle SIGQUIT, and exclude relative search paths.
- `5ca652b`: reject local aliases and private addresses embedded in numeric DNS targets. Public hostnames remain valid.
- `9fda668`, `bea8193`: failed starts with a retained child stop failover. Only the manager publishes prepared PID records. Post-kill waits have a deadline.
- `9d24746`, `3541ea4`: setup uses the verified link index. Tool lookup checks caller execute access.
- `7c3c381`: the WebSocket collision test uses equal values in different fields.
- `3736189`, `c53f2c2`: legacy setup rejects journal reservations and aliases. Reset preserves locks across symlinked ancestors and `..` paths.
- `9f0ac00`: the reported octal bypass was refuted. The importer rejected `0x7f.00.0.1`, `0x7f.00.1` and `0x7f.00` without a parser change.

Residuals:

- A live but silent Anti-DPI monitor retains its handle for retry. `engine_exit_timeout_keeps_the_handle_until_the_retry` requires this. An unverified exit can produce a contradictory status notice.
- Simultaneous log producers can defer a drop notice. The separate process state logger can still include raw errors.
- Cancelled probes can retain queued input until they acquire the slot. A full skip log can obscure a profile drop reason.
- Parallel cleanup tests share the pending probe slot. The URI parser copies failed lines before admission to the diagnostic list.
- Imported DNS hostnames can resolve to private addresses after import. The import check does not control backend resolution. Host overrides can name localhost.
- PID record metadata checks do not cover every link and mode combination. The bypass wrapper inherits selected locale and desktop variables. Zombie controllers can delay recovery.
- Empty host lists, combined inline and file limits, and tied eviction timestamps retain their existing behavior.

## 3. Wave 3: GPUI controller and view (Annex H)

- [x] 3.1 UI-23: Cap application file log records at 16 KiB. `aff604c` `record_is_capped_at_sixteen_kib`
- [x] 3.2 UI-07: Preserve the instance lock and its ancestors during reset. `e55f9d0`, `615c843` `reset_` (13 passed). Allow exact `data/state` and `data/runtime` fallbacks. Reject other nesting and redirected fallback children.
- [x] 3.3 UI-15: Allow geodata auto-update for a usable backend found on `PATH`. `1df5348` `auto_update_is_enabled_for_a_backend_on_path`
- [x] 3.4 UI-16: Carry the health failover budget across replacement sessions. `ff7ae2b` `failover_budget_survives_readiness_and_resets_on_health`
- [x] 3.5 UI-08: Block ordinary saves over routing JSON that failed to load. `8a051aa` `reset_keeps_the_unreadable_file_aside`
- [x] 3.6 UI-12: Restore discarded edits through the writer. Use `diverges_from` for the banner. `5ac3be2` `discard_keeps_the_banner_until_the_writer_commits`
- [x] 3.7 UI-18: Decode import links through `desktop::decode_import_link`. `d36d603` `gpui_accepts_the_gtk_encoded_link`
- [x] 3.8 UI-17: Evaluate prerequisites through `desktop::check_connect_prerequisites`. `00607ea`, `e87d7fc` `host_without_ipv6_rejects_a_tun_ipv6_session`, GTK `missing_geodata`. The check returns the resolved backend path for launch.
- [x] 3.9 UI-09: Return the committed collection with each successful receipt. `aeb3dd9` `superseded_receipt_does_not_move_the_baseline`
- [x] 3.10 UI-03: Gate all Connect paths until startup recovery resolves. `9055afc` `connect_waits_for_startup_recovery_and_a_foreign_owner`. GTK startup still needs to retain the foreign PID instead of only showing its notice.
- [x] 3.11 UI-04: Submit Preferences edits in order and reconcile from receipts. `9018348` `failed_edit_restores_the_last_committed_settings`
- [x] 3.12 UI-05: Apply a subscription refresh to the latest matching source. `82c1dca`, `f980ae0` `refresh_does_not_replace_an_edited_source`. A changed or deleted source aborts before persistence.
- [x] 3.13 UI-06: Route quit and recovery outcomes through the controller. `c77a681` `runner_gate_follows_cleanup_and_quit_state` passed. No pre-fix run was captured.
- [x] 3.14 UI-01: Send all ordinary exit paths through one quit action. `95682b2` `second_quit_request_awaits_the_pending_exit` passed, including deferred receipt handling. No pre-fix run was captured.
- [x] 3.15 UI-02: Stop the current generation before Apply & Restart starts another. `5ed7b2c` `restart_waits_for_the_barrier_then_stops`
- [x] 3.16 UI-10: Retry activation on lock contention and forward the activation token through `platform::acquire_lock_or_activate`. `c0b4156` `lock_contention_activates_the_running_instance` passed. Accepted limitation: the token reaches `request_present`, but the pinned GPUI API cannot apply it on reopen. Wayland may deny focus.
- [x] 3.17 UI-11: Hold the instance lock until runtime shutdown completes. `4e94a09` verified by review. `lock_outlives_runtime` selected no tests. Both `gpui_app::live` tests passed.
- [x] 3.18 UI-13: Retain a bounded log view. Coalesce activation and bound the subscription ticker lifecycle. `d3b9f7c` `view_reports_dropped_lines_at_capacity`, `lane_drops_reach_the_view_update`. Process-lane losses arrive as notices, not numeric deltas.
- [x] 3.19 UI-14: Reject obsolete probe samples and report persistence failures. `45eba58` `probe_result_for_an_edited_node_is_rejected`
- [x] 3.20 UI-19: Validate the Real Delay URL before saving. `97c94f9` `real_delay_apply_rejects_a_bad_url`
- [x] 3.21 UI-21: Cache list work by input revision. `c926359` `log_matches_are_reused_until_the_tail_moves`
- [x] 3.22 UI-24: Apply the edit-bar filter inside UI-21. `c926359` checked with UI-21.
- [x] 3.23 UI-22: Bound pending writes and skip superseded latency transactions. `b2db22b` `routing_save_queue_keeps_only_the_latest_pending`, `45eba58` `probe_result_for_an_edited_node_is_rejected`
- [x] 3.24 UI-20: Plan one preview candidate. `a644fa2` `preview_uses_one_candidate` checks the winner only. Review confirmed the planner call. No visit counter or pre-fix run.

Adopt the earlier geodata, recovery, bypass, lock, atomic-write, and log contracts. Add the GTK Connect barrier variants only if the shared admission gate does not already cover the recovery case. Leave UI-25 and UI-26 out of scope.

Wave 3 review:

- `022bd35` orders routing writes before quit and restart barriers. `routing_save_queue` (3 passed) and `desktop::persistence` (9 passed).
- `5aabc4f` serializes startup, operator recovery and release. `recovery quit_plan` (17 passed).
- `c7f55fd` reconciles onboarding, discard and out-of-order save receipts. `receipt discard failed_edit onboarding` (22 passed).
- `545e270` isolates lock handoff and retains state during reopen. `dbus_activation_service_hands_off_on_private_session_bus` passed under `dbus-run-session`.
- `2095846` counts log evictions once. `dropped lane_drops log_delivery` (6 passed).
- `0570b54` skips unchanged geodata notifications and joins the service before runtime shutdown. `geodata_service` (9 passed).
- `74fcd0f` restores recovery presentation after a failed quit. `make fmt clippy test-ui` passed under a private session bus (239 library tests and 2 integration tests).
- `3e72d58` sends activation only to the unique bus owner matching the lock holder. `activat lock_contention` (13 passed under a private bus).
- `494c839` keeps foreign TUN journals out of local quit cleanup and ignores activation during quit. `quit foreign recovery` (35 passed).
- `4737edf` serializes discard against quit and restart and synchronizes routing rollback. `discard routing_save_queue quit` (31 passed).
- `837f6c0` clears pending log delivery with the view. `log_delivery clear_logs log_burst` (6 passed).
- `7e9af16` checks all reset roots before removing files. `reset_` (15 passed).
- Final `make fmt clippy test-ui` passed under a private session bus (250 library tests and 2 integration tests).
- The settings repair callback refreshes the form without calling `cx.quit()`. A failed manual geodata download reports its error without claiming that existing geodata is missing.
- Low findings retained for follow-up: equal reset roots and root permissions, unreadable TUN journals during stop, decoded import control characters and URL credentials in suggested names, and bypass launcher ownership.

## 4. Wave 4: GTK frontend (Annex I)

If `DnsServerConfig` lacks `PartialEq`, add it in the first wave commit for GT-06. Then follow Annex I order. Use the CI Xvfb job for GT-05, GT-08, and the handler part of GT-07.

- [x] 4.1 GT-01: Defer Connect during config regeneration. Preserve the active launch file. `a09437a` `connect_waits_for_the_running_regeneration` passed.
- [x] 4.2 GT-02: Flush accepted edits before Connect and rebuild the plan from committed inputs. `b6b4fb5` `connect_barrier_resumes_without_restart_side_effects` passed.
- [x] 4.3 GT-03: Reconcile subscription rows from the committed snapshot. `d4b7bb4` `failed_write_restores_the_committed_rows` and `node_edit_after_a_failed_delete_hits_the_same_node` passed.
- [x] 4.4 GT-04: Finish onboarding only after a durable import or explicit Skip. `a7c6807` `onboarding_import_settles_on_its_durable_receipt` passed.
- [x] 4.5 GT-06: Compare the original DNS server before save. Report stale saves as conflicts. `8ab2d59` `stale_server_save_reports_a_conflict` failed before the fix and passed afterward.
- [x] 4.6 GT-07: Enable DNS through the validated mutation. `c26b27e` `enable_routes_through_the_validator` passed. The GTK handler awaits Xvfb CI.
- [x] 4.7 GT-08: Reset the preview buffer and reveal state when the path changes. `3cd91dd` `config_preview::tests` passed. The GTK handler awaits Xvfb CI.
- [x] 4.8 GT-05: Require a verified backend before the wizard advances. `cbceb34` `wizard::tests` passed (8). The GTK handler awaits Xvfb CI.
- [x] 4.9 GT-09: Adopt deadline-bound tray notifications. `52768b7` `make test-tray` passed (17). GTK still awaits `handle.shutdown()` before dropping the runtime. Shutdown rejects new posts but cannot interrupt a D-Bus call already running on a detached thread.
- [x] 4.10 GT-10: Adopt shared preflight, import decoding, startup recovery, and lock activation.
  - `49c4345` `subscriptions::dialogs::tests wizard::tests preflight` passed (18).
  - `4f729ad` `startup_recovery foreign_owner foreign_controller` passed (10).
  - `4d71cbd` `lock_contention activat reset_` passed on a private bus (26), including wrong and missing lock holder PIDs.

### Wave 4 verification

- `2547889` migrated eight geodata tests to shared preflight.
- `b4bbc32` cancels deferred starts on Disconnect and gates starts during setup. `connect_barrier config_regen deferred_connect` passed (6).
- `d50d1c2` distinguishes local cleanup from a foreign journal and retains operator errors. `foreign_owner foreign_controller desktop::recovery operator_recovery` passed (25).
- `c87b1f7` rejects stale subscription receipts and pre-reset refresh results. `subscriptions::tests` passed (29), `subscriptions::persistence_order_tests` passed (5).
- `7a9d25e` keeps rejected DNS edits visible. `preferences::dns::servers` passed (3).
- The connect barrier drains pending routing before enqueueing. Preview path changes clear raw visibility before Refresh. The wizard emits Complete on Skip.
- GPUI window recreation moves the retained state into the replacement view. The separate GPUI disconnect timer concern falls outside the GTK changes.
- `58402e4` preserves an explicit node switch during health failover and local cleanup on journal errors. The controller and tray gate checks passed (29).
- `ee605bb` publishes late runtime changes without restoring stale snapshots. `subscriptions::persistence_order_tests` passed (7) and stale receipt tests passed (3).
- Final `make fmt clippy test-ui` passed on a private session bus. GTK display checks remain part of the CI gate.

## 5. Waves 5 and 6: Integration and documentation

Finish the Wave 5 local gates and record green CI for the pushed SHA before documentation lands.

- CI `51644918681` passed on `ab825c3`. Release rehearsal `51644936611` exposed two startup races and fractional ImageMagick output on Arch. The previous qualification report did not match the new code. Neither publication job ran.
- `c491510` isolates and bounds account lookups. All 17 wrapper tests passed on glibc and musl. `a90531d` synchronizes crash fixtures with startup. `622a60c` accepts decimal Arch pixel counts without lowering thresholds. `make fmt`, `make clippy`, installer tests, qualification fixtures and CI `51647840810` passed.

- [x] 5.1 Rebuild both module maps and correct stale docs, README, and the `0.23.0` changelog. Verify against the source and landed changes. Run the strict change check and record the docs commits. `3845a4eef4` passed source review corrections, `git diff --check`, and strict change validation.

## 6. Wave 7: Requalification

- `6a4a1129cf` makes generated configs load on Xray 26.12.22: flat outbound settings for VLESS, VMess, Trojan and Shadowsocks, only the VLESS flows Xray accepts, and no warning toast for the `blackhole` deprecation notice. `test_xray_flat_outbound_settings_for_all_protocols`, `test_xray_drops_non_xtls_flow_and_keeps_flat_settings`, `test_xray_emits_only_supported_vless_flows`, `flat_vmess_and_trojan_outbounds_pass_xray_test`, `legacy_vless_flow_is_dropped_and_passes_xray_test`, `flat_probe_outbounds_pass_xray_test`, `ignores_exact_xray_blackhole_deprecation_only`.
- `1adadde1b4` requires xray 25.10.15 without TUN, keeps 26.1.13 under TUN, and probes the version once per start. `xray_minimum_version_comparison`, `xray_start_without_tun_fails_on_pre_minimum_version`, `xray_start_without_tun_proceeds_on_minimum_version`, `xray_tun_start_probes_version_once_and_keeps_tun_floor`. The same commit masks the config's credentials in backend output captured after launch. `exit_before_ready_masks_credentials_in_every_output_sink`, `crash_after_ready_masks_credentials_in_error_state_and_exit_record`, `runtime_warning_masks_credentials_in_toast_log_batch_and_file`, `exit_before_ready_masks_credentials_in_the_terminal_error`, `exited_early_masks_config_credentials_in_stderr`, `config_check_failure_redacts_credentials_and_bounds_reason`.
- `915be3fe55` imports Xray JSON outbounds from both the flat and the nested outbound settings. `flat_vless_outbound_is_imported`, `flat_vmess_outbound_is_imported`, `flat_trojan_outbound_is_imported`, `flat_shadowsocks_outbound_is_imported`, `nested_and_flat_outbounds_import_from_one_bundle`, `flat_outbound_without_address_or_port_is_skipped_with_existing_reason`.

- [x] 6.1 Requalify the exact final candidate after docs land. Record 19 passing gates, the qualified report, and the passing non-publishing rehearsal.

- `d7b3daa483`: CI `51649267205` failed GTK activation. Rehearsal `51649267714` failed the Arch language check and rejected the stale report. `779b70dde4` isolated activation on a private GLib context. Rehearsal `51651543621` also exposed backend fixtures exiting before startup completed.
- `6e73607545` preserved both installed catalogs in the Arch container. Both Arch packages passed in `51652379864`. `46b323b2b2` synchronized fixture exits with startup. All 104 manager tests passed. CI `51654827760` passed. Rehearsal `51654827102` passed quality, builds and installed smoke checks. Only the stale qualification report failed. Publication stayed disabled.
- Deviation: the owner approved one replacement `ALL` matrix on `46b323b2b2` after the `d7b3daa483` run. Both verified tarballs contain executable SHA-256 `1de1e12ab8bd7bb1789e63a9a6a099e0c7341090754fed4a5ebeb269c6bf1f2b`. The test and workflow changes require a new revision-bound report despite the identical digest.
- First attempt `d7b3daa48389-1de1e12ab8bd`: 18/19 passed. G18 passed Rust 1.100.0 check, test, Clippy and musl builds but failed the matching green CI requirement. The attempt is not certified.
- Replacement `46b323b2b253-1de1e12ab8bd`: 19/19 passed, including G18 with CI `51654827760`. `scripts/check-qualification.py` accepted the certified report for the executable from Release `51654827102`. Report: `docs/qualification/v0.23.0.json`.
- Non-publishing rehearsal `51676112446` passed on `0c35719715`. All 12 checks passed. GitHub Release and AUR publication were skipped. The owner held the tag for Xray 26.12.22 compatibility until a revision containing that fix passed qualification and rehearsal.
- The Xray 26.12.22 compatibility fix first qualified on `bac4a43`: attempt `bac4a439019a-39ecfbb399c7`, 19 of 19 gates, report `c0066b3`. Its rehearsal `51792524536` failed the Test job on a race in the lifecycle integration fixtures and passed on rerun. The owner held the tag until `b452596` fixed the fixtures and the candidate was rebuilt and qualified again on that revision.
- Attempt `b452596a2324-39ecfbb399c7`: 19 of 19 gates passed in isolated containers with `QUAL_WITH_WAYLAND=0`. `scripts/check-qualification.py` accepted the report `docs/qualification/v0.23.0.json`. Release run `51798393680` built the candidate with tarball digest `c3a38c2d05ed4af44667c4311976db18e3c93be95c08d910f1c28c5b329e2e70`. CI passed on the report commit `ab51925d021f`. Non-publishing rehearsal `51818978815` passed with both publish jobs skipped. The pinned Xray 26.12.22 CI step passed.

## 7. Wave 8: Publication

- [x] 7.1 Publish the annotated `v0.23.0` tag. Verify the tag run, public assets, release flags, and both AUR versions.
  - Annotated tag `v0.23.0` (`02a24b147e0d510a7f15434915f27285ab99ff5e`) points to `ab51925d021f2d0faa650cfe032e78c3d12f3f84` on `origin`.
  - Release workflow run `51820895420` (`push` `v0.23.0`) passed all 15 jobs (Static helpers, quality/{Format, Isolated routing acceptance, Advisory audit, Clippy, Test}, Tarball, Qualification report, Tarball smoke, Arch packages, AppImage, AppImage smoke, Publish release, Publish to AUR/{`v2ray-rs-bin`, `v2ray-rs`}).
  - GitHub Release `v0.23.0` is public (`draft: false`, `prerelease: false`, `latest`, published `2026-12-25T17:35:18Z`) with all 9 assets matching sidecars and verified SHA-256 digests (`v2ray-rs-x86_64-linux.tar.gz` `28a318e0bb237a3f47d514d859deb280ce10a05c35de7ebc32ac6db0d8361b0c`, certified `bin/v2ray-rs` `39ecfbb399c7903b798ca949bd09cdd723d58f91980b7fcdf13bd89b8e94601b`, `v2ray-rs-x86_64.AppImage` `a7ab0752bd98a342625c6ca44dc6f1834ffcd3ca85df6cccecff75cd7a0b5895`, tagged source archive `3850d5b1064c6e324d5804464e811382f4e73c1dd2b4bf08733e8b1386ede4e5`, concrete non-`SKIP` `PKGBUILD`/`PKGBUILD-bin`).
  - AUR RPC and cgit confirm both `v2ray-rs` and `v2ray-rs-bin` at `0.23.0-1` with `install=v2ray-rs.install` (`e95f566e9fd5434551f50a63603fc2244b03ad7ea8cf108056c3592db4d5fcce`) and matching concrete `sha256sums`.

## 8. Wave 9: Archive readiness

- [x] 8.1 Verify upgrade and rollback from the published artifacts. Record both linked task results. Fix the archive-relative links and verify all three changes are ready to archive.
  - Headless Arch container (`v2ray-rs-qual:arch`, isolated `Xvfb` + `dbus-run-session`, `GSK_RENDERER=cairo`, `LIBGL_ALWAYS_SOFTWARE=1`) verified published tarball `v0.22.1 -> v0.23.0 -> v0.22.1` (direct launch, `desktop-file-validate`, `gio launch` desktop entry, `V2RAY_RS_VERSION=0.22.1` rollback, lock release, and intact `settings.toml`, `subscriptions.json`, `custom_nodes.json`, `routing_rules.json` UUIDs) and published AppImage `v0.22.1 -> v0.23.0 -> v0.22.1` (desktop entry `Exec=` rewrite, `gio launch`, clean `SIGTERM` exit, lock release, and `--version v0.22.1` rollback).
  - Headless GTK-free Debian 13 container (`v023-smoke:rnayaa5h`) installed published `v0.23.0` tarball, passed `scripts/smoke-gpui-package.sh` on X11 (`preferences_delta=3014451`, `language_delta=52883`) and native Wayland (`preferences_delta=3766409`, `language_delta=52887`), and confirmed `V2RAY_RS_VERSION=0.22.1` fails closed on missing GTK4/libadwaita while leaving `bin/v2ray-rs` unchanged (`39ecfbb399c7903b798ca949bd09cdd723d58f91980b7fcdf13bd89b8e94601b`).
  - Local checks passed: `make test-installers` (arch-hook namespace test skipped: user namespaces unavailable locally; covered in CI run `51820895420`), `cargo test --locked -p v2ray-rs-ui --test frontend_roundtrip` (2 passed), and `cargo check --locked -p v2ray-rs-ui --all-targets --no-default-features --features gtk-ui,geodata-fetch`.
  - Linked tasks recorded in `switch-linux-releases-to-gpui` 3.3 and `retain-gtk-linux-source-build` 2.2; archive-relative links fixed in both files. All three changes are ready to archive.

## Workflow follow-up

- Merge each delta into the main specs and run the full strict check. Archive `release-audit-fixes`, `switch-linux-releases-to-gpui`, and `retain-gtk-linux-source-build` in that order, in separate commits.
