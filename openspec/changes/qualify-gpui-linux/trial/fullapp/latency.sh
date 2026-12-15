#!/usr/bin/env bash
# G15: measure control latency under a continuous xray access-log load.
# Usage: latency.sh soft|hard|xvfb|xwayland|niri|sway | latency.sh selftest <rung>
set -uo pipefail

cd "$(dirname -- "$0")" || exit 1
. ./lib.sh
export PYTHONDONTWRITEBYTECODE=1

mode=${1:-hard}
case $mode in
soft|hard)
    if [[ $mode = hard ]]; then
        if [[ ${QUAL_WITH_GPU:-0} != 1 || ${QUAL_WITH_WAYLAND:-0} != 1 ||
            ! -e /dev/dri/renderD128 || ! -S /run/wayland-0 ||
            ! -S /run/user/1000/niri.wayland-0.sock ]]; then
            echo 'UNMEASURED: hard rungs require GPU and host niri sockets' >&2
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

# Keep each rung's output and scratch profiles separate, including backend sockets.
QUAL_GATE=latency
QUAL_OUT=$QUAL_WORK/out/latency/$backend
QUAL_RUN=$QUAL_WORK/run/latency/$backend
mkdir -p "$QUAL_OUT" "$QUAL_RUN" || exit 1
QUAL_HARNESS_LOG=$QUAL_OUT/harness.log
: >"$QUAL_HARNESS_LOG"
rm -f -- "$QUAL_OUT"/run-[0-9]*.json "$QUAL_OUT"/selftest-{candidate,gtk}.json \
    "$QUAL_OUT"/{results,verdict}.json || exit 1
session=$(mktemp -d "$QUAL_RUN/session.XXXXXXXX") || exit 1
QUAL_RUN=$session
candidate=$QUAL_APP_BIN
candidate_id=$QUAL_APP_ID
GTK_BIN=${GTK_BIN:-/work/bin/gtk-0.22.1/v2ray-rs}
XRAY_BIN=${XRAY_BIN:-/work/bin/xray}
access_log=$QUAL_OUT/xray-access.log
return_code=2
reason='latency rung did not complete'
xray_pid=
traffic_pid=

finish() {
    qual_stop_app
    for pid in "$traffic_pid" "$xray_pid"; do
        if [[ -n $pid ]]; then
            kill -TERM "$pid" 2>/dev/null || true
            wait "$pid" 2>/dev/null || true
        fi
    done
    qual_backend_stop
    rm -rf -- "$session"
    local rc=0
    python3 "$QUAL_LIB_DIR/latency_analyze.py" summarize "$backend" "$QUAL_OUT" \
        "$return_code" "$reason" || rc=$?
    exit "$rc"
}
trap finish EXIT
trap 'return_code=2; reason="latency rung interrupted"; exit 2' TERM INT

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
    [[ ${QUAL_WITH_GPU:-0} = 1 && ${QUAL_WITH_WAYLAND:-0} = 1 &&
        -e /dev/dri/renderD128 && -S /run/wayland-0 &&
        -S /run/user/1000/niri.wayland-0.sock ]] ||
        stop_rung 2 'niri requires GPU and host niri sockets'
    ;;
esac
[[ -x $candidate ]] || stop_rung 2 "Candidate binary is missing: $candidate"

if [[ $backend = sway ]]; then
    export QUAL_SWAY_RENDERER=pixman
    export QUAL_USE_VK=1
fi
qual_backend_start "$backend" || stop_rung 2 "Cannot start $backend"
if [[ $backend = sway ]]; then
    export QUAL_VK_FIFO=$QUAL_RUN/wlinject.fifo
fi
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

# Generate real SOCKS connections to a loopback destination. Keep xray and the
# traffic workers alive through calibration, controls, and all ten runs.
if [[ ! -x $XRAY_BIN ]]; then
    XRAY_BIN=$(command -v xray) || stop_rung 2 'No xray binary for the access-log workload'
fi
: >"$access_log" || stop_rung 2 'Cannot open the xray access log'
python3 - "$access_log" "$QUAL_OUT/xray-config.json" <<'PY' || stop_rung 2 'Cannot write xray configuration'
import json
from pathlib import Path
import sys

access_log, config = sys.argv[1:]
Path(config).write_text(json.dumps({
    "log": {"loglevel": "warning", "access": access_log},
    "inbounds": [{"port": 10808, "listen": "127.0.0.1", "protocol": "socks"}],
    "outbounds": [{"protocol": "freedom"}],
}, indent=2) + "\n")
PY
"$XRAY_BIN" run -c "$QUAL_OUT/xray-config.json" >"$QUAL_OUT/xray.log" 2>&1 &
xray_pid=$!
python3 - <<'PY' &
import asyncio
import time

TARGET = 240
WORKERS = 4
STOP = time.monotonic() + 1500


async def worker(index):
    tick = time.monotonic() + index / TARGET
    while tick < STOP:
        await asyncio.sleep(max(0, tick - time.monotonic()))
        writer = None
        try:
            async with asyncio.timeout(1):
                reader, writer = await asyncio.open_connection("127.0.0.1", 10808)
                writer.write(b"\x05\x01\x00")
                await reader.readexactly(2)
                writer.write(b"\x05\x01\x00\x01\x7f\x00\x00\x01\x00\x09")
                await reader.readexactly(4)
        except (OSError, EOFError):
            # Xray records the request even if the loopback destination refuses it.
            pass
        finally:
            if writer is not None:
                writer.close()
        tick = max(tick + WORKERS / TARGET, time.monotonic())


async def main():
    await asyncio.gather(*(worker(i) for i in range(WORKERS)))


asyncio.run(main())
PY
traffic_pid=$!
for ((i=0; i<50; i++)); do
    [[ -s $access_log ]] && break
    sleep 0.1
done
[[ -s $access_log ]] || stop_rung 2 'Xray emitted no access logs'

run_phase() {
    local phase=$1 build=$2 label=$3 rc=0
    QUAL_APP_BIN=$candidate
    QUAL_APP_ID=$candidate_id
    if [[ $build = gtk ]]; then
        QUAL_APP_BIN=$GTK_BIN
        if qual_backend_is_x11; then QUAL_APP_ID=v2ray-rs; fi
    fi
    case_xdg "$label-$build" && qual_fixture || return 1
    qual_start_app
    python3 "$QUAL_LIB_DIR/latency_analyze.py" "$phase" "$backend" "$build" \
        "$QUAL_APP_ID" "$QUAL_APP_TITLE" "$session" "$QUAL_OUT/$label.json" \
        2> >(tee -a "$QUAL_HARNESS_LOG" >&2) || rc=$?
    qual_stop_app
    unset QUAL_APP_PID
    return "$rc"
}

builds=(candidate)
if [[ -x $GTK_BIN ]]; then builds+=(gtk); fi
measure_builds=()
for build in "${builds[@]}"; do
    rc=0
    run_phase control "$build" "selftest-$build" || rc=$?
    ((rc == 0)) || stop_rung "$rc" "$build selftest did not pass; see selftest-$build.json"
    # A native Wayland GTK control can record baseline_unavailable without
    # writing a calibration file. Keep that build out of measurement.
    if [[ $build = gtk && ( $backend = sway || $backend = niri ) && ! -f $session/gtk.json ]]; then
        continue
    fi
    measure_builds+=("$build")
done

if [[ $mode != selftest ]]; then
    run=0
    for ((i=0; i<5; i++)); do
        for build in "${measure_builds[@]}"; do
            ((run+=1))
            rc=0
            run_phase measure "$build" "run-$run" || rc=$?
            ((rc == 0)) || stop_rung "$rc" "$build measurement is incomplete; see run-$run.json"
        done
    done
fi
return_code=0
reason=
qual_log DONE "Measurements and controls: $QUAL_OUT"
exit 0
