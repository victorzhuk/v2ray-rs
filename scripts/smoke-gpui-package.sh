#!/usr/bin/env bash
# Smoke-tests a packaged GPUI v2ray-rs executable (installed tarball binary or
# extracted AppImage AppRun) on X11 or native Wayland.
#
# Usage:
#   scripts/smoke-gpui-package.sh --bin PATH --backend x11|wayland \
#       [--locale ru_RU.UTF-8] [--deadline 35]
#
# What it proves:
#   1. `--help` succeeds with no display variables (loader resolves every lib).
#   2. Launching with neither DISPLAY nor WAYLAND_DISPLAY exits non-zero.
#   3. On X11 (xvfb-run, WAYLAND_DISPLAY unset): window "V2Ray Manager" opens,
#      renders non-blank pixels, responds to Ctrl+, (opening translated
#      Preferences) with a visible frame delta, and exits 0 on SIGTERM.
#   4. On native Wayland (headless weston, DISPLAY unset so XWayland fallback
#      is impossible): connects to the Wayland socket, stays alive without
#      falling back to X11, and exits 0 on SIGTERM.
set -euo pipefail

bin=""
backend=""
locale_name="ru_RU.UTF-8"
deadline=35

usage() {
    cat <<'EOF'
usage: smoke-gpui-package.sh --bin PATH --backend x11|wayland
                             [--locale LOCALE] [--deadline SECS]
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --bin)      bin=$2; shift 2 ;;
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

work=$(mktemp -d "${TMPDIR:-/tmp}/v2ray-rs-gpui-smoke.XXXXXX")
trap 'rm -rf "$work"' EXIT INT TERM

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

# 1. No-display CLI link check.
env -u DISPLAY -u WAYLAND_DISPLAY "$bin" --help >/dev/null

# 2. Missing display must fail closed (never silently pass).
if env -u DISPLAY -u WAYLAND_DISPLAY timeout 10s "$bin" --profile development \
    >"$work/no-display.log" 2>&1; then
    echo "smoke-gpui-package: launching without DISPLAY/WAYLAND_DISPLAY unexpectedly succeeded" >&2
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

smoke_helpers=$(declare -f smoke_proc_start_ticks smoke_proc_matches \
    smoke_apprun_child smoke_signal_app smoke_stop_app)
export smoke_helpers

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
        LIBGL_ALWAYS_SOFTWARE=1 \
        xvfb-run --auto-servernum --server-args="-screen 0 1280x800x24" \
        timeout "$((deadline + 25))s" bash -s -- "$bin" "$app_log" "$frame1" "$frame2" "$deadline" <<'X11_SMOKE'
set -euo pipefail
bin=$1
app_log=$2
frame1=$3
frame2=$4
deadline=$5

eval "$smoke_helpers"
unset smoke_helpers

"$bin" --profile development >"$app_log" 2>&1 &
app_pid=$!
app_start=$(smoke_proc_start_ticks "$app_pid") || app_start=""
cleanup_app() {
    if [[ -n ${app_pid:-} ]]; then
        if smoke_signal_app KILL "$app_pid" "${app_start:-}"; then
            wait "$app_pid" 2>/dev/null || true
        fi
        app_pid=""
    fi
}
trap cleanup_app EXIT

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

# A blank 1280x800 root compresses to a few hundred bytes, so file size says
# nothing about pixels. Poll until the capture holds rendered content; a blank
# capture has a single colour.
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

# Focus the window on bare Xvfb (no WM for _NET_ACTIVE_WINDOW) and send real
# XTest keystrokes (Ctrl+,) to open Preferences, then require a rendered
# pixel delta rather than a byte-count change.
xdotool windowfocus --sync "$win_id" || true
xdotool mousemove --window "$win_id" 120 120 click 1 || true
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
for _ in $(seq 1 $((deadline * 4))); do
    import -window root "$frame2" || true
    set +e
    changed=$(compare -metric AE "$frame1" "$frame2" null: 2>&1 >/dev/null)
    compare_rc=$?
    set -e
    # A repaint or a cursor blink is a real but sub-threshold change; keep
    # polling until the Preferences surface paints a qualifying delta.
    if [[ $compare_rc -eq 1 && $changed =~ ^[0-9]+$ && $changed -ge 10000 ]]; then
        delta=1
        break
    fi
    sleep 0.25
done
if [[ $delta -ne 1 ]]; then
    if [[ $changed =~ ^[0-9]+$ && $changed -gt 0 ]]; then
        echo "smoke-gpui-package(x11): Preferences changed only ${changed} pixels after Ctrl+," >&2
    else
        echo "smoke-gpui-package(x11): frame did not change after opening Preferences (Ctrl+,)" >&2
    fi
    cat "$app_log" >&2 || true
    exit 1
fi

if ! smoke_stop_app "$deadline" "$app_log" x11 "$app_pid" "${app_start:-}"; then
    exit 1
fi
app_pid=""
trap - EXIT
exit 0
X11_SMOKE
    echo "ok: gpui x11 smoke ($bin, locale=$locale_name)"
    exit 0
fi

# Native Wayland smoke: run Weston on Xvfb (pixman + kiosk shell) so it
# provides a real wl_seat and capturable frames, while launching the GPUI
# client with DISPLAY and XAUTHORITY unset so XWayland fallback is impossible.
for tool in weston xvfb-run xdotool import python3; do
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
    xvfb-run --auto-servernum --server-args="-screen 0 1280x800x24 -nolisten tcp" \
    timeout "$((deadline + 30))s" bash -s -- \
    "$bin" "$wl_socket" "$XDG_RUNTIME_DIR" "$weston_log" "$app_log" "$frame1" "$frame2" "$deadline" <<'WL_SMOKE'
set -euo pipefail
bin=$1
wl_socket=$2
runtime_dir=$3
weston_log=$4
app_log=$5
frame1=$6
frame2=$7
deadline=$8

eval "$smoke_helpers"
unset smoke_helpers

weston -B x11 --renderer=pixman --shell=kiosk -S "$wl_socket" --no-config \
    --width=1280 --height=800 >"$weston_log" 2>&1 &
weston_pid=$!
app_pid=""
app_start=""
cleanup() {
    if [[ -n ${app_pid:-} ]]; then
        if smoke_signal_app KILL "$app_pid" "${app_start:-}"; then
            wait "$app_pid" 2>/dev/null || true
        fi
        app_pid=""
    fi
    kill -TERM "$weston_pid" 2>/dev/null || true
}
trap cleanup EXIT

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

# Capture initial native Wayland frame, focus Weston, trigger Ctrl+, and assert frame delta.
sleep 0.5
import -window root "$frame1"
win_id=$(xdotool search --onlyvisible --name "Weston" | head -1 || true)
if [[ -n $win_id ]]; then
    xdotool windowfocus --sync "$win_id" || true
    xdotool mousemove --window "$win_id" 120 120 click 1 || true
    sleep 0.25
fi
xdotool key ctrl+comma
sleep 0.75
import -window root "$frame2"

if ! python3 - "$frame1" "$frame2" <<'PY'
import sys
from pathlib import Path

f1, f2 = Path(sys.argv[1]).read_bytes(), Path(sys.argv[2]).read_bytes()
if len(f1) < 512 or len(f2) < 512:
    raise SystemExit("captured Wayland frame is unexpectedly tiny / empty")
if f1 == f2:
    raise SystemExit("Wayland frame did not change after opening Preferences (Ctrl+,)")
PY
then
    cat "$app_log" >&2 || true
    cat "$weston_log" >&2 || true
    exit 1
fi

if ! smoke_stop_app "$deadline" "$app_log" wayland "$app_pid" "${app_start:-}"; then
    exit 1
fi
app_pid=""
exit 0
WL_SMOKE
echo "ok: gpui native wayland smoke ($bin, locale=$locale_name)"
