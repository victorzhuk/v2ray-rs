#!/usr/bin/env bash
# G18 compiler qualification (qualify q1.5). Host side, no container.
#
# - ovnfs checkout qualify-compiler (created once; reused when it exists)
# - rustup toolchain 1.100.0, minimal profile, musl target
# - inside the checkout: cargo +1.100.0 check / test / clippy, musl release
#   builds of netctl, run and antidpi
# - CI status at the tested revision: gh run list --workflow CI must show one
#   success for the revision (gating check)
#
# Outputs: $OUT_DIR (default $HOME/.cache/omp/scratch/v2ray-rs-ship-retire/out/compiler,
# or /work/out/compiler inside a container).
set -uo pipefail

G18_FAILURES=0
g18_log() { printf '[g18] %s\n' "$*" >&2; }
g18_fail() {
    g18_log "FAIL: $*"
    G18_FAILURES=$((G18_FAILURES + 1))
}
g18_check() {
    local ok=$1
    shift
    if [[ $ok = 0 ]]; then g18_log "PASS: $*"; else g18_fail "$*"; fi
    return "$ok"
}

here=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd) || exit 1
REPO=$(git -C "$here" rev-parse --show-toplevel) || exit 1
if [[ -e /.dockerenv && -d /work ]]; then
    OUT_DIR=${OUT_DIR:-/work/out/compiler}
else
    OUT_DIR=${OUT_DIR:-${BOUNDED_WORK:-$HOME/.cache/omp/scratch/v2ray-rs-ship-retire}/out/compiler}
fi
mkdir -p "$OUT_DIR" || exit 1

CHECKOUT_NAME=qualify-compiler
TOOLCHAIN=1.100.0
MUSL_TARGET=x86_64-unknown-linux-musl
command -v ovnfs >/dev/null 2>&1 || { g18_fail "ovnfs not available"; exit 1; }
command -v rustup >/dev/null 2>&1 || { g18_fail "rustup not available"; exit 1; }

# --- checkout -------------------------------------------------------------------
existing=$(ovnfs ls 2>/dev/null | awk -v n="$CHECKOUT_NAME" '$1 == n {print $NF}')
if [[ -n $existing ]]; then
    CHECKOUT=$existing
    g18_log "checkout $CHECKOUT_NAME exists, reusing: $CHECKOUT"
else
    CHECKOUT=$(cd "$REPO" && ovnfs new --name "$CHECKOUT_NAME") || {
        g18_fail "ovnfs new --name $CHECKOUT_NAME failed"
        exit 1
    }
    g18_log "checkout created: $CHECKOUT"
fi
[[ -d $CHECKOUT ]] || { g18_fail "checkout path missing: $CHECKOUT"; exit 1; }
cd "$CHECKOUT" || exit 1
g18_log "checkout HEAD=$(git rev-parse HEAD 2>/dev/null || echo unknown), dirty=$(git status --porcelain 2>/dev/null | wc -l) entries"

# --- toolchain ------------------------------------------------------------------
rc=0
timeout 900 rustup toolchain install "$TOOLCHAIN" --profile minimal \
    >"$OUT_DIR/toolchain.log" 2>&1 || rc=$?
g18_check "$rc" "rustup toolchain install $TOOLCHAIN --profile minimal"
rc=0
timeout 300 rustup target add "$MUSL_TARGET" --toolchain "$TOOLCHAIN" \
    >>"$OUT_DIR/toolchain.log" 2>&1 || rc=$?
g18_check "$rc" "rustup target add $MUSL_TARGET --toolchain $TOOLCHAIN"
rc=0
timeout 300 rustup component add clippy --toolchain "$TOOLCHAIN" \
    >>"$OUT_DIR/toolchain.log" 2>&1 || rc=$?
g18_check "$rc" "rustup component add clippy --toolchain $TOOLCHAIN"

# --- bounded steps in the checkout ----------------------------------------------
run_step() { # <name> <timeout-seconds> <cmd...>
    local name=$1 limit=$2 rc=0
    shift 2
    timeout "$limit" "$@" >"$OUT_DIR/$name.log" 2>&1 || rc=$?
    printf '%s\t%s\t%s\n' "$name" "$rc" "$limit" >>"$OUT_DIR/steps.tsv"
    g18_check "$rc" "$name (exit=$rc, log: $name.log)"
}

: >"$OUT_DIR/steps.tsv"
jobs=${QUAL_CARGO_JOBS:-2}
run_step check 1800 cargo +"$TOOLCHAIN" check --workspace --locked --all-features -j "$jobs"
run_step test 3600 env RUST_TEST_THREADS=4 cargo +"$TOOLCHAIN" test --workspace --locked -j "$jobs"
run_step clippy 1800 cargo +"$TOOLCHAIN" clippy --workspace --all-features -j "$jobs" -- -D warnings
run_step musl 2400 cargo +"$TOOLCHAIN" build --release --locked -j "$jobs" --target "$MUSL_TARGET" \
    -p v2ray-rs-netctl -p v2ray-rs-run -p v2ray-rs-antidpi

: >"$OUT_DIR/digest-musl.txt"
for b in v2ray-rs-netctl v2ray-rs-run v2ray-rs-antidpi; do
    f="target/$MUSL_TARGET/release/$b"
    if [[ -x $f ]]; then
        sha256sum "$f" >>"$OUT_DIR/digest-musl.txt"
        g18_log "musl $b $(awk -v n="$b" '$2 ~ n {print substr($1,1,16)"..."}' "$OUT_DIR/digest-musl.txt")"
    else
        g18_fail "musl binary missing: $f"
    fi
done
digest_ok=1
[[ -s $OUT_DIR/digest-musl.txt ]] && digest_ok=0
g18_check "$digest_ok" "musl binaries built and digested"

# --- CI status at the tested revision (gating check) -----------------------------
candidate=$(git -C "$REPO" rev-parse HEAD 2>/dev/null || echo unknown)
ci_ok=0
if command -v gh >/dev/null 2>&1 && [[ $candidate != unknown ]]; then
    rc=0
    timeout 60 gh run list --commit "$candidate" \
        --json databaseId,conclusion,status --workflow CI --limit 3 \
        >"$OUT_DIR/ci-status.json" 2>"$OUT_DIR/ci-status.err" || rc=$?
    g18_check "$rc" "gh run list --workflow CI for $candidate (ci-status.json)"
    if ((rc == 0)); then
        if python3 - "$OUT_DIR/ci-status.json" <<'PY_CI'
import json
import sys

runs = json.loads(open(sys.argv[1]).read())
print("ci runs:", [(r.get("databaseId"), r.get("status"), r.get("conclusion")) for r in runs])
sys.exit(0 if any(r.get("conclusion") == "success" for r in runs) else 1)
PY_CI
        then
            g18_log "PASS: CI success for $candidate (ci-status.json)"
            ci_ok=1
        else
            g18_fail "no successful CI run for $candidate (ci-status.json)"
        fi
    fi
else
    g18_fail "gh unavailable or HEAD unknown; CI status not verified"
fi

# --- summary --------------------------------------------------------------------
python3 - "$OUT_DIR" "$candidate" "$TOOLCHAIN" "$MUSL_TARGET" "$ci_ok" <<'PY'
import datetime
import json
import pathlib
import sys

out = pathlib.Path(sys.argv[1])
candidate, toolchain, musl = sys.argv[2], sys.argv[3], sys.argv[4]
ci_ok = sys.argv[5] == "1"
steps = []
if (out / "steps.tsv").exists():
    for line in (out / "steps.tsv").read_text().splitlines():
        parts = line.split("\t")
        if len(parts) == 3:
            steps.append({"name": parts[0], "rc": int(parts[1]), "timeout_s": int(parts[2])})
digests = {}
if (out / "digest-musl.txt").exists():
    for line in (out / "digest-musl.txt").read_text().splitlines():
        parts = line.split()
        if len(parts) == 2:
            digests[parts[1].rsplit("/", 1)[-1]] = parts[0]
ci = {}
if (out / "ci-status.json").exists():
    try:
        ci = {"runs": json.loads((out / "ci-status.json").read_text())}
    except ValueError:
        ci = {"error": "ci-status.json unparsable"}
blockers = [s["name"] for s in steps if s["rc"] != 0]
decision = "proceed" if not blockers and len(digests) == 3 and ci_ok else "hold"
summary = {
    "gate": "G18",
    "item": "compiler (q1.5)",
    "generated": datetime.datetime.now(datetime.timezone.utc).isoformat(timespec="seconds"),
    "candidate_commit": candidate,
    "toolchain": toolchain,
    "musl_target": musl,
    "steps": steps,
    "musl_digests": digests,
    "ci_status": ci,
    "ci_ok": ci_ok,
    "decision": decision,
    "blockers": blockers,
}
(out / "summary.json").write_text(json.dumps(summary, indent=2) + "\n", encoding="utf-8")
PY
g18_log "summary at $OUT_DIR/summary.json (decision: proceed on 1.100.0 / blockers recorded)"

if ((G18_FAILURES == 0)); then
    g18_log "DONE: G18 all checks passed"
    exit 0
fi
g18_log "DONE: G18 $G18_FAILURES failing checks"
exit 1
