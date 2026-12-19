#!/usr/bin/env bash
# G15: measure control latency under the design workload (200 log lines/s +
# 100 keyed probe updates/s) across GPUI candidate and keyed-label GTK baseline.
# Usage: latency.sh soft|hard|xvfb|xwayland|niri|sway | latency.sh selftest <rung>
set -uo pipefail

cd "$(dirname -- "$0")" || exit 1
. ./lib.sh
export PYTHONDONTWRITEBYTECODE=1

mode=${1:-hard}
case $mode in
soft|hard)
    if [[ $mode = hard ]]; then
        if [[ ${QUAL_WITH_GPU:-0} != 1 || ! -e /dev/dri/renderD128 ]]; then
            echo 'UNMEASURED: hard rungs require the GPU render node' >&2
            exit 2
        fi
        rungs=(xwayland niri)
    else
        rungs=(xvfb sway)
    fi
    result=0
    for rung in "${rungs[@]}"; do
        rc=0
        bash "$QUAL_LIB_DIR/latency.sh" "$rung" || rc=$?
        case $rc in
            0) ;;
            2|3) ((result == 1)) || result=2 ;;
            *) result=1 ;;
        esac
    done
    exit "$result"
    ;;
selftest) backend=${2:-} ;;
*) backend=$mode ;;
esac
case $backend in xvfb|xwayland|niri|sway) ;; *) echo 'Invalid latency rung' >&2; exit 1 ;; esac

# Keep each invocation's output and scratch profiles separate, including backend sockets.
QUAL_GATE=latency
base_out=$QUAL_OUT_ROOT/latency/$backend
base_run=$QUAL_WORK/run/latency/$backend
mkdir -p "$base_out" "$base_run" || exit 1
QUAL_OUT=$(mktemp -d "$base_out/invocation.XXXXXXXX") || exit 1
QUAL_RUN=$(mktemp -d "$base_run/session.XXXXXXXX") || exit 1
QUAL_HARNESS_LOG=$QUAL_OUT/harness.log
: >"$QUAL_HARNESS_LOG"
session=$QUAL_RUN
run_mode=measure
if [[ $mode = selftest ]]; then run_mode=selftest; fi
candidate=$QUAL_APP_BIN
candidate_id=$QUAL_APP_ID
GTK_BIN=${GTK_BIN:-/work/bin/gtk-keyed/v2ray-rs}
return_code=2
reason='latency rung did not complete'

finish() {
    qual_stop_app
    qual_backend_stop
    rm -rf -- "$session"
    [[ -z ${QUAL_RUNTIME_ROOT:-} ]] || rm -rf -- "$QUAL_RUNTIME_ROOT"
    local rc=0
    python3 "$QUAL_LIB_DIR/latency_analyze.py" summarize "$backend" "$QUAL_OUT" \
        "$return_code" "$reason" "$run_mode" || rc=$?
    exit "$rc"
}
trap finish EXIT
trap 'return_code=2; reason="latency rung interrupted"; exit 2' TERM INT

QUAL_RUNTIME_ROOT=
if [[ $backend != xvfb ]]; then
    QUAL_RUNTIME_ROOT=$(mktemp -d "$QUAL_WORK/run/rt.XXXXXXXX") || exit 1
    export QUAL_SHORT_RUNTIME=$QUAL_RUNTIME_ROOT
fi

stop_rung() {
    return_code=$1
    reason=$2
    qual_log DONE "$reason"
    exit "$return_code"
}

case $backend in
xwayland)
    [[ ${QUAL_WITH_GPU:-0} = 1 && -e /dev/dri/renderD128 ]] ||
        stop_rung 2 'xwayland requires the hardware render node'
    ;;
niri)
    if [[ ${QUAL_WITH_WAYLAND:-0} = 1 ]]; then
        [[ ${QUAL_WITH_GPU:-0} = 1 &&
            -e /dev/dri/renderD128 && -S /run/wayland-0 &&
            -S /run/user/1000/niri.wayland-0.sock ]] ||
            stop_rung 2 'niri requires GPU and host niri sockets'
    fi
    ;;
esac
[[ -x $candidate ]] || stop_rung 2 "Candidate binary is missing: $candidate"

if [[ ($backend = sway || $backend = niri) && ${QUAL_WITH_GPU:-0} != 1 ]]; then
    export QUAL_SWAY_RENDERER=pixman
fi
if [[ $backend = sway || $backend = niri ]]; then
    export QUAL_USE_VK=1
    export QUAL_VK_FIFO=$QUAL_RUN/wlinject.fifo
fi
qual_backend_start "$backend" || stop_rung 2 "Cannot start $backend"
backend_display=${WAYLAND_DISPLAY:-}
backend_sway=${SWAYSOCK:-}
backend_niri=${NIRI_SOCKET:-}
if [[ $backend = xwayland ]]; then
    for sock in "$QUAL_BACKEND_RUNTIME"/sway-ipc.*.sock; do
        if [[ -S $sock ]]; then
            backend_sway=$sock
            break
        fi
    done
    [[ -n $backend_sway ]] || stop_rung 2 'Cannot find outer sway IPC socket'
    export QUAL_CAPTURE_WAYLAND_DISPLAY
fi

# Reset absolute socket paths before lib.sh links them into each new app profile.
case_xdg() {
    if [[ -n $backend_display ]]; then export WAYLAND_DISPLAY=$backend_display; fi
    if [[ -n $backend_sway ]]; then export SWAYSOCK=$backend_sway; fi
    if [[ -n $backend_niri ]]; then export NIRI_SOCKET=$backend_niri; fi
    qual_env_xdg "$1"
}
case_xdg prereq
if [[ $backend != xvfb ]]; then
    rc=0
    python3 "$QUAL_LIB_DIR/latency_capture.py" "$backend" || rc=$?
    case $rc in
        0) ;;
        3) stop_rung 3 'A required Wayland global is missing' ;;
        *) stop_rung 2 'Cannot inspect Wayland capture and input globals' ;;
    esac
fi

run_phase() {
    local phase=$1 build=$2 label=$3 rc=0
    local stats_file=$QUAL_OUT/$label-workload.json
    rm -f -- "$stats_file"
    QUAL_APP_BIN=$candidate
    QUAL_APP_ID=$candidate_id
    if [[ $build = gtk ]]; then
        QUAL_APP_BIN=$GTK_BIN
        if qual_backend_is_x11; then QUAL_APP_ID=v2ray-rs; fi
    fi
    case_xdg "$label-$build" && qual_fixture || return 1
    if [[ ${QUAL_WORKLOAD_OFF:-} == 1 ]]; then
        export V2RAY_RS_QUAL_WORKLOAD=0
    else
        export V2RAY_RS_QUAL_WORKLOAD=1
    fi
    V2RAY_RS_QUAL_STATS=$stats_file qual_start_app
    # Owner decision C1: latency_analyze.py samples the main thread through this pid.
    export QUAL_APP_PID
    python3 "$QUAL_LIB_DIR/latency_analyze.py" "$phase" "$backend" "$build" \
        "$QUAL_APP_ID" "$QUAL_APP_TITLE" "$session" "$QUAL_OUT/$label.json" "$stats_file" \
        2> >(tee -a "$QUAL_HARNESS_LOG" >&2) || rc=$?
    qual_stop_app
    unset QUAL_APP_PID
    return "$rc"
}

builds=()
if [[ -z ${QUAL_BUILDS:-} ]]; then
    builds=(candidate)
    if [[ -x $GTK_BIN ]]; then builds+=(gtk); fi
else
    IFS=, read -r -a requested <<<"$QUAL_BUILDS"
    for build in "${requested[@]}"; do
        case $build in
            candidate) builds+=(candidate) ;;
            gtk)
                [[ -x $GTK_BIN ]] || stop_rung 2 "GTK binary is missing: $GTK_BIN"
                builds+=(gtk)
                ;;
            *) stop_rung 2 "Unknown build in QUAL_BUILDS: $build" ;;
        esac
    done
fi
[[ ${#builds[@]} -gt 0 ]] || stop_rung 2 'QUAL_BUILDS selects no build'
measure_builds=()
for build in "${builds[@]}"; do
    rc=0
    run_phase control "$build" "selftest-$build" || rc=$?
    ((rc == 0)) || stop_rung "$rc" "$build selftest did not pass; see selftest-$build.json"
    measure_builds+=("$build")
done

runs=${QUAL_RUNS:-5}
[[ $runs =~ ^[1-9][0-9]*$ ]] || stop_rung 2 "Invalid QUAL_RUNS: $runs"
if [[ $mode != selftest ]]; then
    run=0
    for ((i=0; i<runs; i++)); do
        for build in "${measure_builds[@]}"; do
            ((run+=1))
            rc=0
            run_phase measure "$build" "run-$run" || rc=$?
            if ((rc != 0)); then
                qual_log NOTE "$build run-$run recorded rc=$rc; continuing rung"
            fi
        done
    done
fi
return_code=0
reason=
qual_log DONE "Measurements and controls: $QUAL_OUT"
exit 0
