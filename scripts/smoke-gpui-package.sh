#!/usr/bin/env bash
# Smoke-tests a packaged GPUI v2ray-rs executable (installed tarball binary or
# extracted AppImage AppRun) on X11 or native Wayland.
#
# Usage:
#   scripts/smoke-gpui-package.sh --bin PATH --backend x11|wayland \
#       [--ctl PATH] [--locale ru_RU.UTF-8] [--deadline 35]
#
# What it proves:
#   1. `--help` succeeds with no display variables (loader resolves every lib).
#   2. Launching with neither DISPLAY nor WAYLAND_DISPLAY exits non-zero.
#   3. On X11 (xvfb-run, WAYLAND_DISPLAY unset): window "V2Ray Manager" opens,
#      renders non-blank pixels, responds to Ctrl+, (opening translated
#      Preferences) with a visible frame delta, and exits 0 on SIGTERM.
#   4. On native Wayland (Weston on Xvfb, client DISPLAY unset): focus the
#      compositor and require the same interaction and shutdown as on X11.
#   5. Both backends render distinct English and Russian initial views.
set -euo pipefail

bin=""
ctl=""
backend=""
locale_name="ru_RU.UTF-8"
deadline=35

usage() {
    cat <<'EOF'
usage: smoke-gpui-package.sh --bin PATH --backend x11|wayland
                             [--ctl PATH] [--locale LOCALE] [--deadline SECS]
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bin)      bin=$2; shift 2 ;;
        --ctl)      ctl=$2; shift 2 ;;
        --backend)  backend=$2; shift 2 ;;
        --locale)   locale_name=$2; shift 2 ;;
        --deadline) deadline=$2; shift 2 ;;
        -h|--help)  usage; exit 0 ;;
        *) echo "unknown argument: $1" >&2; usage >&2; exit 2 ;;
    esac
done

if [[ -z $bin || ! -x $bin ]]; then
    echo "smoke-gpui-package: executable --bin required (got '${bin:-<empty>}')" >&2
    exit 2
fi

if [[ $backend != x11 && $backend != wayland ]]; then
    echo "smoke-gpui-package: --backend must be x11 or wayland" >&2
    exit 2
fi

if [[ -n $ctl && ! -x $ctl ]]; then
    echo "smoke-gpui-package: executable --ctl required (got '$ctl')" >&2
    exit 2
fi

work=$(mktemp -d "${TMPDIR:-/tmp}/v2ray-rs-gpui-smoke.XXXXXX")
cleanup_work() {
    trap '' INT TERM
    if [[ -n $ctl ]]; then
        XDG_CONFIG_HOME="$work/config" \
        XDG_DATA_HOME="$work/data" \
        XDG_STATE_HOME="$work/state" \
        XDG_CACHE_HOME="$work/cache" \
        XDG_RUNTIME_DIR="$work/runtime" \
            "$ctl" --profile development daemon stop >/dev/null 2>&1 || true
        XDG_CONFIG_HOME="$work/config-other" \
        XDG_DATA_HOME="$work/data-other" \
        XDG_STATE_HOME="$work/state-other" \
        XDG_CACHE_HOME="$work/cache-other" \
        XDG_RUNTIME_DIR="$work/runtime" \
            "$ctl" --profile development daemon stop >/dev/null 2>&1 || true
    fi
    rm -rf "$work"
}
trap cleanup_work EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

# Inherited overrides would redirect the app away from the isolated fixture.
unset V2RAY_RS_CONFIG_DIR V2RAY_RS_DATA_DIR V2RAY_RS_CACHE_DIR \
    V2RAY_RS_RUNTIME_DIR V2RAY_RS_STATE_DIR V2RAY_RS_LOCALE_DIR \
    V2RAY_RS_INSTALL_ICONS GPUI_HEADLESS \
    V2RAY_RS_LOG V2RAY_RS_QUAL_WORKLOAD V2RAY_RS_QUAL_STATS

# Isolate all XDG directories so no host profile is touched or locked.
export XDG_CONFIG_HOME="$work/config"
export XDG_DATA_HOME="$work/data"
export XDG_STATE_HOME="$work/state"
export XDG_CACHE_HOME="$work/cache"
export XDG_RUNTIME_DIR="$work/runtime"
mkdir -p "$XDG_CONFIG_HOME/v2ray-rs-dev" "$XDG_DATA_HOME" "$XDG_STATE_HOME" \
    "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR"
chmod 0700 "$XDG_RUNTIME_DIR"

lang_code="russian"
if [[ $locale_name == en* ]]; then
    lang_code="english"
fi

cat >"$XDG_CONFIG_HOME/v2ray-rs-dev/settings.toml" <<EOF
version = 1
socks_port = 1080
http_port = 1081
auto_update_subscriptions = false
subscription_update_interval_secs = 86400
auto_update_geodata = false
geodata_update_interval_secs = 604800
language = "$lang_code"
minimize_to_tray = false
notifications_enabled = false
onboarding_complete = true

[backend]
backend_type = "xray"
EOF

other_lang_code="russian"
if [[ $lang_code == russian ]]; then
    other_lang_code="english"
fi

config_other="$work/config-other"
data_other="$work/data-other"
state_other="$work/state-other"
cache_other="$work/cache-other"
mkdir -p "$config_other/v2ray-rs-dev" "$data_other" "$state_other" "$cache_other"
sed "s/^language = .*/language = \"$other_lang_code\"/" \
    "$XDG_CONFIG_HOME/v2ray-rs-dev/settings.toml" \
    >"$config_other/v2ray-rs-dev/settings.toml"
frame_other="$work/frame-other.png"

# 1. No-display CLI link check.
env -u DISPLAY -u WAYLAND_DISPLAY "$bin" --help >/dev/null

# 2. Missing display must fail closed with error exit 1 (never pass, hang, or crash).
set +e
env -u DISPLAY -u WAYLAND_DISPLAY timeout 10s "$bin" --profile development \
    >"$work/no-display.log" 2>&1
no_display_rc=$?
set -e
if [[ $no_display_rc -ne 1 ]]; then
    if [[ $no_display_rc -eq 0 ]]; then
        echo "smoke-gpui-package: launching without DISPLAY/WAYLAND_DISPLAY unexpectedly succeeded" >&2
    elif [[ $no_display_rc -eq 124 ]]; then
        echo "smoke-gpui-package: launching without DISPLAY/WAYLAND_DISPLAY timed out (exit 124)" >&2
    else
        echo "smoke-gpui-package: launching without DISPLAY/WAYLAND_DISPLAY failed with unexpected exit $no_display_rc (expected 1)" >&2
    fi
    cat "$work/no-display.log" >&2 || true
    exit 1
fi

smoke_proc_start_ticks() {
    local pid=$1 stat rest
    [[ -r /proc/$pid/stat ]] || return 1
    stat=$(<"/proc/$pid/stat") || return 1
    rest=${stat##*) }
    local -a fields
    read -r -a fields <<<"$rest"
    [[ ${fields[19]:-} =~ ^[0-9]+$ ]] || return 1
    printf '%s\n' "${fields[19]}"
}

smoke_proc_matches() {
    local pid=$1 start=$2 now
    [[ $pid =~ ^[0-9]+$ && -n $start ]] || return 1
    now=$(smoke_proc_start_ticks "$pid") || return 1
    [[ $now == "$start" ]]
}

smoke_apprun_child() {
    local wrapper=$1 wrapper_start=$2
    smoke_proc_matches "$wrapper" "$wrapper_start" || return 1
    local file children="" child
    for file in /proc/"$wrapper"/task/*/children; do
        [[ -r $file ]] || continue
        children+=" $(<"$file")"
    done
    local found_pid="" found_start=""
    for child in $children; do
        [[ -r /proc/$child/stat && -r /proc/$child/comm ]] || continue
        local stat rest comm start
        stat=$(<"/proc/$child/stat") || continue
        rest=${stat##*) }
        local -a fields
        read -r -a fields <<<"$rest"
        [[ ${fields[1]:-} == "$wrapper" ]] || continue
        comm=$(<"/proc/$child/comm") || continue
        [[ $comm == AppRun ]] || continue
        start=$(smoke_proc_start_ticks "$child") || continue
        [[ -z $found_pid ]] || return 1
        found_pid=$child
        found_start=$start
    done
    [[ -n $found_pid ]] || return 1
    printf '%s %s\n' "$found_pid" "$found_start"
}

smoke_signal_app() {
    local signal=$1 wrapper=$2 wrapper_start=$3 target child child_start
    [[ -n $wrapper ]] || return 1
    if target=$(smoke_apprun_child "$wrapper" "$wrapper_start"); then
        child=${target%% *}
        child_start=${target#* }
        if smoke_proc_matches "$child" "$child_start" &&
            smoke_proc_matches "$wrapper" "$wrapper_start"; then
            kill -s "$signal" "$child" 2>/dev/null || true
            return 0
        fi
    fi
    if smoke_proc_matches "$wrapper" "$wrapper_start"; then
        kill -s "$signal" "$wrapper" 2>/dev/null || true
        return 0
    fi
    return 1
}

smoke_stop_app() {
    local deadline=$1 log=$2 tag=$3 wrapper=$4 wrapper_start=$5
    local attempts=$((deadline * 4)) i rc
    smoke_signal_app TERM "$wrapper" "$wrapper_start" || true
    for ((i = 1; i <= attempts; i++)); do
        if ! kill -0 "$wrapper" 2>/dev/null; then
            set +e
            wait "$wrapper"
            rc=$?
            set -e
            if [[ $rc -ne 0 ]]; then
                echo "smoke-gpui-package($tag): non-zero exit $rc after SIGTERM" >&2
                cat "$log" >&2 || true
                return 1
            fi
            return 0
        fi
        sleep 0.25
    done
    echo "smoke-gpui-package($tag): did not exit cleanly within ${deadline}s" >&2
    cat "$log" >&2 || true
    return 1
}

smoke_compare_ae() {
    local image_a=$1 image_b=$2 output rc
    local metric_re='^([0-9]+)(\.[0-9]+)?( \([0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?\))?$'
    if output=$(compare -metric AE -precision 16 "$image_a" "$image_b" \
        null: 2>&1 >/dev/null); then
        rc=0
    else
        rc=$?
    fi
    if [[ $rc -ne 0 && $rc -ne 1 ]]; then
        echo "smoke-gpui-package: compare failed (exit $rc): $output" >&2
        return 2
    fi
    if [[ ! $output =~ $metric_re ]]; then
        echo "smoke-gpui-package: compare returned an unexpected AE metric: '$output'" >&2
        return 2
    fi
    printf '%s\n' "${BASH_REMATCH[1]}"
    return "$rc"
}

smoke_helpers=$(declare -f smoke_proc_start_ticks smoke_proc_matches \
    smoke_apprun_child smoke_signal_app smoke_stop_app smoke_compare_ae)
export smoke_helpers

# Overall cap for the whole backend run, not a cumulative guarantee per phase.
# At the default 35s deadline this is 150s; with the 10s kill grace and 20s
# left for probes and the wrapper it stays inside the 3 minute CI wrapper.
smoke_timeout=$((deadline * 4 + 10))
smoke_kill_after=10

# Render both languages at native 2x density. Keep the 1280x800 logical
# desktop and click position identical, without resizing captured pixels.
if [[ $backend == x11 ]]; then
    for tool in xvfb-run xwininfo xdotool import identify compare; do
        command -v "$tool" >/dev/null 2>&1 || {
            echo "smoke-gpui-package: missing required X11 smoke tool: $tool" >&2
            exit 1
        }
    done

    app_log="$work/x11-app.log"
    frame1="$work/frame1.png"
    frame2="$work/frame2.png"

    env -u WAYLAND_DISPLAY \
        LC_ALL="$locale_name" LANG="$locale_name" \
        LIBGL_ALWAYS_SOFTWARE=1 GPUI_X11_SCALE_FACTOR=2 \
        xvfb-run --auto-servernum --server-args="-screen 0 2560x1600x24" \
        timeout -k "${smoke_kill_after}s" "${smoke_timeout}s" bash -s -- "$bin" "$ctl" "$app_log" "$frame1" "$frame2" "$deadline" \
            "$frame_other" "$config_other" "$data_other" "$state_other" "$cache_other" <<'X11_SMOKE'
set -euo pipefail
bin=$1
ctl=$2
app_log=$3
frame1=$4
frame2=$5
deadline=$6
frame_other=$7
config_other=$8
data_other=$9
state_other=${10}
cache_other=${11}

eval "$smoke_helpers"
unset smoke_helpers

stop_app() {
    if ! smoke_stop_app "$deadline" "$app_log" x11 "$app_pid" "${app_start:-}"; then
        exit 1
    fi
    app_pid=""
}

"$bin" --profile development >"$app_log" 2>&1 &
app_pid=$!
app_start=$(smoke_proc_start_ticks "$app_pid") || app_start=""
cleanup_app() {
    trap '' INT TERM
    if [[ -n ${app_pid:-} ]]; then
        if smoke_signal_app KILL "$app_pid" "${app_start:-}"; then
            wait "$app_pid" 2>/dev/null || true
        fi
        app_pid=""
    fi
}
trap cleanup_app EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

ready=0
win_id=""
for _ in $(seq 1 $((deadline * 4))); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "smoke-gpui-package(x11): app exited prematurely" >&2
        cat "$app_log" >&2 || true
        exit 1
    fi
    # The title exists as soon as the X window is created, before it is
    # mapped or painted. Only a viewable window can present a frame.
    win_id=$(xdotool search --onlyvisible --name "V2Ray Manager" | head -1 || true)
    if [[ -n $win_id ]]; then
        ready=1
        break
    fi
    sleep 0.25
done
if [[ $ready -ne 1 ]]; then
    echo "smoke-gpui-package(x11): window 'V2Ray Manager' did not become visible" >&2
    xwininfo -root -tree >&2 || true
    cat "$app_log" >&2 || true
    exit 1
fi

# A rejected settings file falls back to defaults, which would drop the
# requested locale and reopen onboarding. Fail instead of smoke-testing a
# different UI than the one this run names.
if grep -q 'corrupt config file, using defaults' "$app_log"; then
    echo "smoke-gpui-package(x11): settings fixture was rejected by the app" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

# File size says nothing about pixels. Poll until the capture holds rendered
# content. A blank capture has a single colour.
rendered=0
for _ in $(seq 1 $((deadline * 4))); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "smoke-gpui-package(x11): app exited while waiting for the first frame" >&2
        cat "$app_log" >&2 || true
        exit 1
    fi
    import -window root "$frame1" || true
    colors=$(identify -format '%k' "$frame1" 2>/dev/null || true)
    if [[ $colors =~ ^[0-9]+$ && $colors -gt 2 ]]; then
        rendered=1
        break
    fi
    sleep 0.25
done
if [[ $rendered -ne 1 ]]; then
    echo "smoke-gpui-package(x11): window never rendered a non-blank frame" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

if [[ -n $ctl ]]; then
    status_json=$("$ctl" --profile development status --json)
    if [[ $status_json =~ \"pid\":([0-9]+) ]]; then
        daemon_pid=${BASH_REMATCH[1]}
    else
        echo "smoke-gpui-package(x11): daemon status did not report a pid" >&2
        exit 1
    fi
fi

# Focus the window on bare Xvfb (no WM for _NET_ACTIVE_WINDOW) and send real
# XTest keystrokes (Ctrl+,) to open Preferences, then require a rendered
# pixel delta rather than a byte-count change.
xdotool windowfocus --sync "$win_id" || true
xdotool mousemove --window "$win_id" 240 240 click 1 || true
sleep 0.25

# Focus and click can repaint the window, so take the baseline after them and
# refuse to compare against a frame that stopped being rendered.
import -window root "$frame1" || true
base_colors=$(identify -format '%k' "$frame1" 2>/dev/null || true)
if [[ ! $base_colors =~ ^[0-9]+$ || $base_colors -lt 3 ]]; then
    echo "smoke-gpui-package(x11): frame became blank after focusing the window" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

xdotool key ctrl+comma
delta=0
changed=0
until_time=$((SECONDS + deadline))
while (( SECONDS < until_time )); do
    import -window root "$frame2" || true
    set +e
    changed=$(smoke_compare_ae "$frame1" "$frame2")
    compare_rc=$?
    set -e
    if [[ $compare_rc -gt 1 ]]; then
        exit 1
    fi
    # A repaint or a cursor blink is a real but sub-threshold change; keep
    # polling until the Preferences surface paints a qualifying delta.
    if [[ $compare_rc -eq 1 && $changed -ge 10000 ]]; then
        delta=1
        break
    fi
    sleep 0.25
done
if [[ $delta -ne 1 ]]; then
    echo "smoke-gpui-package(x11): Preferences changed only ${changed} pixels after Ctrl+," >&2
    cat "$app_log" >&2 || true
    exit 1
fi
key_delta=$changed

stop_app

if [[ -n $ctl ]]; then
    status_json=$("$ctl" --profile development status --json)
    if [[ $status_json =~ \"pid\":([0-9]+) ]]; then
        daemon_pid_after=${BASH_REMATCH[1]}
    else
        echo "smoke-gpui-package(x11): daemon status did not report a pid after app quit" >&2
        exit 1
    fi
    if [[ $daemon_pid_after != "$daemon_pid" ]]; then
        echo "smoke-gpui-package(x11): daemon pid changed when the app quit (${daemon_pid} -> ${daemon_pid_after})" >&2
        exit 1
    fi

    app_log="${app_log}.reattach"
    "$bin" --profile development >"$app_log" 2>&1 &
    app_pid=$!
    app_start=$(smoke_proc_start_ticks "$app_pid") || app_start=""

    ready=0
    win_id=""
    for _ in $(seq 1 $((deadline * 4))); do
        if ! kill -0 "$app_pid" 2>/dev/null; then
            echo "smoke-gpui-package(x11): relaunch app exited prematurely" >&2
            cat "$app_log" >&2 || true
            exit 1
        fi
        win_id=$(xdotool search --onlyvisible --name "V2Ray Manager" | head -1 || true)
        if [[ -n $win_id ]]; then
            ready=1
            break
        fi
        sleep 0.25
    done
    if [[ $ready -ne 1 ]]; then
        echo "smoke-gpui-package(x11): relaunch window 'V2Ray Manager' did not become visible" >&2
        xwininfo -root -tree >&2 || true
        cat "$app_log" >&2 || true
        exit 1
    fi

    status_json=$("$ctl" --profile development status --json)
    if [[ ! $status_json =~ \"pid\":([0-9]+) ]]; then
        echo "smoke-gpui-package(x11): daemon status did not report a pid" >&2
        exit 1
    fi
    if [[ ${BASH_REMATCH[1]} != "$daemon_pid" ]]; then
        echo "smoke-gpui-package(x11): relaunch did not reuse the existing daemon (pid ${daemon_pid} -> ${BASH_REMATCH[1]})" >&2
        exit 1
    fi

    stop_app
    app_log="${app_log%.reattach}"
fi

app_log="${app_log}.other"
XDG_CONFIG_HOME="$config_other" \
XDG_DATA_HOME="$data_other" \
XDG_STATE_HOME="$state_other" \
XDG_CACHE_HOME="$cache_other" \
    "$bin" --profile development >"$app_log" 2>&1 &
app_pid=$!
app_start=$(smoke_proc_start_ticks "$app_pid") || app_start=""
trap cleanup_app EXIT

ready=0
win_id=""
for _ in $(seq 1 $((deadline * 4))); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "smoke-gpui-package(x11): control app exited prematurely" >&2
        cat "$app_log" >&2 || true
        exit 1
    fi
    win_id=$(xdotool search --onlyvisible --name "V2Ray Manager" | head -1 || true)
    if [[ -n $win_id ]]; then
        ready=1
        break
    fi
    sleep 0.25
done
if [[ $ready -ne 1 ]]; then
    echo "smoke-gpui-package(x11): control window 'V2Ray Manager' did not become visible" >&2
    xwininfo -root -tree >&2 || true
    cat "$app_log" >&2 || true
    exit 1
fi

if grep -q 'corrupt config file, using defaults' "$app_log"; then
    echo "smoke-gpui-package(x11): control settings fixture was rejected by the app" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

rendered=0
for _ in $(seq 1 $((deadline * 4))); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "smoke-gpui-package(x11): control app exited while waiting for the first frame" >&2
        cat "$app_log" >&2 || true
        exit 1
    fi
    import -window root "$frame_other" || true
    colors=$(identify -format '%k' "$frame_other" 2>/dev/null || true)
    if [[ $colors =~ ^[0-9]+$ && $colors -gt 2 ]]; then
        rendered=1
        break
    fi
    sleep 0.25
done
if [[ $rendered -ne 1 ]]; then
    echo "smoke-gpui-package(x11): control window never rendered a non-blank frame" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

xdotool windowfocus --sync "$win_id" || true
xdotool mousemove --window "$win_id" 240 240 click 1 || true
sleep 0.25
import -window root "$frame_other" || true
base_colors=$(identify -format '%k' "$frame_other" 2>/dev/null || true)
if [[ ! $base_colors =~ ^[0-9]+$ || $base_colors -lt 3 ]]; then
    echo "smoke-gpui-package(x11): control frame became blank after focusing the window" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

language_changed=0
lang_delta=0
until_time=$((SECONDS + deadline))
while (( SECONDS < until_time )); do
    import -window root "$frame_other" || true
    set +e
    lang_delta=$(smoke_compare_ae "$frame1" "$frame_other")
    compare_rc=$?
    set -e
    if [[ $compare_rc -gt 1 ]]; then
        exit 1
    fi
    if [[ $compare_rc -eq 1 && $lang_delta -ge 20000 ]]; then
        language_changed=1
        break
    fi
    sleep 0.25
done
if [[ $language_changed -ne 1 ]]; then
    echo "smoke-gpui-package(x11): russian and english fixtures rendered the same frame (${lang_delta} pixels); the packaged translations are not in use" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

stop_app

if [[ -n $ctl ]]; then
    "$ctl" --profile development daemon stop
    stopped=0
    for _ in $(seq 1 40); do
        if "$ctl" --profile development status >/dev/null 2>&1; then
            status_rc=0
        else
            status_rc=$?
        fi
        if [[ $status_rc -eq 3 ]]; then
            lock_path="$XDG_RUNTIME_DIR/v2ray-rs-dev/v2ray-rs.lock"
            reacquired=0
            until_time=$((SECONDS + deadline))
            while (( SECONDS < until_time )); do
                if [[ -f $lock_path ]] && flock -n "$lock_path" true 2>/dev/null; then
                    reacquired=1
                    break
                fi
                sleep 0.25
            done
            if [[ $reacquired -ne 1 ]]; then
                echo "smoke-gpui-package(x11): daemon instance lock $lock_path was not released within ${deadline}s" >&2
                exit 1
            fi
            stopped=1
            break
        fi
        sleep 0.25
    done
    if [[ $stopped -ne 1 ]]; then
        echo "smoke-gpui-package(x11): daemon did not stop" >&2
        exit 1
    fi
fi

printf '%s %s\n' "$key_delta" "$lang_delta" >"$(dirname "$config_other")/x11-deltas"
exit 0
X11_SMOKE
    read -r x11_key_delta x11_lang_delta <"$work/x11-deltas"
    echo "ok: gpui x11 smoke ($bin, locale=$locale_name, preferences_delta=$x11_key_delta, language_delta=$x11_lang_delta)"
    exit 0
fi

# Native Wayland smoke: run Weston on Xvfb (pixman + kiosk shell) so it
# provides a real wl_seat and capturable frames, while launching the GPUI
# client with DISPLAY and XAUTHORITY unset so XWayland fallback is impossible.
for tool in weston xvfb-run xdotool import identify compare; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "smoke-gpui-package: missing required Wayland smoke tool: $tool" >&2
        exit 1
    }
done

wl_socket="v2ray-rs-smoke-$$"
weston_log="$work/weston.log"
app_log="$work/wayland-app.log"
frame1="$work/wl-frame1.png"
frame2="$work/wl-frame2.png"

LC_ALL="$locale_name" LANG="$locale_name" \
    LIBGL_ALWAYS_SOFTWARE=1 \
    xvfb-run --auto-servernum --server-args="-screen 0 2560x1600x24 -nolisten tcp" \
    timeout -k "${smoke_kill_after}s" "${smoke_timeout}s" bash -s -- \
    "$bin" "$ctl" "$wl_socket" "$XDG_RUNTIME_DIR" "$weston_log" "$app_log" "$frame1" "$frame2" "$deadline" \
    "$frame_other" "$config_other" "$data_other" "$state_other" "$cache_other" <<'WL_SMOKE'
set -euo pipefail
bin=$1
ctl=$2
wl_socket=$3
runtime_dir=$4
weston_log=$5
app_log=$6
frame1=$7
frame2=$8
deadline=$9
frame_other=${10}
config_other=${11}
data_other=${12}
state_other=${13}
cache_other=${14}

eval "$smoke_helpers"
unset smoke_helpers

stop_app() {
    if ! smoke_stop_app "$deadline" "$app_log" wayland "$app_pid" "${app_start:-}"; then
        exit 1
    fi
    app_pid=""
}

weston_help=$(weston --help 2>&1 || true)
if grep -Fq -- '--renderer' <<<"$weston_help"; then
    weston_args=(-B x11 --renderer=pixman --shell=kiosk)
else
    weston_args=(-B x11-backend.so --use-pixman --shell=kiosk-shell.so)
fi
weston "${weston_args[@]}" -S "$wl_socket" --no-config \
    --width=1280 --height=800 --scale=2 >"$weston_log" 2>&1 &
weston_pid=$!
app_pid=""
app_start=""
cleanup() {
    trap '' INT TERM
    if [[ -n ${app_pid:-} ]]; then
        if smoke_signal_app KILL "$app_pid" "${app_start:-}"; then
            wait "$app_pid" 2>/dev/null || true
        fi
        app_pid=""
    fi
    if [[ -n ${weston_pid:-} ]]; then
        kill -TERM "$weston_pid" 2>/dev/null || true
        wait "$weston_pid" 2>/dev/null || true
        weston_pid=""
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

find_weston_window() {
    local win_id="" _
    for _ in $(seq 1 $((deadline * 4))); do
        win_id=$(xdotool search --onlyvisible --class '^Weston Compositor$' | head -1 || true)
        if [[ -n $win_id ]]; then
            printf '%s\n' "$win_id"
            return 0
        fi
        if ! kill -0 "$weston_pid" 2>/dev/null; then
            echo "smoke-gpui-package(wayland): weston exited early" >&2
            cat "$weston_log" >&2 || true
            return 1
        fi
        sleep 0.25
    done
    echo "smoke-gpui-package(wayland): no visible Weston window to focus" >&2
    cat "$app_log" >&2 || true
    cat "$weston_log" >&2 || true
    return 1
}

wait_rendered() {
    local frame=$1 label=$2 colors
    local rendered=0 _
    for _ in $(seq 1 $((deadline * 4))); do
        if ! kill -0 "$app_pid" 2>/dev/null; then
            echo "smoke-gpui-package(wayland): ${label}app exited while waiting for the first frame" >&2
            cat "$app_log" >&2 || true
            cat "$weston_log" >&2 || true
            return 1
        fi
        import -window root "$frame" || true
        colors=$(identify -format '%k' "$frame" 2>/dev/null || true)
        if [[ $colors =~ ^[0-9]+$ && $colors -gt 2 ]]; then
            rendered=1
            break
        fi
        sleep 0.25
    done
    if [[ $rendered -ne 1 ]]; then
        echo "smoke-gpui-package(wayland): ${label}window never rendered a non-blank frame" >&2
        cat "$app_log" >&2 || true
        cat "$weston_log" >&2 || true
        return 1
    fi
}

focus_weston() {
    local win_id=$1 focus_id
    xdotool windowfocus --sync "$win_id" || true
    xdotool mousemove --window "$win_id" 240 240 click 1 || true
    focus_id=$(xdotool getwindowfocus 2>/dev/null || true)
    if [[ $focus_id != "$win_id" ]]; then
        echo "smoke-gpui-package(wayland): Weston window did not take X input focus" >&2
        cat "$app_log" >&2 || true
        cat "$weston_log" >&2 || true
        return 1
    fi
}

capture_after_click() {
    local frame=$1 label=$2 colors
    sleep 0.25
    import -window root "$frame" || true
    colors=$(identify -format '%k' "$frame" 2>/dev/null || true)
    if [[ ! $colors =~ ^[0-9]+$ || $colors -lt 3 ]]; then
        echo "smoke-gpui-package(wayland): ${label}frame became blank after focusing the window" >&2
        cat "$app_log" >&2 || true
        cat "$weston_log" >&2 || true
        return 1
    fi
}

sock_ready=0
for _ in $(seq 1 40); do
    if [[ -S "$runtime_dir/$wl_socket" ]]; then
        sock_ready=1
        break
    fi
    if ! kill -0 "$weston_pid" 2>/dev/null; then
        echo "smoke-gpui-package(wayland): weston exited early" >&2
        cat "$weston_log" >&2 || true
        exit 1
    fi
    sleep 0.25
done
if [[ $sock_ready -ne 1 ]]; then
    echo "smoke-gpui-package(wayland): Wayland socket $wl_socket did not appear" >&2
    cat "$weston_log" >&2 || true
    exit 1
fi

env -u DISPLAY -u XAUTHORITY \
    WAYLAND_DISPLAY="$wl_socket" \
    XDG_RUNTIME_DIR="$runtime_dir" \
    LIBGL_ALWAYS_SOFTWARE=1 \
    "$bin" --profile development >"$app_log" 2>&1 &
app_pid=$!
app_start=$(smoke_proc_start_ticks "$app_pid") || app_start=""

for _ in $(seq 1 12); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "smoke-gpui-package(wayland): app exited prematurely under native Wayland" >&2
        cat "$app_log" >&2 || true
        cat "$weston_log" >&2 || true
        exit 1
    fi
    sleep 0.25
done

if grep -qiE 'xwayland|X11 display' "$app_log"; then
    echo "smoke-gpui-package(wayland): unexpected X11/XWayland reference in native Wayland log" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

# A rejected settings file falls back to defaults and would silently change
# the locale under test.
if grep -q 'corrupt config file, using defaults' "$app_log"; then
    echo "smoke-gpui-package(wayland): settings fixture was rejected by the app" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

# Weston sets _NET_WM_NAME but not the legacy WM_NAME that xdotool searches.
win_id=$(find_weston_window)
wait_rendered "$frame1" ""

if [[ -n $ctl ]]; then
    status_json=$("$ctl" --profile development status --json)
    if [[ $status_json =~ \"pid\":([0-9]+) ]]; then
        daemon_pid=${BASH_REMATCH[1]}
    else
        echo "smoke-gpui-package(wayland): daemon status did not report a pid" >&2
        exit 1
    fi
fi

focus_weston "$win_id"
capture_after_click "$frame1" ""

xdotool key ctrl+comma
delta=0
changed=0
until_time=$((SECONDS + deadline))
while (( SECONDS < until_time )); do
    import -window root "$frame2" || true
    set +e
    changed=$(smoke_compare_ae "$frame1" "$frame2")
    compare_rc=$?
    set -e
    if [[ $compare_rc -gt 1 ]]; then
        exit 1
    fi
    if [[ $compare_rc -eq 1 && $changed -ge 10000 ]]; then
        delta=1
        break
    fi
    sleep 0.25
done
if [[ $delta -ne 1 ]]; then
    echo "smoke-gpui-package(wayland): Preferences changed only ${changed} pixels after Ctrl+," >&2
    cat "$app_log" >&2 || true
    cat "$weston_log" >&2 || true
    exit 1
fi
key_delta=$changed

stop_app

if [[ -n $ctl ]]; then
    status_json=$("$ctl" --profile development status --json)
    if [[ $status_json =~ \"pid\":([0-9]+) ]]; then
        daemon_pid_after=${BASH_REMATCH[1]}
    else
        echo "smoke-gpui-package(wayland): daemon status did not report a pid after app quit" >&2
        exit 1
    fi
    if [[ $daemon_pid_after != "$daemon_pid" ]]; then
        echo "smoke-gpui-package(wayland): daemon pid changed when the app quit (${daemon_pid} -> ${daemon_pid_after})" >&2
        exit 1
    fi

    app_log="${app_log}.reattach"
    env -u DISPLAY -u XAUTHORITY \
        WAYLAND_DISPLAY="$wl_socket" \
        XDG_RUNTIME_DIR="$runtime_dir" \
        LIBGL_ALWAYS_SOFTWARE=1 \
        "$bin" --profile development >"$app_log" 2>&1 &
    app_pid=$!
    app_start=$(smoke_proc_start_ticks "$app_pid") || app_start=""

    for _ in $(seq 1 12); do
        if ! kill -0 "$app_pid" 2>/dev/null; then
            echo "smoke-gpui-package(wayland): relaunch app exited prematurely under native Wayland" >&2
            cat "$app_log" >&2 || true
            cat "$weston_log" >&2 || true
            exit 1
        fi
        sleep 0.25
    done

    win_id=$(find_weston_window)
    wait_rendered "$(dirname "$config_other")/wayland-relaunch.png" "relaunch "

    status_json=$("$ctl" --profile development status --json)
    if [[ ! $status_json =~ \"pid\":([0-9]+) ]]; then
        echo "smoke-gpui-package(wayland): daemon status did not report a pid" >&2
        exit 1
    fi
    if [[ ${BASH_REMATCH[1]} != "$daemon_pid" ]]; then
        echo "smoke-gpui-package(wayland): relaunch did not reuse the existing daemon (pid ${daemon_pid} -> ${BASH_REMATCH[1]})" >&2
        exit 1
    fi

    stop_app
    app_log="${app_log%.reattach}"
fi

app_log="${app_log}.other"
env -u DISPLAY -u XAUTHORITY \
    WAYLAND_DISPLAY="$wl_socket" \
    XDG_RUNTIME_DIR="$runtime_dir" \
    XDG_CONFIG_HOME="$config_other" \
    XDG_DATA_HOME="$data_other" \
    XDG_STATE_HOME="$state_other" \
    XDG_CACHE_HOME="$cache_other" \
    LIBGL_ALWAYS_SOFTWARE=1 \
    "$bin" --profile development >"$app_log" 2>&1 &
app_pid=$!
app_start=$(smoke_proc_start_ticks "$app_pid") || app_start=""

for _ in $(seq 1 12); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "smoke-gpui-package(wayland): control app exited prematurely under native Wayland" >&2
        cat "$app_log" >&2 || true
        cat "$weston_log" >&2 || true
        exit 1
    fi
    sleep 0.25
done

if grep -qiE 'xwayland|X11 display' "$app_log"; then
    echo "smoke-gpui-package(wayland): unexpected X11/XWayland reference in native Wayland log" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

if grep -q 'corrupt config file, using defaults' "$app_log"; then
    echo "smoke-gpui-package(wayland): control settings fixture was rejected by the app" >&2
    cat "$app_log" >&2 || true
    exit 1
fi

win_id=$(find_weston_window)
wait_rendered "$frame_other" "control "
focus_weston "$win_id"
capture_after_click "$frame_other" "control "

language_changed=0
lang_delta=0
until_time=$((SECONDS + deadline))
while (( SECONDS < until_time )); do
    import -window root "$frame_other" || true
    set +e
    lang_delta=$(smoke_compare_ae "$frame1" "$frame_other")
    compare_rc=$?
    set -e
    if [[ $compare_rc -gt 1 ]]; then
        exit 1
    fi
    if [[ $compare_rc -eq 1 && $lang_delta -ge 20000 ]]; then
        language_changed=1
        break
    fi
    sleep 0.25
done
if [[ $language_changed -ne 1 ]]; then
    echo "smoke-gpui-package(wayland): russian and english fixtures rendered the same frame (${lang_delta} pixels); the packaged translations are not in use" >&2
    cat "$app_log" >&2 || true
    cat "$weston_log" >&2 || true
    exit 1
fi

stop_app

if [[ -n $ctl ]]; then
    "$ctl" --profile development daemon stop
    stopped=0
    for _ in $(seq 1 40); do
        if "$ctl" --profile development status >/dev/null 2>&1; then
            status_rc=0
        else
            status_rc=$?
        fi
        if [[ $status_rc -eq 3 ]]; then
            lock_path="$runtime_dir/v2ray-rs-dev/v2ray-rs.lock"
            reacquired=0
            until_time=$((SECONDS + deadline))
            while (( SECONDS < until_time )); do
                if [[ -f $lock_path ]] && flock -n "$lock_path" true 2>/dev/null; then
                    reacquired=1
                    break
                fi
                sleep 0.25
            done
            if [[ $reacquired -ne 1 ]]; then
                echo "smoke-gpui-package(wayland): daemon instance lock $lock_path was not released within ${deadline}s" >&2
                exit 1
            fi
            stopped=1
            break
        fi
        sleep 0.25
    done
    if [[ $stopped -ne 1 ]]; then
        echo "smoke-gpui-package(wayland): daemon did not stop" >&2
        exit 1
    fi
fi

printf '%s %s\n' "$key_delta" "$lang_delta" >"$(dirname "$config_other")/wayland-deltas"
exit 0
WL_SMOKE
read -r wl_key_delta wl_lang_delta <"$work/wayland-deltas"
echo "ok: gpui native wayland smoke ($bin, locale=$locale_name, preferences_delta=$wl_key_delta, language_delta=$wl_lang_delta)"
