# Release audit fixes design

## Context

See [proposal.md](proposal.md) for the audit scope. GPUI remains the packaged frontend. GTK remains available from source. The version stays `0.23.0` in `Cargo.toml` and both `PKGBUILD` files.

## Goals / Non-Goals

**Goals:** Preserve committed user data. Verify session ownership and teardown. Bound background work. Qualify installed artifacts before publication.

**Non-Goals:** Add a privileged broker or daemon. Change frontend defaults or redesign persisted formats. Include a low-severity fix only in a function already in scope.

## Decisions

### SEAM-WRITE: Commit boundary

`core::fs::atomic_write` keeps `io::Result<()>`. Prepare mode and parent directory access before rename. `Err` means the target was not replaced. If directory sync fails after rename, log a warning and return `Ok(())`. Callers reconcile to the installed bytes. Reporting rejection after rename would leave them behind the file.

### SEAM-RECOVERY: Controller identity and admission

The journal records the controller PID and start ticks. Automatic `recover` and `xray-down` refuse a live recorded controller other than the caller. `recover_tun_session` returns `ControllerAlive(pid)` before invoking netctl in that case. The desktop sets the recovery gate before admitting input. Status identifies the live instance, and Connect stays gated until verified release.

Validate helper input before opening netlink. Require reservation evidence independent of the journal before adopting a device. Refuse devices that predate the reservation. Hold the instance lock through runtime and writer shutdown. Expose its acquired path so reset can preserve it.

### SEAM-LOGS: Delivery and control

Send log batches on a bounded lossy lane with drop accounting. Keep control events on a reliable lane. The shared desktop receiver consumes both. File persistence is independent of UI lag and preserves rotation and record order.

### SEAM-PREFLIGHT and SEAM-IMPORT: Shared desktop decisions

The GPUI work adds `crate::desktop::check_connect_prerequisites` and `crate::desktop::decode_import_link`. GTK adopts both. Views report the shared outcome instead of making separate admission or import decisions.

### Managed anti-DPI ownership

Keep backend exit verification separate from removal of session-owned anti-DPI rules. Stop must still attempt verified, same-owner removal when engine exit is unverified. Failed or partial removal retains the retry obligation.

### Persistence and session ordering

Serialize accepted writes and reconcile committed receipts. Preserve corrupt files before explicit reset. Barrier completion alone does not prove receipt success. Restart waits for verified teardown. Quit keeps recovery available on failure and resumes after successful retry.

### Package publication

AUR publication depends on the qualified release. Exercise the generated AppImage installer and installed launcher. Check both Arch recipes with bounded launches. Require rendered interaction and translation on both required display backends. Run graphical checks only in CI containers or in the qualification harness with `QUAL_WITH_WAYLAND=0`. Do not use the host desktop session.

## Risks / Trade-offs

- A journal forged by the same UID remains possible until a privileged broker exists. Reservation checks and input validation limit the current risk. They do not make the journal an independent trust boundary.
- Failed directory sync leaves installed bytes with uncertain crash durability. Warn without reporting rejection.
- An unverified child exit leaves cleanup pending and blocks a replacement. It does not authorize route teardown or a second probe.
- The live view may drop records under load. Count drops and keep control events reliable. Keep file persistence independent of view delivery.
- Historical installer checks must match the verified payload, not the current frontend default.

## Migration Plan

Land the fixes and documentation before requalification. Require a passing matrix for the final candidate before tagging. Verify installation over `v0.22.1` without altering an isolated profile. Keep the verified `v0.22.1` artifacts for rollback and confirm the downgrade path after publication.
