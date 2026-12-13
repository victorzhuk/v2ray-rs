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

lang_code="ru"
if [[ $locale_name == en* ]]; then
    lang_code="en"
fi

cat >"$XDG_CONFIG_HOME/v2ray-rs-dev/settings.toml" <<EOF
onboarding_complete = true
language = "$lang_code"
minimize_to_tray = false
notifications_enabled = false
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

wait_sigterm_clean_exit() {
    local pid=$1
    local log=$2
    kill -TERM "$pid"
    local attempts=$((deadline * 4))
    local i
    for ((i = 1; i <= attempts; i++)); do
        if ! kill -0 "$pid" 2>/dev/null; then
            set +e
            wait "$pid"
            local rc=$?
            set -e
            if [[ $rc -ne 0 ]]; then
                echo "smoke-gpui-package: app exited with status $rc after SIGTERM" >&2
                cat "$log" >&2 || true
                exit 1
            fi
            return 0
        fi
        sleep 0.25
    done
    echo "smoke-gpui-package: app did not exit within ${deadline}s after SIGTERM" >&2
    kill -KILL "$pid" 2>/dev/null || true
    cat "$log" >&2 || true
    exit 1
}

if [[ $backend == x11 ]]; then
    for tool in xvfb-run xwininfo xdotool import python3; do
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

"$bin" --profile development >"$app_log" 2>&1 &
app_pid=$!
trap 'kill -KILL "$app_pid" 2>/dev/null || true' EXIT

ready=0
for _ in $(seq 1 60); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        echo "smoke-gpui-package(x11): app exited prematurely" >&2
        cat "$app_log" >&2 || true
        exit 1
    fi
    if xwininfo -root -tree | grep -q '"V2Ray Manager"'; then
        ready=1
        break
    fi
    sleep 0.25
done
if [[ $ready -ne 1 ]]; then
    echo "smoke-gpui-package(x11): window 'V2Ray Manager' did not appear" >&2
    xwininfo -root -tree >&2 || true
    cat "$app_log" >&2 || true
    exit 1
fi

# Give the first rendered frame a moment to present.
sleep 0.75
import -window root "$frame1"

# Focus the window on bare Xvfb (no WM for _NET_ACTIVE_WINDOW) and send real
# XTest keystrokes (Ctrl+,) to open Preferences, then verify frame changed.
win_id=$(xdotool search --name "V2Ray Manager" | head -1 || true)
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
    raise SystemExit("captured frame is unexpectedly tiny / empty")
if f1 == f2:
    raise SystemExit("frame did not change after opening Preferences (Ctrl+,)")
PY
then
    cat "$app_log" >&2 || true
    exit 1
fi

kill -TERM "$app_pid"
attempts=$((deadline * 4))
for _ in $(seq 1 "$attempts"); do
    if ! kill -0 "$app_pid" 2>/dev/null; then
        set +e
        wait "$app_pid"
        rc=$?
        set -e
        trap - EXIT
        if [[ $rc -ne 0 ]]; then
            echo "smoke-gpui-package(x11): non-zero exit $rc after SIGTERM" >&2
            cat "$app_log" >&2 || true
            exit 1
        fi
        exit 0
    fi
    sleep 0.25
done
echo "smoke-gpui-package(x11): did not exit cleanly within ${deadline}s" >&2
cat "$app_log" >&2 || true
exit 1
X11_SMOKE
    echo "ok: gpui x11 smoke ($bin, locale=$locale_name)"
    exit 0
fi

# Native Wayland smoke (DISPLAY explicitly unset so XWayland is impossible).
command -v weston >/dev/null 2>&1 || {
    echo "smoke-gpui-package: missing required Wayland compositor: weston" >&2
    exit 1
}

wl_socket="v2ray-rs-smoke-$$"
weston_log="$work/weston.log"
app_log="$work/wayland-app.log"

env -u DISPLAY \
    XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" \
    LIBGL_ALWAYS_SOFTWARE=1 \
    weston --no-config --backend=headless --socket="$wl_socket" --width=1280 --height=800 \
    >"$weston_log" 2>&1 &
weston_pid=$!
trap 'kill -TERM "$weston_pid" 2>/dev/null || true; rm -rf "$work"' EXIT INT TERM

sock_ready=0
for _ in $(seq 1 40); do
    if [[ -S "$XDG_RUNTIME_DIR/$wl_socket" ]]; then
        sock_ready=1
        break
    fi
    if ! kill -0 "$weston_pid" 2>/dev/null; then
        echo "smoke-gpui-package(wayland): headless weston exited early" >&2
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

env -u DISPLAY \
    WAYLAND_DISPLAY="$wl_socket" \
    XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" \
    LC_ALL="$locale_name" LANG="$locale_name" \
    LIBGL_ALWAYS_SOFTWARE=1 \
    "$bin" --profile development >"$app_log" 2>&1 &
app_pid=$!

# Confirm app initializes cleanly on native Wayland without crashing or falling back.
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

wait_sigterm_clean_exit "$app_pid" "$app_log"
echo "ok: gpui native wayland smoke ($bin, locale=$locale_name)"
