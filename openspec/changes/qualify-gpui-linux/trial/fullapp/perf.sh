#!/usr/bin/env bash
# G16: launch, RSS, idle and size compared against the GTK 0.22.1 baseline.
# Ten launches to first frame per build; RSS after 60 s on a steady instance;
# 60 s window-open idle ticks and 60 s tray-only idle ticks; binary bytes.
# Thresholds: startup <= 1.2x GTK median, RSS <= 1.25x GTK, idle <= GTK + 1
# point of one core (one percentage point of one core over the 60 s window);
# size recorded without a threshold.
# Usage: perf.sh [sway|xvfb|xwayland|niri]   (default sway: close-to-tray works)
set -uo pipefail

cd "$(dirname "$0")" || exit 1
. ./lib.sh

backend=${1:-sway}
RUNS=${PERF_RUNS:-10}
CANDIDATE_BIN=${CANDIDATE_BIN:-$QUAL_APP_BIN}
if [[ -z ${GTK_BIN:-} ]]; then
    if [[ -x /work/bin/gtk-keyed/v2ray-rs ]]; then
        GTK_BIN=/work/bin/gtk-keyed/v2ray-rs
    else
        GTK_BIN=/work/bin/gtk-0.22.1/v2ray-rs
    fi
fi
IDLE_BUDGET_POINTS=1.0

qual_setup_gate perf
: >"$QUAL_OUT/results.kv"
emit_result() { printf '%s\n' "$1" >>"$QUAL_OUT/results.kv"; }

missing=()
[[ -x $CANDIDATE_BIN ]] || missing+=("candidate binary $CANDIDATE_BIN")
[[ -x $GTK_BIN ]] || missing+=("GTK baseline binary $GTK_BIN")
for cmd in ps stat getconf awk python3 identify sha256sum date sleep sort tr head seq; do
    command -v "$cmd" >/dev/null 2>&1 || missing+=("comparator $cmd")
done
if (( ${#missing[@]} )); then
    printf '%s\n' "${missing[@]}" >"$QUAL_OUT/UNMEASURED"
    [[ -x $GTK_BIN ]] || printf 'no GTK baseline binary at %s\n' "$GTK_BIN" >"$QUAL_OUT/UNMEASURED-gtk"
    qual_log UNMEASURED "missing prerequisites: ${missing[*]}"
    exit 2
fi
candidate_sha=$(qual_binary_sha256 "$CANDIDATE_BIN") || {
    qual_log UNMEASURED "cannot read candidate digest: $CANDIDATE_BIN"
    exit 2
}
gtk_sha=$(qual_binary_sha256 "$GTK_BIN") || {
    qual_log UNMEASURED "cannot read GTK baseline digest: $GTK_BIN"
    exit 2
}
emit_result "candidate_bin=$CANDIDATE_BIN"
emit_result "candidate_sha256=$candidate_sha"
emit_result "gtk_bin=$GTK_BIN"
emit_result "gtk_sha256=$gtk_sha"
qual_log SETUP "backend=$backend runs=$RUNS candidate=$CANDIDATE_BIN sha256=$candidate_sha gtk=$GTK_BIN sha256=$gtk_sha"

qual_backend_start "$backend" || exit 1
if [[ $backend = sway ]]; then
    sock=$(ls -t "$XDG_RUNTIME_DIR"/wayland-* 2>/dev/null | head -n1)
    [[ -n $sock ]] && export WAYLAND_DISPLAY=$sock
fi
trap 'qual_stop_app; qual_stop_watcher; qual_backend_stop' EXIT

QUAL_SESSION_ADDR=${DBUS_SESSION_BUS_ADDRESS:-}
qual_case_xdg() {
    qual_env_xdg "$1"
    [[ -n $QUAL_SESSION_ADDR ]] && export DBUS_SESSION_BUS_ADDRESS=$QUAL_SESSION_ADDR
    return 0
}

CLK=$(getconf CLK_TCK)

first_frame_ms() { # $1 = spawn time in ns; echoes ms to first nonblank frame
    local t0=$1 waited=0 ts
    while ((waited < QUAL_WINDOW_WAIT * 10)); do
        if qual_capture_frame probe && qual_frame_nonblank "$QUAL_OUT/frames/probe.png"; then
            ts=$(date +%s%N)
            echo $(((ts - t0) / 1000000))
            return 0
        fi
        sleep 0.15
        waited=$((waited + 1))
    done
    return 1
}

app_ticks() { # utime + stime of the app process, in clock ticks
    awk '{print $14 + $15}' "/proc/$1/stat" 2>/dev/null || echo 0
}

median() {
    printf '%s\n' "$@" | sort -n | awk '{a[NR]=$1} END{if (NR % 2) print a[(NR + 1) / 2]; else print int((a[NR / 2] + a[NR / 2 + 1]) / 2)}'
}

measure_build() { # measure_build <bin> <tag> <app-id>
    local bin=$1 tag=$2 app_id=$3
    QUAL_APP_BIN=$bin
    QUAL_APP_ID=$app_id
    local -a starts=()
    local i t0 ms

    # ten launches to first frame
    for i in $(seq 1 "$RUNS"); do
        qual_case_xdg "$tag-launch-$i"
        qual_fixture
        t0=$(date +%s%N)
        qual_start_app
        if ms=$(first_frame_ms "$t0"); then
            starts+=("$ms")
            emit_result "${tag}_launch${i}_first_frame_ms"="$ms"
        else
            qual_fail "$tag launch $i: no first frame within ${QUAL_WINDOW_WAIT}s"
        fi
        qual_stop_app
    done

    if (( ${#starts[@]} > 0 )); then
        MED_START=$(median "${starts[@]}")
        emit_result "${tag}_startup_median_ms"="$MED_START"
    else
        MED_START=""
    fi

    # steady instance: RSS after 60 s, then idle legs
    qual_stop_watcher
    qual_case_xdg "$tag-steady"
    qual_fixture
    qual_start_watcher
    qual_start_app --tray
    if ! qual_wait_window; then
        qual_fail "$tag steady instance: no window"
        qual_stop_app
        qual_stop_watcher
        return 1
    fi
    local pid=$QUAL_APP_PID
    local ticks0 rss ticks1 ticks2 ticks3
    ticks0=$(app_ticks "$pid")
    sleep 60
    rss=$(ps -o rss= -p "$pid" 2>/dev/null | tr -d ' ')
    ticks1=$(app_ticks "$pid")
    if [[ -n ${rss:-} ]]; then
        emit_result "${tag}_rss_after_60s_kb"="$rss"
        RSS_KB=$rss
    else
        qual_fail "$tag: RSS unavailable after 60 s"
        emit_result "${tag}_rss_after_60s_kb"="unavailable"
        RSS_KB=""
    fi

    # window-open idle ticks over the same settled window
    OPEN_IDLE_PCT=$(awk "BEGIN{printf \"%.2f\", ($ticks1 - $ticks0) / ($CLK * 60) * 100}")
    emit_result "${tag}_idle_window_open_pct"="$OPEN_IDLE_PCT"

    # tray-only: close parks the window, the process stays alive
    qual_close_window
    sleep 2
    if [[ $(qual_window_count) = 0 ]] && kill -0 "$pid" 2>/dev/null; then
        qual_log PASS "$tag: window parked to tray, process alive"
        ticks2=$(app_ticks "$pid")
        sleep 60
        if kill -0 "$pid" 2>/dev/null; then
            ticks3=$(app_ticks "$pid")
            TRAY_IDLE_PCT=$(awk "BEGIN{printf \"%.2f\", ($ticks3 - $ticks2) / ($CLK * 60) * 100}")
            emit_result "${tag}_idle_tray_only_pct"="$TRAY_IDLE_PCT"
        else
            qual_fail "$tag: process died during the tray-only idle window"
            TRAY_IDLE_PCT=""
        fi
    else
        qual_fail "$tag: close-to-tray failed (count=$(qual_window_count))"
        TRAY_IDLE_PCT=""
        emit_result "${tag}_idle_tray_only_pct"="unmeasured"
    fi

    qual_stop_app
    qual_stop_watcher
    BYTES=$(stat -c %s "$bin" 2>/dev/null || echo 0)
    emit_result "${tag}_binary_bytes"="$BYTES"
}

CAND_ID=$QUAL_APP_ID
OPEN_IDLE_PCT=""
TRAY_IDLE_PCT=""
RSS_KB=0
BYTES=0
MED_START=""

measure_build "$CANDIDATE_BIN" candidate "$CAND_ID"
C_START=$MED_START
C_RSS=$RSS_KB
C_OPEN=$OPEN_IDLE_PCT
C_TRAY=$TRAY_IDLE_PCT
C_BYTES=$BYTES

G_START=""
G_RSS=""
G_OPEN=""
G_TRAY=""
G_BYTES=0
if qual_backend_is_x11; then GTK_ID="v2ray-rs"; else GTK_ID=$CAND_ID; fi
if [[ -x $GTK_BIN ]]; then
    measure_build "$GTK_BIN" gtk "$GTK_ID"
    G_START=$MED_START
    G_RSS=$RSS_KB
    G_OPEN=$OPEN_IDLE_PCT
    G_TRAY=$TRAY_IDLE_PCT
    G_BYTES=$BYTES
else
    printf 'no GTK baseline binary at %s\n' "$GTK_BIN" >"$QUAL_OUT/UNMEASURED-gtk"
    qual_log UNMEASURED "GTK baseline binary missing at $GTK_BIN"
    exit 2
fi

# --- gate checks -----------------------------------------------------------------

current_candidate_sha=$(qual_binary_sha256 "$CANDIDATE_BIN" 2>/dev/null || true)
current_gtk_sha=$(qual_binary_sha256 "$GTK_BIN" 2>/dev/null || true)
[[ $current_candidate_sha = "$candidate_sha" ]] ||
    qual_fail "candidate binary digest changed during measurement ($candidate_sha -> ${current_candidate_sha:-missing})"
[[ $current_gtk_sha = "$gtk_sha" ]] ||
    qual_fail "GTK baseline digest changed during measurement ($gtk_sha -> ${current_gtk_sha:-missing})"

if [[ -n ${G_START:-} && -n ${C_START:-} ]]; then
    if awk "BEGIN{exit !($C_START <= 1.2 * $G_START)}"; then
        qual_log PASS "startup median ${C_START}ms <= 1.2x GTK ${G_START}ms"
    else
        qual_fail "startup median ${C_START}ms > 1.2x GTK ${G_START}ms"
    fi
    if [[ -n ${C_RSS:-} && -n ${G_RSS:-} ]]; then
        if awk "BEGIN{exit !($C_RSS <= 1.25 * $G_RSS)}"; then
            qual_log PASS "RSS ${C_RSS}kB <= 1.25x GTK ${G_RSS}kB"
        else
            qual_fail "RSS ${C_RSS}kB > 1.25x GTK ${G_RSS}kB"
        fi
    fi
    if [[ -n ${G_OPEN:-} && -n ${C_OPEN:-} ]] \
        && awk "BEGIN{exit !($C_OPEN <= $G_OPEN + $IDLE_BUDGET_POINTS)}"; then
        qual_log PASS "window-open idle ${C_OPEN}% <= GTK ${G_OPEN}% + $IDLE_BUDGET_POINTS"
    else
        qual_fail "window-open idle ${C_OPEN:-?}% > GTK ${G_OPEN:-?}% + $IDLE_BUDGET_POINTS"
    fi
    if [[ -n ${G_TRAY:-} && -n ${C_TRAY:-} ]] \
        && awk "BEGIN{exit !($C_TRAY <= $G_TRAY + $IDLE_BUDGET_POINTS)}"; then
        qual_log PASS "tray-only idle ${C_TRAY}% <= GTK ${G_TRAY}% + $IDLE_BUDGET_POINTS"
    else
        qual_fail "tray-only idle ${C_TRAY:-?}% > GTK ${G_TRAY:-?}% + $IDLE_BUDGET_POINTS"
    fi
fi
qual_log DATA "binary bytes: candidate=$C_BYTES gtk=$G_BYTES (no threshold)"

python3 - "$QUAL_OUT/results.kv" "$QUAL_OUT/results.json" <<'PY_JSON'
import json
import sys

out = {}
for line in open(sys.argv[1]):
    line = line.rstrip("\n")
    if line and not line.startswith("#"):
        key, _, value = line.partition("=")
        out[key] = value
with open(sys.argv[2], "w") as fh:
    fh.write(json.dumps(out, indent=1, sort_keys=True) + "\n")
PY_JSON

qual_summary
rc=$?
qual_log DONE "raw numbers and logs in $QUAL_OUT"
exit $rc
