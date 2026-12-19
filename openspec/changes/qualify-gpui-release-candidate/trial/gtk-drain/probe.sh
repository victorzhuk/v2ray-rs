#!/usr/bin/env bash
# Container side of the GTK feed drain diagnosis.
#
# Starts one build on one rung with the design workload, samples the workload
# counters at two instants and writes one JSON record per run to
# /work/out/gtk-drain/<config>/record.json. Unscored: the probe writes no gate
# record and never merges into a summary.
#
# Usage: probe.sh <config> [key=value ...]
#   rung=xvfb|sway|xwayland|niri   backend to start
#   build=gtk|candidate            binary to run
#   capture=0|1                    repeat the harness capture during the run
#   capture_fps=<n>                0 keeps the harness rate, n paces grim
#   sway_renderer=<name>           outer headless sway renderer
#   sway_mode=<WxH@RHz>            outer headless sway output mode
#   gsk_renderer=<name>            GTK renderer override
#   wayland_debug=0|1              WAYLAND_DEBUG=1 on the app only
#   inject=0|1                     replay the measure-phase keyed input for the whole window
#   gdk_debug=auto|<value>         GDK_DEBUG on the app only, auto = renderer on GTK rows
#   sampler=0|1                    per-thread CPU sampler
#   maps=0|1                       /proc/<pid>/maps at maps_at
#   t1=10 t2=70 maps_at=30         sample instants in seconds after the reference
#   gtk_bin=<path> candidate_bin=<path>
set -uo pipefail

. /work/fullapp/lib.sh
export PYTHONDONTWRITEBYTECODE=1

config=${1:-}
[[ -n $config ]] || {
    echo 'usage: probe.sh <config> [key=value ...]' >&2
    exit 1
}
shift || true

rung=
build=gtk
capture=0
capture_fps=0
sway_renderer=
sway_mode=
gsk_renderer=
wayland_debug=0
inject=0
gdk_debug=auto
sampler=1
maps=1
t1=10
t2=70
maps_at=30
gtk_bin=/work/bin/gtk-keyed/v2ray-rs
candidate_bin=/work/bin/candidate/v2ray-rs

for arg in "$@"; do
    key=${arg%%=*}
    value=${arg#*=}
    case $key in
    rung | build | capture | capture_fps | sway_renderer | sway_mode | gsk_renderer | \
        wayland_debug | inject | gdk_debug | sampler | maps | t1 | t2 | maps_at | gtk_bin | \
        candidate_bin)
        printf -v "$key" '%s' "$value"
        ;;
    *)
        echo "unknown probe setting: $key" >&2
        exit 1
        ;;
    esac
done

case $rung in xvfb | sway | xwayland | niri) ;; *)
    echo "unknown rung: ${rung:-<empty>}" >&2
    exit 1
    ;;
esac
case $build in gtk | candidate) ;; *)
    echo "unknown build: $build" >&2
    exit 1
    ;;
esac
for number in "$t1" "$t2" "$maps_at" "$capture_fps" "$capture" "$sampler" "$maps" "$wayland_debug" "$inject"; do
    [[ $number =~ ^[0-9]+$ ]] || {
        echo "not a number: $number" >&2
        exit 1
    }
done
((t1 < t2)) || {
    echo "t1 must be smaller than t2" >&2
    exit 1
}
((maps_at > t1 && maps_at < t2)) || {
    echo "maps_at must lie between t1 and t2" >&2
    exit 1
}

# --- output and run tree -----------------------------------------------------

QUAL_GATE=gtk-drain
QUAL_OUT=$QUAL_OUT_ROOT/gtk-drain/$config
QUAL_RUN=$QUAL_WORK/run/gtk-drain/$config
mkdir -p "$QUAL_OUT" "$QUAL_RUN" "$QUAL_WORK/run" || exit 1
QUAL_HARNESS_LOG=$QUAL_OUT/harness.log
: >"$QUAL_HARNESS_LOG"
: >"$QUAL_OUT/fields.tsv"

field() {
    local value=${2//$'\t'/ }
    value=${value//$'\n'/ }
    printf '%s\t%s\n' "$1" "$value" >>"$QUAL_OUT/fields.tsv"
}

field config "$config"
field rung "$rung"
field build "$build"
field capture "$capture"
field capture_fps "$capture_fps"
field sway_renderer "$sway_renderer"
field sway_mode "$sway_mode"
field gsk_renderer "$gsk_renderer"
field wayland_debug "$wayland_debug"
field inject "$inject"
field gdk_debug "$gdk_debug"
field sampler "$sampler"
field maps "$maps"
field t1 "$t1"
field t2 "$t2"
field maps_at "$maps_at"
field gpu_node "$([[ -e /dev/dri/renderD128 ]] && echo 1 || echo 0)"
field cpu_max "$(cat /sys/fs/cgroup/cpu.max 2>/dev/null || echo unknown)"
field started_utc "$(date -u +%Y-%m-%dT%H:%M:%SZ)"

stats_file=$QUAL_OUT/workload.json
app_log=$QUAL_OUT/app-$QUAL_GATE.log
sampler_pid=
capture_pid=
inject_pid=
record_written=0

# --- record assembly ---------------------------------------------------------

write_record() {
    ((record_written)) && return 0
    record_written=1
    python3 - "$QUAL_OUT" <<'PY'
import json
import os
import sys

out = sys.argv[1]


def read_json(name):
    try:
        with open(os.path.join(out, name)) as fh:
            return json.load(fh)
    except (OSError, ValueError):
        return None


def read_lines(name, limit):
    try:
        with open(os.path.join(out, name)) as fh:
            return [line.rstrip("\n") for line in fh.readlines()[:limit]]
    except OSError:
        return []


fields = {}
try:
    with open(os.path.join(out, "fields.tsv")) as fh:
        for line in fh:
            key, _, value = line.rstrip("\n").partition("\t")
            fields[key] = value
except OSError:
    pass


def as_int(key):
    try:
        return int(fields[key])
    except (KeyError, ValueError):
        return None


def counter(doc, key):
    value = (doc or {}).get(key)
    return value if isinstance(value, (int, float)) else None


t1 = as_int("t1")
t2 = as_int("t2")
sample_t1 = read_json(f"workload-{t1}.json")
sample_t2 = read_json(f"workload-{t2}.json")

workload = {
    "reference": fields.get("reference"),
    "t1_s": t1,
    "t2_s": t2,
    "sample_t1": sample_t1,
    "sample_t2": sample_t2,
    "log_lines_t1": counter(sample_t1, "log_lines"),
    "log_lines_t2": counter(sample_t2, "log_lines"),
    "probe_updates_t1": counter(sample_t1, "probe_updates"),
    "probe_updates_t2": counter(sample_t2, "probe_updates"),
}
lines_1, lines_2 = workload["log_lines_t1"], workload["log_lines_t2"]
probes_1, probes_2 = workload["probe_updates_t1"], workload["probe_updates_t2"]
elapsed_1, elapsed_2 = counter(sample_t1, "elapsed_s"), counter(sample_t2, "elapsed_s")
if None not in (lines_1, lines_2, probes_1, probes_2, elapsed_1, elapsed_2) and elapsed_2 > elapsed_1:
    window = elapsed_2 - elapsed_1
    workload["window_s"] = round(window, 3)
    workload["log_lines_per_s"] = round((lines_2 - lines_1) / window, 3)
    workload["probe_updates_per_s"] = round((probes_2 - probes_1) / window, 3)

callbacks_1, callbacks_2 = as_int("frame_callbacks_t1"), as_int("frame_callbacks_t2")
frame_callbacks = None
if callbacks_1 is not None and callbacks_2 is not None and t1 is not None and t2 and t2 > t1:
    frame_callbacks = {
        "t1": callbacks_1,
        "t2": callbacks_2,
        "per_s": round((callbacks_2 - callbacks_1) / (t2 - t1), 3),
        "app_log_bytes_t1": as_int("app_log_bytes_t1"),
        "app_log_bytes_t2": as_int("app_log_bytes_t2"),
    }

outer_outputs = []
raw_outputs = read_json("outer-outputs.json")
for item in raw_outputs if isinstance(raw_outputs, list) else []:
    if not isinstance(item, dict):
        continue
    mode = item.get("current_mode") or {}
    outer_outputs.append({
        "name": item.get("name"),
        "width": mode.get("width"),
        "height": mode.get("height"),
        "refresh_mhz": mode.get("refresh"),
    })

libraries = read_lines("maps.txt", 400)
mesa_keys = ("libGL", "libEGL", "libgbm", "gallium", "swrast", "/dri/", "vulkan", "libvulkan")
maps = {
    "libraries": libraries,
    "gtk": any(os.path.basename(path).startswith("libgtk-4") for path in libraries),
    "adwaita": any(os.path.basename(path).startswith("libadwaita") for path in libraries),
    "mesa": sorted(path for path in libraries if any(key in path for key in mesa_keys)),
}

sampler_doc = read_json("sampler.json") or {}
sampler = {key: sampler_doc.get(key) for key in ("pid", "interval_s", "samples", "exited", "summary")}

inject = None
if fields.get("inject") == "1":
    doc = read_json("inject.json") or {}
    first_tap = doc.get("first_tap_epoch")
    reference_epoch = as_int("reference_epoch")
    first_tap_s = None
    if isinstance(first_tap, (int, float)) and reference_epoch is not None:
        first_tap_s = round(first_tap - reference_epoch, 3)
    inject = {
        "taps": doc.get("taps"),
        "per_s": doc.get("per_s"),
        "first_tap_s": first_tap_s,
        "plan_taps": doc.get("plan_taps"),
        "setup_taps": doc.get("setup_taps"),
        "span_s": doc.get("span_s"),
        "period_ms": doc.get("period_ms"),
        "steps": doc.get("steps"),
        "ready": doc.get("ready"),
        "fifo": doc.get("fifo"),
        "errors": doc.get("errors"),
    }

record = {
    "config": fields.get("config"),
    "rung": fields.get("rung"),
    "build": fields.get("build"),
    "binary": fields.get("binary"),
    "binary_sha256": fields.get("binary_sha256"),
    "app_id": fields.get("app_id"),
    "conditions": {
        key: fields.get(key)
        for key in (
            "capture", "capture_fps", "sway_renderer", "sway_mode", "gsk_renderer",
            "wayland_debug", "gdk_debug", "sampler", "maps", "gpu_node", "cpu_max",
            "nested", "host_wayland_socket", "outer_sway_config",
        )
    },
    "outer_outputs": outer_outputs,
    "workload": workload,
    "frame_callbacks": frame_callbacks,
    "sampler": sampler,
    "capture": read_json("capture.json"),
    "maps": maps,
    "gdk_renderer_lines": read_lines("gdk.txt", 40),
    "app": {
        "pid": fields.get("app_pid"),
        "alive_at_t1": fields.get("app_alive_at_t1"),
        "alive_at_t2": fields.get("app_alive_at_t2"),
    },
    "status": fields.get("status"),
    "reason": fields.get("reason"),
    "probe_exit": as_int("probe_exit"),
    "started_utc": fields.get("started_utc"),
    "reference_utc": fields.get("reference_utc"),
}
if inject is not None:
    record["inject"] = inject

with open(os.path.join(out, "record.json"), "w") as fh:
    json.dump(record, fh, indent=2)
    fh.write("\n")
PY
}

cleanup() {
    stop_injector
    if [[ -n $capture_pid ]]; then
        kill -TERM "$capture_pid" 2>/dev/null || true
        wait "$capture_pid" 2>/dev/null || true
    fi
    if [[ -n $sampler_pid ]]; then
        kill -TERM "$sampler_pid" 2>/dev/null || true
        wait "$sampler_pid" 2>/dev/null || true
    fi
    qual_stop_app
    qual_backend_stop
    [[ -z ${QUAL_RUNTIME_ROOT:-} ]] || rm -rf -- "$QUAL_RUNTIME_ROOT"
    rm -rf -- "$QUAL_RUN"
}
trap 'cleanup; write_record' EXIT

# The injector writes its record on SIGTERM, so the probe waits for it before
# write_record reads inject.json.
stop_injector() {
    [[ -n $inject_pid ]] || return 0
    kill -TERM "$inject_pid" 2>/dev/null || true
    wait "$inject_pid" 2>/dev/null || true
    inject_pid=
}

stop_probe() {
    field status "$1"
    field reason "$2"
    field probe_exit "$3"
    qual_log DONE "status=$1 reason=$2"
    exit "$3"
}

# --- helpers -----------------------------------------------------------------

sleep_until() {
    local target=$1 now
    now=$(date +%s)
    while ((now < target)); do
        sleep "$((target - now))"
        now=$(date +%s)
    done
}

read_stats() {
    python3 -c 'import json, sys
try:
    with open(sys.argv[1]) as fh:
        doc = json.load(fh)
    print(doc["log_lines"], doc["probe_updates"])
except (OSError, ValueError, KeyError):
    pass' "$1" 2>/dev/null
}

# The workload counts as running once two readings of the stats file differ.
wait_stats_advance() {
    local deadline=$((SECONDS + 60)) last= current=
    while ((SECONDS < deadline)); do
        if [[ -s $stats_file ]]; then
            current=$(read_stats "$stats_file")
            if [[ -n $current ]]; then
                [[ -n $last && $current != "$last" ]] && return 0
                last=$current
            fi
        fi
        qual_app_alive || return 1
        sleep 0.2
    done
    return 1
}

# --- prerequisites -----------------------------------------------------------

if [[ $rung = xwayland || $rung = niri ]]; then
    if [[ ${QUAL_WITH_GPU:-0} != 1 || ! -e /dev/dri/renderD128 ]]; then
        stop_probe unmeasured "$rung requires the hardware render node" 2
    fi
fi
field host_wayland_socket "$([[ -e /run/wayland-0 ]] && echo 1 || echo 0)"

if [[ $build = gtk ]]; then
    app_bin=$gtk_bin
else
    app_bin=$candidate_bin
fi
if [[ ! -x $app_bin ]]; then
    stop_probe unmeasured "binary missing: $app_bin" 2
fi
field binary "$app_bin"
field binary_sha256 "$(qual_binary_sha256 "$app_bin" || echo missing)"

if [[ -n $sway_renderer ]]; then
    export QUAL_SWAY_RENDERER=$sway_renderer
elif [[ ($rung = sway || $rung = niri) && ${QUAL_WITH_GPU:-0} != 1 ]]; then
    export QUAL_SWAY_RENDERER=pixman
fi

# lib.sh starts the outer headless sway with an empty configuration, so the
# probe supplies its own configuration file when a row needs an output mode.
outer_sway_config=/dev/null
if [[ -n $sway_mode ]]; then
    outer_sway_config=$QUAL_RUN/sway-output.conf
    {
        printf 'output HEADLESS-1 mode %s\n' "$sway_mode"
        printf 'output HEADLESS-1 position 0 0\n'
    } >"$outer_sway_config"
fi
field outer_sway_config "$outer_sway_config"

qual_start_headless_sway() {
    unset DISPLAY SWAYSOCK WAYLAND_DISPLAY
    local sway_bin=/work/bin/sway
    if [[ ! -x $sway_bin ]]; then
        sway_bin=$XDG_RUNTIME_DIR/sway-bin
        cp /usr/bin/sway "$sway_bin"
        chmod 755 "$sway_bin"
    fi
    if [[ -n ${QUAL_SWAY_RENDERER:-} ]]; then
        export WLR_RENDERER=$QUAL_SWAY_RENDERER
    else
        unset WLR_RENDERER
    fi
    WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 \
        "$sway_bin" --unsupported-gpu -c "$outer_sway_config" \
        >>"$QUAL_OUT/outer-sway.log" 2>&1 &
    QUAL_BACKEND_PID=$!
    local i=0 sock=""
    while ((i < 50)); do
        sock=$(qual_newest_socket "$XDG_RUNTIME_DIR" 'wayland-*')
        [[ -n $sock ]] && break
        sleep 0.1
        i=$((i + 1))
    done
    i=0
    sock=""
    while ((i < 50)); do
        sock=$(ls -t "$XDG_RUNTIME_DIR"/sway-ipc.*.sock 2>/dev/null | head -n1)
        [[ -n $sock ]] && break
        sleep 0.1
        i=$((i + 1))
    done
    [[ -n $sock ]] && export SWAYSOCK=$sock
    sock=$(qual_newest_socket "$XDG_RUNTIME_DIR" 'wayland-*')
    WAYLAND_DISPLAY=$(basename "${sock:-wayland-1}" 2>/dev/null)
    export WAYLAND_DISPLAY=${WAYLAND_DISPLAY:-wayland-1}
}

# --- backend -----------------------------------------------------------------

QUAL_RUNTIME_ROOT=
if [[ $rung != xvfb ]]; then
    QUAL_RUNTIME_ROOT=$(mktemp -d "$QUAL_WORK/run/rt.XXXXXXXX") || exit 1
    export QUAL_SHORT_RUNTIME=$QUAL_RUNTIME_ROOT
fi

# The measure phase drives the Wayland rungs through the persistent virtual
# keyboard, and qual_backend_start starts that injector only when the FIFO is
# named before the backend comes up (latency.sh:103-106).
if ((inject)) && [[ $rung = sway || $rung = niri ]]; then
    export QUAL_USE_VK=1
    export QUAL_VK_FIFO=$QUAL_RUN/wlinject.fifo
fi

if ! qual_backend_start "$rung"; then
    stop_probe unmeasured "cannot start $rung" 2
fi
field nested "$([[ ${QUAL_NIRI_NESTED:-0} = 1 ]] && echo 1 || echo 0)"

backend_display=${WAYLAND_DISPLAY:-}
backend_sway=${SWAYSOCK:-}
backend_niri=${NIRI_SOCKET:-}
if [[ $rung = xwayland ]]; then
    for sock in "$QUAL_BACKEND_RUNTIME"/sway-ipc.*.sock; do
        if [[ -S $sock ]]; then
            backend_sway=$sock
            break
        fi
    done
    [[ -n $backend_sway ]] || stop_probe unmeasured 'cannot find outer sway IPC socket' 2
    export QUAL_CAPTURE_WAYLAND_DISPLAY
fi
if [[ -n $backend_sway ]]; then
    SWAYSOCK=$backend_sway swaymsg -t get_outputs --raw \
        >"$QUAL_OUT/outer-outputs.json" 2>/dev/null || : >"$QUAL_OUT/outer-outputs.json"
fi

case_xdg() {
    if [[ -n $backend_display ]]; then export WAYLAND_DISPLAY=$backend_display; fi
    if [[ -n $backend_sway ]]; then export SWAYSOCK=$backend_sway; fi
    if [[ -n $backend_niri ]]; then export NIRI_SOCKET=$backend_niri; fi
    qual_env_xdg "$1"
}

# --- application -------------------------------------------------------------

QUAL_APP_BIN=$app_bin
if [[ $build = gtk ]] && qual_backend_is_x11; then
    QUAL_APP_ID=v2ray-rs
fi
field app_id "$QUAL_APP_ID"

case_xdg "$config-$build" || stop_probe error 'cannot create the XDG profile' 1
qual_fixture || true
if grep -Fq 'fixture generation failed' "$QUAL_HARNESS_LOG"; then
    stop_probe error 'fixture generation failed' 1
fi

gdk_value=
if [[ $gdk_debug = auto ]]; then
    [[ $build = gtk ]] && gdk_value=renderer
elif [[ -n $gdk_debug ]]; then
    gdk_value=$gdk_debug
fi

rm -f -- "$stats_file"
export V2RAY_RS_QUAL_WORKLOAD=1
export V2RAY_RS_QUAL_STATS=$stats_file
[[ -z $gdk_value ]] || export GDK_DEBUG=$gdk_value
[[ -z $gsk_renderer ]] || export GSK_RENDERER=$gsk_renderer
((wayland_debug)) && export WAYLAND_DEBUG=1

qual_start_app
field app_pid "${QUAL_APP_PID:-}"

# The app owns these variables; the samplers must not inherit them.
unset GDK_DEBUG WAYLAND_DEBUG V2RAY_RS_QUAL_STATS V2RAY_RS_QUAL_WORKLOAD
[[ -z $gsk_renderer ]] || unset GSK_RENDERER

run_seconds=$((t2 + 30))
if ((sampler)); then
    python3 /work/gtk-drain/thread_cpu.py --pid "$QUAL_APP_PID" --interval 1 \
        --duration "$run_seconds" --out "$QUAL_OUT/sampler.json" \
        >>"$QUAL_OUT/sampler.log" 2>&1 &
    sampler_pid=$!
fi

if ((capture)); then
    rm -f -- "$QUAL_OUT/capture.ready"
    python3 /work/gtk-drain/capture_load.py --backend "$rung" --app-id "$QUAL_APP_ID" \
        --title "$QUAL_APP_TITLE" --fps "$capture_fps" --duration "$run_seconds" \
        --out "$QUAL_OUT/capture.json" --ready-file "$QUAL_OUT/capture.ready" \
        >>"$QUAL_OUT/capture.log" 2>&1 &
    capture_pid=$!
    waited=0
    while [[ ! -e $QUAL_OUT/capture.ready ]]; do
        kill -0 "$capture_pid" 2>/dev/null ||
            stop_probe unmeasured 'capture load exited before it was ready' 2
        ((waited < 600)) || stop_probe unmeasured 'capture load never became ready' 2
        sleep 0.1
        waited=$((waited + 1))
    done
fi

if ((inject)); then
    rm -f -- "$QUAL_OUT/inject.ready"
    python3 - "$rung" "$QUAL_APP_ID" "$QUAL_APP_TITLE" "$build" \
        "$QUAL_OUT/inject.json" "$QUAL_OUT/inject.ready" \
        >>"$QUAL_OUT/inject.log" 2>&1 <<'PY' &
import json
import signal
import sys
import time

sys.dont_write_bytecode = True
sys.path.insert(0, "/work/fullapp")

import latency_analyze as la
import latency_capture as lc

backend, app_id, title, build, out, ready_file = sys.argv[1:7]

stop = False


def handle(_signum, _frame):
    global stop
    stop = True


signal.signal(signal.SIGTERM, handle)
signal.signal(signal.SIGINT, handle)

result = {
    "backend": backend,
    "build": build,
    "fifo": la.VK_FIFO,
    "period_ms": la.PERIOD / la.MS,
    "window": None,
    "ready": False,
    "taps": 0,
    "plan_taps": 0,
    "setup_taps": 0,
    "steps": {},
    "first_tap_epoch": None,
    "last_tap_epoch": None,
    "errors": [],
}


def write():
    try:
        with open(out, "w") as fh:
            json.dump(result, fh, indent=2)
            fh.write("\n")
    except OSError as err:
        print(f"cannot write {out}: {err}", file=sys.stderr)


def wait_until(target):
    while not stop and time.monotonic_ns() < target:
        time.sleep(min(0.005, max(0.0, (target - time.monotonic_ns()) / la.NS)))


exit_code = 2
try:
    # The measure phase calls wait_window, which focuses the window and then
    # pins it. A capture load already pinned it, so this row only focuses.
    match = None
    deadline = time.monotonic() + 60
    while not stop and time.monotonic() < deadline:
        match = lc.window(backend, app_id, title)
        if match:
            break
        time.sleep(0.25)
    if not match:
        raise lc.CaptureError(f"no visible window for {app_id} or {title}")
    rect, wid = match
    result["window"] = {"rect": list(rect), "id": wid}
    lc.focus(backend, app_id, wid)
    if backend == "niri" and not lc.niri_focused(wid, time.monotonic() + 15):
        raise lc.CaptureError(f"window {wid} never became focused")
    la.prime(backend)
    cmds = la.commands(backend, build, rect, wid)
    plan = la.action_plan(cmds)
    result["plan"] = [[step, cmd] for step, cmd in plan]
    cancel_cmd = next((cmd for step, cmd in plan if step == "cancel"), None)
    x11 = backend in la.X11
    period = la.PERIOD
    result["ready"] = True
    if ready_file:
        with open(ready_file, "w") as fh:
            json.dump({"rect": list(rect)}, fh)

    # latency_analyze.inputs drive loop: one plan action per PERIOD, plus the
    # setup tap that follows every prefs-open on a Wayland rung.
    start = time.monotonic_ns()
    index = 0
    while not stop:
        next_ts = start + index * period
        wait_until(next_ts)
        if stop:
            break
        step, command = plan[index % len(plan)]
        ts = time.monotonic_ns()
        la.inject(command)
        now = time.time()
        if result["first_tap_epoch"] is None:
            result["first_tap_epoch"] = now
        result["last_tap_epoch"] = now
        result["taps"] += 1
        result["plan_taps"] += 1
        result["steps"][step] = result["steps"].get(step, 0) + 1
        reset = x11 and step == "retry-open"
        setup = not x11 and step == "prefs-open"
        reset_at = ts + (period - 90 * la.MS if period == la.PERIOD else la.WINDOW + 10 * la.MS)
        if reset or setup:
            wait_until(next_ts + period - 100 * la.MS if setup else reset_at)
            if not stop:
                if setup:
                    action = ["@vk", "tab", "tab"] if la.VK_FIFO else [
                        "wtype", "-s", "8", "-k", "Tab", "-s", "18", "-k", "Tab"]
                else:
                    action = cancel_cmd
                la.inject(action)
                result["taps"] += 1
                result["setup_taps"] += 1
                result["last_tap_epoch"] = time.time()
        index += 1
    exit_code = 0 if result["taps"] else 2
except Exception as err:  # the record keeps the reason for a failed injector
    result["errors"].append(f"{type(err).__name__}: {err}")

span = 0.0
if result["taps"] and result["first_tap_epoch"] and result["last_tap_epoch"]:
    span = result["last_tap_epoch"] - result["first_tap_epoch"]
result["span_s"] = round(span, 3)
result["per_s"] = round(result["taps"] / span, 3) if span > 0 else None
write()
sys.exit(exit_code)
PY
    inject_pid=$!
    waited=0
    while [[ ! -e $QUAL_OUT/inject.ready ]]; do
        kill -0 "$inject_pid" 2>/dev/null ||
            stop_probe unmeasured 'keyed input injector exited before it was ready' 2
        ((waited < 600)) || stop_probe unmeasured 'keyed input injector never became ready' 2
        sleep 0.1
        waited=$((waited + 1))
    done
fi

if ! wait_stats_advance; then
    stop_probe unmeasured 'workload stats never advanced' 2
fi
t0=$(date +%s)
field reference_epoch "$t0"
field reference 'first advance of the workload stats file'
field reference_utc "$(date -u +%Y-%m-%dT%H:%M:%SZ)"

# --- measurement -------------------------------------------------------------

sleep_until $((t0 + t1))
cp -- "$stats_file" "$QUAL_OUT/workload-$t1.json" 2>/dev/null || true
size_1=$(stat -c %s "$app_log" 2>/dev/null || echo 0)
field app_alive_at_t1 "$(qual_app_alive && echo 1 || echo 0)"

if ((maps)); then
    sleep_until $((t0 + maps_at))
    if [[ -r /proc/$QUAL_APP_PID/maps ]]; then
        cp -- "/proc/$QUAL_APP_PID/maps" "$QUAL_OUT/maps-full.txt" 2>/dev/null || true
        if [[ -s $QUAL_OUT/maps-full.txt ]]; then
            awk '{print $NF}' "$QUAL_OUT/maps-full.txt" | sort -u >"$QUAL_OUT/maps.txt"
        fi
    fi
fi

sleep_until $((t0 + t2))
cp -- "$stats_file" "$QUAL_OUT/workload-$t2.json" 2>/dev/null || true
size_2=$(stat -c %s "$app_log" 2>/dev/null || echo 0)
field app_alive_at_t2 "$(qual_app_alive && echo 1 || echo 0)"

# The taps cover the whole window, so the injector ends with the second sample.
stop_injector

if ((wayland_debug)); then
    callbacks_1=$(head -c "$size_1" -- "$app_log" 2>/dev/null |
        grep -cE 'wl_callback.*\.done' || true)
    callbacks_2=$(head -c "$size_2" -- "$app_log" 2>/dev/null |
        grep -cE 'wl_callback.*\.done' || true)
    field frame_callbacks_t1 "${callbacks_1:-0}"
    field frame_callbacks_t2 "${callbacks_2:-0}"
    field app_log_bytes_t1 "$size_1"
    field app_log_bytes_t2 "$size_2"
fi

if [[ -n $gdk_value && -s $app_log ]]; then
    grep -iE 'render' "$app_log" | head -n 40 >"$QUAL_OUT/gdk.txt" || true
fi

if [[ ! -s $QUAL_OUT/workload-$t1.json || ! -s $QUAL_OUT/workload-$t2.json ]]; then
    stop_probe unmeasured 'workload stats file missing at a sample instant' 2
fi
if ! qual_app_alive; then
    stop_probe measured 'workload sampled; the app exited before the second sample' 0
fi
stop_probe measured 'workload counters sampled at both instants' 0
