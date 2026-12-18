#!/usr/bin/env bash
# Qualification orchestrator: gates G1 to G18, host side.
#
# Container gates run through qual_docker. G17 and G18 run on the host.
#
# A gate is "unmeasured" when its harness script is missing or a prerequisite
# (docker image, GPU render node, host niri socket, image xray, cargo, ovnfs)
# is absent. No gate is ever passed synthetically.
#
# Exit: 0 all gates passed, 1 any gate failed, 2 any gate unmeasured.
# Run selected gates: GATE=G7,G8 ./run-all.sh
#
# Harness layout under the scratch mount root: scripts sit at /work/<script>
# (flat). If the driver copied the directory as /work/fullapp/, set
# QUAL_SCRIPT_PREFIX=fullapp/ or let the auto-detection below pick it up.
# Backend scripts receive their optional scenario before the backend.
set -uo pipefail

cd "$(dirname -- "$0")" || exit 1
. ./lib.sh

if qual_is_container; then
    echo "run-all.sh orchestrates from the host, not inside the container" >&2
    exit 2
fi

GATE_FILTER=${1:-${GATE:-all}}
GATE_FILTER=${GATE_FILTER^^}
if [[ $GATE_FILTER != ALL && ! $GATE_FILTER =~ ^G([1-9]|1[0-8])(-(soft|hard))?(,G([1-9]|1[0-8])(-(soft|hard))?)*$ ]]; then
    echo "Expected ALL or a comma-separated list of gates G1 through G18" >&2
    exit 1
fi
if [[ $GATE_FILTER != ALL ]]; then
    IFS=, read -r -a gate_tokens <<<"$GATE_FILTER"
    for token in "${gate_tokens[@]}"; do
        case $token in
        *-soft|*-hard)
            if [[ $token != G15-soft && $token != G15-hard ]]; then
                echo "Expected ALL or G1 to G18, with -soft or -hard on G15" >&2
                exit 1
            fi
            ;;
        esac
    done
fi
SCRATCH=${BOUNDED_WORK:-$QUAL_SCRATCH_DEFAULT}
revision=$(git rev-parse HEAD) || exit 1
candidate=/work/bin/candidate/v2ray-rs
candidate_host=$SCRATCH/bin/candidate/v2ray-rs
candidate_sha=
if [[ -f $candidate_host ]]; then
    candidate_sha=$(qual_binary_sha256 "$candidate_host") || exit 1
fi
attempt_id="${revision:0:12}-${candidate_sha:+${candidate_sha:0:12}}"
[[ -n $candidate_sha ]] || attempt_id="${revision:0:12}-missing"
OUT_ROOT=${QUAL_HOST_OUT_ROOT:-$SCRATCH/out/attempts/$attempt_id}
if [[ $OUT_ROOT == "$SCRATCH"/* ]]; then
    QUAL_CONTAINER_OUT_ROOT="/work/${OUT_ROOT#"$SCRATCH"/}"
else
    QUAL_CONTAINER_OUT_ROOT="/work/out"
fi
export QUAL_CONTAINER_OUT_ROOT
RUN_ALL_LOG=$OUT_ROOT/run-all.log
RECORDS=$OUT_ROOT/records.tsv
mkdir -p "$OUT_ROOT" || exit 1
exec > >(tee -a "$RUN_ALL_LOG") 2>&1

PREFIX=${QUAL_SCRIPT_PREFIX:-}
if [[ -z $PREFIX ]]; then
    if [[ -f $SCRATCH/fullapp/lib.sh ]]; then
        PREFIX=fullapp/
    elif [[ -f $SCRATCH/lib.sh ]]; then
        PREFIX=
    fi
fi

IMAGE=${BOUNDED_IMAGE:-v2ray-rs-qual:arch}

have_image() { docker image inspect "$IMAGE" >/dev/null 2>&1; }
have_gpu() { [[ -e /dev/dri/renderD128 ]]; }
have_niri_socket() {
    local rt=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
    [[ -S $rt/wayland-1 ]] && qual_host_niri_socket >/dev/null
}
image_has() { # <binary> inside the image, no network
    docker run --rm --network none --user 1000:1000 \
        --entrypoint sh "$IMAGE" -c 'command -v "$1"' sh "$1" >/dev/null 2>&1
}
prereq_ok() {
    case $1 in
    gpu-wayland) have_gpu && have_image && { [[ ${2:-} = G7 ]] || have_niri_socket; } ;;
    gpu-wayland-xray) have_gpu && have_niri_socket && prereq_ok xray ;;
    image) have_image ;;
    xray) have_image && { image_has xray || [[ -x $SCRATCH/bin/xray ]]; } ;;
    cargo) command -v cargo >/dev/null 2>&1 ;;
    ovnfs) command -v ovnfs >/dev/null 2>&1 && command -v rustup >/dev/null 2>&1 ;;
    *) return 0 ;;
    esac
}

export -f qual_docker qual_host_niri_socket
export QUAL_SCRATCH_DEFAULT QUAL_CONTAINER_OUT_ROOT
[[ -n ${BOUNDED_WORK:-} ]] && export BOUNDED_WORK
[[ -n ${BOUNDED_IMAGE:-} ]] && export BOUNDED_IMAGE

# id|item|kind|spec|timeout-s|prereq  (item text stays double-quote free)
TABLE=(
    "G1|native wayland hardware 1x and 1.25 (q2.2)|display|G1|900|gpu-wayland"
    "G2|hardware X11 via xwayland-satellite (q2.2 s2.2)|display|G2|900|gpu-wayland"
    "G3|software X11 via Xvfb (q2.2)|display|G3|900|image"
    "G4|nested wayland headless sway (q2.2)|display|G4|900|image"
    "G5|no false passes (q2.2)|display|G5|600|image"
    "G6|keyboard EN and RU (s2.2 q2.3)|backends|keyboard.sh|1800|image"
    "G7|screen reader (s2.2 q2.3)|backends|a11y-run.sh|1800|gpu-wayland"
    "G8|IME preedit and commit (q2.3)|backends|ime-clipboard.sh ime|1200|image"
    "G9|clipboard paste and copy (q2.3)|backends|ime-clipboard.sh clipboard|900|image"
    "G10|portal cancel fallback (q2.3)|backends|portal-theme.sh portal|900|image"
    "G11|theme light dark system (q2.3)|backends|portal-theme.sh theme|900|image"
    "G12|tray restore paths (s2.2 q2.4)|backends|tray-restore.sh|3000|image"
    "G13|suspend resume renderer loss (q2.4)|script|lifecycle.sh suspend|1800|image"
    "G14|SIGTERM during writes (q2.4)|script|lifecycle.sh sigterm|900|image"
    "G15|input latency under load (q2.5)|script|latency.sh soft|3600|image"
    "G15|input latency under load (q2.5)|script|latency.sh hard|3600|gpu-wayland"
    "G16|launch RSS idle size (q2.5 s2.2)|script|perf.sh|2400|image"
    "G17|dependency control set (q1.4)|host|deps.sh|3600|cargo"
    "G18|compiler on 1.100.0 (q1.5)|host|compiler.sh|3600|ovnfs"
)

row_key() {
    if [[ $1 = G15 ]]; then
        printf '%s-%s' "$1" "${2##* }"
    else
        printf '%s' "$1"
    fi
}

gtk_keyed_rel=bin/gtk-keyed/v2ray-rs
gtk_legacy_rel=bin/gtk-0.22.1/v2ray-rs
gate_baseline_rel() {
    case ${1:-} in
    G7) printf '%s\n' "$gtk_legacy_rel" ;;
    G15) printf '%s\n' "$gtk_keyed_rel" ;;
    G16)
        if [[ -x $SCRATCH/$gtk_keyed_rel ]]; then
            printf '%s\n' "$gtk_keyed_rel"
        else
            printf '%s\n' "$gtk_legacy_rel"
        fi
        ;;
    esac
}
gate_baseline_digest() {
    local rel
    rel=$(gate_baseline_rel "${1:-}") || true
    if [[ -n $rel && -x $SCRATCH/$rel ]]; then
        qual_binary_sha256 "$SCRATCH/$rel" || printf '%s\n' '-'
    else
        printf '%s\n' '-'
    fi
}

# Read and merge under the same lock. Rows from a different revision or binary
# digests are discarded so a partial run cannot certify another binary.
gate_record() (
    local update=${1:-} entry key rid item kind spec log line
    local rec_id rec_item rec_status rec_rc rec_reason rec_log rec_rev rec_sha
    local rec_base_path rec_base_sha extra
    local stale_discarded=0
    local sha_field=${candidate_sha:--}
    local want_rel want_path want_sha
    local -A prev=()
    flock -x 9 || exit 1
    if [[ -f $RECORDS ]]; then
        while IFS=$'\t' read -r rec_id rec_item rec_status rec_rc rec_reason rec_log rec_rev rec_sha rec_base_path rec_base_sha extra; do
            [[ -n $rec_id ]] || continue
            want_rel=$(gate_baseline_rel "$rec_id")
            if [[ -n $want_rel ]]; then
                want_path=/work/$want_rel
            else
                want_path=-
            fi
            want_sha=$(gate_baseline_digest "$rec_id")
            if [[ -z $candidate_sha || -n $extra || $rec_rev != "$revision" ||
                $rec_sha != "$candidate_sha" || $rec_base_path != "$want_path" ||
                $rec_base_sha != "$want_sha" ]]; then
                stale_discarded=$((stale_discarded + 1))
                continue
            fi
            printf -v line '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s' \
                "$rec_id" "$rec_item" "$rec_status" "$rec_rc" "$rec_reason" "$rec_log" \
                "$rec_rev" "$rec_sha" "$rec_base_path" "$rec_base_sha"
            case $rec_id:$rec_log in
                G15:G15-soft.log|G15:G15-hard.log) prev[${rec_log%.log}]=$line ;;
                G15:*) stale_discarded=$((stale_discarded + 1)) ;;
                *) prev[$rec_id]=$line ;;
            esac
        done <"$RECORDS"
    fi
    if [[ -n $update ]]; then
        want_rel=$(gate_baseline_rel "${2:-}")
        if [[ -n $want_rel ]]; then
            want_path=/work/$want_rel
        else
            want_path=-
        fi
        want_sha=$(gate_baseline_digest "${2:-}")
        printf -v line '%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s\t%s' \
            "${@:2}" "$revision" "$sha_field" "$want_path" "$want_sha"
        prev[$update]=$line
    fi
    {
        for entry in "${TABLE[@]}"; do
            IFS='|' read -r rid item kind spec _ <<<"$entry"
            key=$(row_key "$rid" "$spec")
            log=$key.log
            if [[ ${prev[$key]+present} ]]; then
                printf '%s\n' "${prev[$key]}"
            else
                want_rel=$(gate_baseline_rel "$rid")
                if [[ -n $want_rel ]]; then
                    want_path=/work/$want_rel
                else
                    want_path=-
                fi
                want_sha=$(gate_baseline_digest "$rid")
                printf '%s\t%s\tnotrun\t-\tno record\t%s\t%s\t%s\t%s\t%s\n' \
                    "$rid" "$item" "$log" "$revision" "$sha_field" "$want_path" "$want_sha"
            fi
        done
    } >"$RECORDS.tmp" && mv "$RECORDS.tmp" "$RECORDS" || exit 1
    python3 - "$RECORDS" "$GATE_FILTER" "$revision" "$candidate" "$candidate_sha" \
        "$attempt_id" "$stale_discarded" "${#TABLE[@]}" <<'PY'
import csv
from datetime import datetime, timezone
import json
from pathlib import Path
import re
import sys

records, gate_filter, revision, path, sha, attempt_id, discarded, expected = sys.argv[1:]
fields = ("id", "item", "status", "rc", "reason", "log", "revision",
          "candidate_sha256", "baseline_path", "baseline_sha256")
with open(records, newline="") as src:
    gates = [dict(zip(fields, row)) for row in csv.reader(
        src, delimiter="\t", quoting=csv.QUOTE_NONE)]
expected_count = int(expected)
valid_sha = bool(re.fullmatch(r"[0-9a-f]{64}", sha))
baseline_required = {"G15", "G16"}
missing_baseline = [
    g["log"].removesuffix(".log")
    for g in gates
    if g.get("id") in baseline_required
    and not re.fullmatch(r"[0-9a-f]{64}", g.get("baseline_sha256") or "")
]
bad_baseline = [
    g["log"].removesuffix(".log")
    for g in gates
    if (g.get("baseline_sha256") or "") != "-"
    and not re.fullmatch(r"[0-9a-f]{64}", g.get("baseline_sha256") or "")
]
mismatched = [
    g["log"].removesuffix(".log")
    for g in gates
    if g.get("revision") != revision or g.get("candidate_sha256") != sha
]
not_passed = [
    f"{g['log'].removesuffix('.log')}={g['status']}"
    for g in gates
    if g.get("status") != "pass"
]
certified = (bool(revision) and valid_sha and len(gates) == expected_count
             and not mismatched and not bad_baseline and not missing_baseline
             and not not_passed)
if not valid_sha:
    cert_reason = "candidate binary digest missing"
elif len(gates) != expected_count:
    cert_reason = f"gate table count mismatch ({len(gates)} != {expected_count})"
elif mismatched:
    cert_reason = f"identity mismatch: {', '.join(mismatched)}"
elif bad_baseline:
    cert_reason = f"invalid baseline digest: {', '.join(bad_baseline)}"
elif missing_baseline:
    cert_reason = f"baseline digest missing: {', '.join(missing_baseline)}"
elif not_passed:
    cert_reason = f"incomplete or failing gates: {', '.join(not_passed)}"
else:
    cert_reason = "all gates passed for revision and candidate digest"
summary = {
    "generated": datetime.now(timezone.utc).isoformat(timespec="seconds"),
    "attempt_id": attempt_id,
    "filter": gate_filter,
    "revision": revision,
    "candidate": {"path": path, "sha256": sha or None},
    "discarded_stale_rows": int(discarded),
    "certified": certified,
    "certification_reason": cert_reason,
    "gates": gates,
}
tmp = Path(records).with_name("summary.json.tmp")
tmp.write_text(json.dumps(summary, indent=2) + "\n")
tmp.replace(tmp.with_name("summary.json"))
PY
) 9>"$OUT_ROOT/.records.lock"

gate_record || exit 1

overall_fail=0
overall_unmeasured=0

for entry in "${TABLE[@]}"; do
    IFS='|' read -r id item kind spec limit prereq <<<"$entry"
    key=$(row_key "$id" "$spec")
    log=$OUT_ROOT/$key.log
    if [[ $GATE_FILTER != ALL && ,$GATE_FILTER, != *,"$id",* && ,$GATE_FILTER, != *,"$key",* ]]; then
        continue
    fi
    echo "===== $key $item ====="
    if ! prereq_ok "$prereq" "$id"; then
        printf 'Prerequisite missing: %s\n' "$prereq" >"$log"
        gate_record "$key" "$id" "$item" unmeasured 2 "prerequisite missing ($prereq)" "${log##*/}" || exit 1
        overall_unmeasured=1
        continue
    fi

    status=pass
    rc=0
    pre_cand_sha=
    pre_base_rel=
    pre_base_sha=
    if [[ $kind != host ]]; then
        pre_cand_sha=$(qual_binary_sha256 "$candidate_host" 2>/dev/null || true)
        pre_base_rel=$(gate_baseline_rel "$id")
        pre_base_sha=$(gate_baseline_digest "$id")
    fi
    case $kind in
    display)
        gpu=0
        wl=0
        [[ $id = G1 || $id = G2 ]] && gpu=1 wl=1
        QUAL_WITH_GPU=$gpu QUAL_WITH_WAYLAND=$wl \
            timeout "$limit" bash -c 'qual_docker "$@"' _ "${PREFIX}display-gates.sh" "$id" >"$log" 2>&1 || rc=$?
        [[ $rc = 0 ]] || status=fail
        reason="display-gates.sh $id (gpu=$gpu wayland=$wl)"
        ;;
    backends)
        read -r -a args <<<"$spec"
        args[0]=$PREFIX${args[0]}
        reason="backends:"
        : >"$log"
        for be in xvfb xwayland niri sway; do
            required=1
            wl=0
            gpu=0
            if [[ $be = xwayland || $be = niri ]]; then
                [[ $id = G6 || $id = G12 ]] || required=0
                wl=1
                have_gpu && gpu=1
                if ! have_niri_socket; then
                    if ((required)) && [[ $status != fail ]]; then status=unmeasured; fi
                    reason+=" $be=skipped(no host niri socket)"
                    continue
                fi
            fi
            rung_rc=0
            rung_out=$OUT_ROOT/$id-$be
            mkdir -p "$rung_out" || exit 1
            QUAL_WITH_GPU=$gpu QUAL_WITH_WAYLAND=$wl \
                timeout "$limit" bash -c 'qual_docker "$@"' _ "${args[@]}" "$be" \
                >"$rung_out/harness.log" 2>&1 || rung_rc=$?
            case $id in
                G6) native_out=$OUT_ROOT/keyboard ;;
                G12) native_out=$OUT_ROOT/tray-restore ;;
                *) native_out= ;;
            esac
            if [[ -n $native_out && -d $native_out ]]; then
                rm -rf -- "$rung_out/app" && mv -T "$native_out" "$rung_out/app" || exit 1
            fi
            case $rung_rc in
                0) reason+=" $be=pass" ;;
                3)
                    if [[ $id != G6 && $id != G12 ]] &&
                        grep -q '^UNSUPPORTED-RUNG: .' "$rung_out/harness.log"; then
                        reason+=" $be=unsupported"
                        if ((required)) && [[ $status != fail ]]; then status=unmeasured; fi
                    else
                        status=fail
                        reason+=" $be=rc3"
                    fi
                    ;;
                2)
                    if ((required)); then
                        [[ $status = fail ]] || status=unmeasured
                    else
                        status=fail
                    fi
                    reason+=" $be=unmeasured"
                    ;;
                *) status=fail; reason+=" $be=rc$rung_rc" ;;
            esac
            printf '%s: %s (rc=%d)\n' "$be" "${rung_out##*/}/harness.log" "$rung_rc" >>"$log"
        done
        case $status in fail) rc=1 ;; unmeasured) rc=2 ;; esac
        printf '%s\n' "$reason" >>"$log"
        ;;
    script)
        read -r -a args <<<"$spec"
        sc=${args[0]}
        if [[ ! -f $sc ]]; then
            printf 'Harness script not present: %s\n' "$sc" >"$log"
            gate_record "$key" "$id" "$item" unmeasured 2 "harness script not present: $sc" "${log##*/}" || exit 1
            overall_unmeasured=1
            continue
        fi
        args[0]=$PREFIX$sc
        netadmin=0 gpu=0 wl=0
        [[ $id = G13 || $id = G14 ]] && netadmin=1
        [[ $key = G15-hard ]] && gpu=1 wl=1
        QUAL_WITH_NETADMIN=$netadmin QUAL_WITH_GPU=$gpu QUAL_WITH_WAYLAND=$wl \
            timeout "$limit" bash -c 'qual_docker "$@"' _ "${args[@]}" >"$log" 2>&1 || rc=$?
        case $rc in 0) ;; 2) status=unmeasured ;; *) status=fail ;; esac
        reason=$spec
        ;;
    host)
        if [[ ! -f $spec ]]; then
            printf 'Harness script not present: %s\n' "$spec" >"$log"
            gate_record "$key" "$id" "$item" unmeasured 2 "harness script not present: $spec" "${log##*/}" || exit 1
            overall_unmeasured=1
            continue
        fi
        case $spec in
        deps.sh) subdir=deps ;;
        compiler.sh) subdir=compiler ;;
        *) subdir=${spec%.sh} ;;
        esac
        OUT_DIR=$OUT_ROOT/$subdir timeout "$limit" bash "$spec" >"$log" 2>&1 || rc=$?
        [[ $rc = 0 ]] || status=fail
        reason="host bash $spec, outputs $OUT_ROOT/$subdir"
        ;;
    esac

    if [[ $kind != host ]]; then
        post_cand_sha=$(qual_binary_sha256 "$candidate_host" 2>/dev/null || true)
        post_base_rel=$(gate_baseline_rel "$id")
        post_base_sha=$(gate_baseline_digest "$id")
        if [[ $pre_cand_sha != "$candidate_sha" || $post_cand_sha != "$pre_cand_sha" ]]; then
            status=fail
            rc=1
            reason+="; candidate digest mismatch (${pre_cand_sha:-missing} -> ${post_cand_sha:-missing}, attempt ${candidate_sha:-missing})"
        fi
        if [[ $pre_base_rel != "$post_base_rel" || $pre_base_sha != "$post_base_sha" ]]; then
            status=fail
            rc=1
            reason+="; baseline digest mismatch (${pre_base_rel:-none}=$pre_base_sha -> ${post_base_rel:-none}=$post_base_sha)"
        fi
        if [[ $id = G16 && $status = pass ]]; then
            results=$OUT_ROOT/perf/results.kv
            got_cand_sha=$(awk -F= '$1 == "candidate_sha256" {print $2; exit}' "$results" 2>/dev/null || true)
            got_base_sha=$(awk -F= '$1 == "gtk_sha256" {print $2; exit}' "$results" 2>/dev/null || true)
            if [[ $got_cand_sha != "$candidate_sha" || $got_base_sha != "$post_base_sha" ]]; then
                status=fail
                rc=1
                reason+="; perf results digest mismatch (candidate=${got_cand_sha:-missing} gtk=${got_base_sha:-missing})"
            fi
        fi
    fi

    case $status in
    fail) overall_fail=1 ;;
    unmeasured) overall_unmeasured=1 ;;
    esac
    gate_record "$key" "$id" "$item" "$status" "$rc" "$reason" "${log##*/}" || exit 1
done

echo "===== run-all done: summary at $OUT_ROOT/summary.json ====="
if ((overall_fail)); then
    exit 1
fi
if ((overall_unmeasured)); then
    exit 2
fi
exit 0
