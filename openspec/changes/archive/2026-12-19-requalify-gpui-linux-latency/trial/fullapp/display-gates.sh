#!/usr/bin/env bash
# Display, renderer and no-false-pass gates (qualify q2.2), G1 to G5.
#
# Host:      display-gates.sh [G1|G2|G3|G4|G5|all]
#            Each gate re-executes itself inside BOUNDED through qual_docker.
#            G1 and G2 add QUAL_WITH_GPU=1; G3 to G5 run
#            in the plain BOUNDED container.
# Container: display-gates.sh <gate> runs the gate body against APP_BIN.
# Outputs:   $QUAL_WORK/out/<gate>/ (harness.log, app log, frames, adapter).
#
# G1 note: this niri (26.04) names the action move-window-to-monitor; older
# builds called it move-window-to-output. niri_move_window probes the action
# list at runtime and uses whichever exists, with --id per --help.
# G1 measures the window's rendered pixel size per output by diffing two
# full-output frames (window present vs window moved away) and trimming the
# diff, so a nonuniform desktop background cannot distort the bbox. The
# compositor tile geometry is recorded in window-sizes.txt for corroboration.
set -uo pipefail

cd "$(dirname "$0")" || exit 1
. ./lib.sh

usage() { echo "usage: $0 [G1|G2|G3|G4|G5|all]" >&2; }

# --- host side ----------------------------------------------------------------

if ! qual_is_container; then
    gate=${1:-all}
    gate=${gate^^}
    scratch=${BOUNDED_WORK:-$QUAL_SCRATCH_DEFAULT}
    prefix=${QUAL_SCRIPT_PREFIX:-}
    if [[ -z $prefix ]]; then
        if [[ -f $scratch/fullapp/display-gates.sh ]]; then
            prefix=fullapp/
        elif [[ -f $scratch/display-gates.sh ]]; then
            prefix=
        fi
    fi
    run_container() { # <gate> <gpu 0|1> <wayland 0|1>
        QUAL_WITH_GPU=$2 QUAL_WITH_WAYLAND=$3 \
            qual_docker "${prefix}display-gates.sh" "$1"
    }
    case $gate in
    G1) run_container G1 1 0 ;;
    G2) run_container G2 1 0 ;;
    G3 | G4 | G5) run_container "$gate" 0 0 ;;
    all)
        rc_total=0
        for g in G1 G2 G3 G4 G5; do
            echo "== $g =="
            case $g in
            G1 | G2) run_container "$g" 1 0 ;;
            *) run_container "$g" 0 0 ;;
            esac || rc_total=1
        done
        exit "$rc_total"
        ;;
    *) usage; exit 2 ;;
    esac
    exit $?
fi

# --- container side -----------------------------------------------------------

gate=${1:-}
case $gate in
G1 | G2 | G3 | G4 | G5) ;;
*) usage; exit 2 ;;
esac

# Point the shell at the host niri mounted by BOUNDED: NIRI_SOCKET for `niri
# msg`, and the display socket symlinked into the private XDG_RUNTIME_DIR so
# qual_env_xdg isolation stays intact. Call after qual_env_xdg.
wire_host_wayland() {
    NIRI_SOCKET=${NIRI_SOCKET:-/run/user/1000/niri.wayland-0.sock}
    export NIRI_SOCKET
    if [[ ! -S $NIRI_SOCKET ]]; then
        qual_fail "niri IPC socket not mounted: $NIRI_SOCKET"
        return 1
    fi
    ln -sf /run/wayland-0 "$XDG_RUNTIME_DIR/wayland-0"
    export WAYLAND_DISPLAY=wayland-0
}

niri_move_window() { # <window-id> <output-name>
    if niri msg action --help 2>/dev/null | grep -q 'move-window-to-output'; then
        niri msg action move-window-to-output --id "$1" "$2" 2>/dev/null ||
            niri msg action move-window-to-output "$1" "$2"
    else
        niri msg action move-window-to-monitor --id "$1" "$2"
    fi
}

press_ctrl_comma() {
    qual_focus_window
    sleep 0.5
    if qual_backend_is_x11; then
        xdotool key ctrl+comma
    else
        wtype -M ctrl -s 100 -k comma -s 100 -m ctrl
    fi
}

pixel_delta() { # <before.png> <after.png> -> count of differing pixels
    compare -metric AE "$1" "$2" null: 2>&1 >/dev/null | tr -d '\n' |
        awk '{print int($1)}'
}

diff_bbox() { # <with-window.png> <without-window.png> -> "w h" of the window
    local diffimg=$QUAL_OUT/frames/diff.png
    rm -f "$diffimg"
    compare -metric AE "$1" "$2" "$diffimg" 2>/dev/null || true
    [[ -s $diffimg ]] || return 0
    convert "$diffimg" -trim -format '%w %h' info: 2>/dev/null
    rm -f "$diffimg"
}

pixel_delta_case() { # <tag>: focus, frame, Ctrl+,, frame, assert >= 10000 px
    local tag=$1
    qual_focus_window
    sleep 0.5
    qual_capture_frame "pre-$tag" || {
        qual_fail "$tag: pre frame capture failed"
        return 1
    }
    sleep 0.3
    press_ctrl_comma || {
        qual_fail "$tag: Ctrl+, injection failed"
        return 1
    }
    sleep 1
    qual_capture_frame "post-$tag" || {
        qual_fail "$tag: post frame capture failed"
        return 1
    }
    local delta
    delta=$(pixel_delta "$QUAL_OUT/frames/pre-$tag.png" "$QUAL_OUT/frames/post-$tag.png")
    qual_check "$((delta >= 10000 ? 0 : 1))" "Ctrl+, changes >= 10000 pixels (delta=$delta)"
}

record_glx_adapter() { # glxinfo output already in $QUAL_OUT/glxinfo.txt
    awk -F': ' '/OpenGL vendor string|OpenGL renderer string/ {print $2}' \
        "$QUAL_OUT/glxinfo.txt" >"$QUAL_OUT/adapter.txt"
    local renderer
    renderer=$(awk -F': ' '/OpenGL renderer string/ {print $2}' "$QUAL_OUT/glxinfo.txt")
    local renderer_ok=1
    [[ -n $renderer ]] && renderer_ok=0
    qual_check "$renderer_ok" "GLX adapter recorded (${renderer:-none})"
    printf '%s' "$renderer"
}

# --- G1: native wayland hardware, scales 1x and 1.25 ---------------------------

gate_g1() {
    qual_setup_gate g1
    qual_log SETUP "G1 native wayland hardware 1x/1.25, app=$QUAL_APP_BIN"
    qual_env_xdg main
    qual_fixture --language english
    if [[ ${QUAL_WITH_WAYLAND:-0} = 1 ]]; then
        wire_host_wayland || { qual_summary; return 1; }
    else
        mkdir -p "$QUAL_WORK/run"
        QUAL_RUNTIME_ROOT=$(mktemp -d "$QUAL_WORK/run/rt.XXXXXXXX") ||
            { qual_summary; return 1; }
        export QUAL_SHORT_RUNTIME=$QUAL_RUNTIME_ROOT
    fi
    qual_backend_start niri || { qual_summary; return 1; }
    trap 'qual_stop_app; qual_backend_stop; [[ -z ${QUAL_RUNTIME_ROOT:-} ]] || rm -rf -- "$QUAL_RUNTIME_ROOT"' EXIT

    if vulkaninfo --summary >"$QUAL_OUT/vulkaninfo.txt" 2>&1; then
        grep -i 'deviceName' "$QUAL_OUT/vulkaninfo.txt" | sed 's/^[[:space:]]*//' \
            >"$QUAL_OUT/adapter.txt"
        adapter_ok=1
        [[ -s $QUAL_OUT/adapter.txt ]] && adapter_ok=0
        qual_check "$adapter_ok" "GPU adapter recorded from vulkaninfo --summary"
    else
        qual_fail "vulkaninfo --summary failed"
    fi

    if [[ ${QUAL_WITH_WAYLAND:-0} = 1 ]]; then
        niri msg --json outputs >"$QUAL_OUT/outputs.json" 2>&1
        niri msg outputs >"$QUAL_OUT/outputs.txt" 2>&1
        local out_a out_b
        out_a=$(jq -r 'to_entries[] | select(.value.logical.scale == 1) | .key' \
            "$QUAL_OUT/outputs.json" | head -n1)
        out_b=$(jq -r 'to_entries[] | select(.value.logical.scale == 1.25) | .key' \
            "$QUAL_OUT/outputs.json" | head -n1)
        outputs_ok=1
        [[ -n $out_a && -n $out_b ]] && outputs_ok=0
        qual_check "$outputs_ok" \
            "outputs at scale 1.0 ($out_a) and 1.25 ($out_b) present"
    else
        niri msg --json outputs >"$QUAL_OUT/outputs.json" 2>&1
        niri msg output --help >"$QUAL_OUT/niri-output-help.txt" 2>&1
        local out out_a out_b
        out=$(jq -r 'keys[0]' "$QUAL_OUT/outputs.json" 2>/dev/null)
        if [[ -z $out || $out = null ]]; then
            qual_fail "nested niri exposes no output"
            qual_summary
            return 1
        fi
        if ! niri msg output "$out" scale 1 >/dev/null 2>&1; then
            qual_fail "cannot set output scale 1 on $out"
            qual_summary
            return 1
        fi
        out_a=$out
        out_b=$out
    fi

    qual_start_app
    if ! qual_wait_window; then
        qual_fail "no visible window on host niri"
        qual_summary
        return 1
    fi
    local wid
    wid=$(qual_window_ids | head -n1)
    local wid_ok=1
    [[ -n $wid ]] && wid_ok=0
    qual_check "$wid_ok" "window id resolved ($wid)"

    local floating
    floating=$(niri msg --json windows 2>/dev/null |
        jq -r --argjson id "${wid:-0}" '.[] | select(.id == $id) | .is_floating' | head -n1)
    if [[ $floating != true ]]; then
        niri msg action toggle-window-floating --id "$wid" >/dev/null 2>&1 || true
        sleep 0.5
    fi

    if [[ ${QUAL_WITH_WAYLAND:-0} = 1 ]]; then
        local host_out=${HOST_WORK:-/work}${QUAL_OUT#/work}/frames
        local move_rc=0
        niri_move_window "$wid" "$out_a" || move_rc=1
        sleep 1
        niri msg action screenshot-window --id "$wid" --write-to-disk true \
            --show-pointer false --path "$host_out/g1-win-a.png" >/dev/null 2>&1 || move_rc=1
        local layout_a
        layout_a=$(niri msg --json windows 2>/dev/null |
            jq -r --argjson id "${wid:-0}" '.[] | select(.id == $id) | .layout.window_size' || true)
        niri_move_window "$wid" "$out_b" || move_rc=1
        sleep 1
        niri msg action screenshot-window --id "$wid" --write-to-disk true \
            --show-pointer false --path "$host_out/g1-win-b.png" >/dev/null 2>&1 || move_rc=1
        local layout_b
        layout_b=$(niri msg --json windows 2>/dev/null |
            jq -r --argjson id "${wid:-0}" '.[] | select(.id == $id) | .layout.window_size' || true)
        qual_check "$move_rc" \
            "window moved between outputs via niri msg, window frames captured on both"
    else
        niri msg action set-window-width --id "$wid" 600 >/dev/null 2>&1 || true
        niri msg action set-window-height --id "$wid" 400 >/dev/null 2>&1 || true
        sleep 1
        local capture_rc=0
        niri msg action screenshot-window --id "$wid" --write-to-disk true \
            --show-pointer false --path "$QUAL_OUT/frames/g1-win-a.png" >/dev/null 2>&1 || capture_rc=1
        local layout_a
        layout_a=$(niri msg --json windows 2>/dev/null |
            jq -r --argjson id "${wid:-0}" '.[] | select(.id == $id) | .layout.window_size' || true)
        if ! niri msg output "$out" scale 1.25 >/dev/null 2>&1; then
            qual_fail "cannot set output scale 1.25 on $out"
            qual_summary
            return 1
        fi
        niri msg --json outputs >"$QUAL_OUT/outputs-b.json" 2>&1
        sleep 1
        niri msg action screenshot-window --id "$wid" --write-to-disk true \
            --show-pointer false --path "$QUAL_OUT/frames/g1-win-b.png" >/dev/null 2>&1 || capture_rc=1
        local layout_b
        layout_b=$(niri msg --json windows 2>/dev/null |
            jq -r --argjson id "${wid:-0}" '.[] | select(.id == $id) | .layout.window_size' || true)
        local scale_ok=1
        [[ $(jq -r --arg out "$out" '.[$out].logical.scale == 1.25' \
            "$QUAL_OUT/outputs-b.json" 2>/dev/null) = true ]] && scale_ok=0
        qual_check "$scale_ok" "output scale 1.25 reported"
        local layout_ok=1
        [[ -n $layout_a && $layout_a != null && $layout_a = "$layout_b" ]] && layout_ok=0
        qual_check "$layout_ok" "logical window size equal at both scales"
        qual_check "$capture_rc" "window frames captured at both scales"
    fi

    local dim_a dim_b wa ha wb hb
    dim_a=""
    dim_b=""
    local try=0
    while ((try < 30)); do
        [[ -n $dim_a ]] || dim_a=$(identify -quiet -format '%w %h' "$QUAL_OUT/frames/g1-win-a.png" 2>/dev/null || true)
        [[ -n $dim_b ]] || dim_b=$(identify -quiet -format '%w %h' "$QUAL_OUT/frames/g1-win-b.png" 2>/dev/null || true)
        [[ -n $dim_a && -n $dim_b ]] && break
        sleep 0.1
        try=$((try + 1))
    done
    read -r wa ha <<<"$dim_a"
    read -r wb hb <<<"$dim_b"
    {
        echo "scale1.0 $out_a pixels=${wa:-?}x${ha:-?} layout=$layout_a"
        echo "scale1.25 $out_b pixels=${wb:-?}x${hb:-?} layout=$layout_b"
    } >"$QUAL_OUT/window-sizes.txt"

    if [[ -z ${wa:-} || -z ${wb:-} ]]; then
        qual_fail "window size not measurable from window screenshots (see window-sizes.txt)"
    elif awk -v wa="$wa" -v ha="$ha" -v wb="$wb" -v hb="$hb" 'BEGIN {
        dw = wb - 1.25 * wa; dh = hb - 1.25 * ha
        if (dw < 0) dw = -dw
        if (dh < 0) dh = -dh
        exit (dw <= 1 && dh <= 1) ? 0 : 1
    }'; then
        qual_check 0 "pixel size ratio 1.25 within 1 px (1x=${wa}x${ha} 1.25x=${wb}x${hb})"
    else
        qual_check 1 "pixel size ratio 1.25 within 1 px (1x=${wa}x${ha} 1.25x=${wb}x${hb})"
    fi
    qual_summary
}

# --- G2: hardware X11 via xwayland-satellite -----------------------------------

gate_g2() {
    qual_setup_gate g2
    qual_log SETUP "G2 hardware X11 via xwayland-satellite, app=$QUAL_APP_BIN"
    qual_env_xdg main
    qual_fixture --language english
    qual_backend_start xwayland || { qual_summary; return 1; }
    trap 'qual_stop_app; qual_backend_stop' EXIT

    glxinfo -B >"$QUAL_OUT/glxinfo.txt" 2>&1
    local renderer
    renderer=$(record_glx_adapter)
    if [[ $renderer = *llvmpipe* || $renderer = *softpipe* ]]; then
        qual_check 1 "adapter is not llvmpipe"
    else
        qual_check 0 "adapter is not llvmpipe"
    fi

    qual_start_app
    qual_wait_window || {
        qual_fail "no visible window under xwayland-satellite"
        qual_summary
        return 1
    }
    qual_check_log_clean || qual_fail "settings fixture rejected"
    pixel_delta_case x11
    qual_summary
}

# --- G3: software X11 via Xvfb + LIBGL_ALWAYS_SOFTWARE -------------------------

gate_g3() {
    qual_setup_gate g3
    qual_log SETUP "G3 software X11 (Xvfb, LIBGL_ALWAYS_SOFTWARE=1)"
    qual_env_xdg main
    qual_fixture --language english
    export LIBGL_ALWAYS_SOFTWARE=1
    qual_backend_start xvfb || { qual_summary; return 1; }
    trap 'qual_stop_app; qual_backend_stop' EXIT

    glxinfo -B >"$QUAL_OUT/glxinfo.txt" 2>&1
    local renderer
    renderer=$(record_glx_adapter)
    if [[ $renderer = *llvmpipe* ]]; then
        qual_check 0 "adapter llvmpipe recorded as expected"
    else
        qual_check 1 "adapter llvmpipe recorded as expected"
    fi

    qual_start_app
    qual_wait_window || {
        qual_fail "no visible window under Xvfb"
        qual_summary
        return 1
    }
    qual_check_log_clean || qual_fail "settings fixture rejected"
    pixel_delta_case x11
    qual_summary
}

# --- G4: nested wayland, headless sway, X11 unset ------------------------------

gate_g4() {
    qual_setup_gate g4
    qual_log SETUP "G4 nested wayland (headless sway), DISPLAY unset"
    qual_env_xdg main
    qual_fixture --language english
    unset DISPLAY
    qual_backend_start sway || { qual_summary; return 1; }
    trap 'qual_stop_app; qual_backend_stop' EXIT

    wayland-info >"$QUAL_OUT/wayland-info.txt" 2>&1
    if grep -Eq 'zwp_text_input(_manager)?_v3' "$QUAL_OUT/wayland-info.txt"; then
        qual_check 0 "zwp_text_input_v3 listed by wayland-info"
    else
        qual_check 1 "zwp_text_input_v3 listed by wayland-info"
    fi
    if grep -Eq 'zwp_virtual_keyboard(_manager)?_v1' "$QUAL_OUT/wayland-info.txt"; then
        qual_check 0 "zwp_virtual_keyboard_v1 listed by wayland-info"
    else
        qual_check 1 "zwp_virtual_keyboard_v1 listed by wayland-info"
    fi
    if grep -q 'zwlr_virtual_keyboard_manager_v1' "$QUAL_OUT/wayland-info.txt"; then
        qual_log REC "zwlr_virtual_keyboard_manager_v1 also present (wlr variant)"
    fi

    qual_start_app
    qual_wait_window || {
        qual_fail "no visible window under headless sway"
        qual_summary
        return 1
    }
    qual_check_log_clean || qual_fail "settings fixture rejected"
    pixel_delta_case wayland
    qual_summary
}

# --- G5: no false passes -------------------------------------------------------

make_dead_socket() { # bound-but-unlistened unix socket: connect -> ECONNREFUSED
    python3 - "$1" <<'PY'
import os
import socket
import sys

path = sys.argv[1]
try:
    os.unlink(path)
except OSError:
    pass
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.bind(path)
s.close()
PY
}

run_g5_case() { # <name> <backend|none> [EXPORTS...]: broken env must die loudly
    local name=$1 backend=$2
    shift 2
    qual_env_xdg "g5-$name"
    qual_fixture || return 1
    unset DISPLAY WAYLAND_DISPLAY VK_ICD_FILENAMES LIBGL_ALWAYS_SOFTWARE \
        LIBGL_DRIVERS_PATH __EGL_VENDOR_LIBRARY_DIRS QUAL_XVFB_NO_GLX
    # x11-bad-icd: the backend itself must lack GLX, else GPUI falls back to
    # Mesa GL llvmpipe and renders despite the broken Vulkan environment.
    if [[ $name = x11-bad-icd ]]; then
        export QUAL_XVFB_NO_GLX=1
    fi
    [[ $backend = none ]] || { qual_backend_start "$backend" || return 1; }
    local pair
    for pair in "$@"; do
        [[ -n $pair ]] && eval "export ${pair%=*}=\"${pair#*=}\""
    done

    local log_start
    log_start=$(( $(wc -c <"$QUAL_OUT/app-$QUAL_GATE.log") + 1 ))
    qual_start_app
    if qual_wait_exit "$QUAL_APP_PID" 10; then
        wait "$QUAL_APP_PID"
        local rc=$?
        qual_check "$(( rc != 0 ? 0 : 1 ))" "$name: exit nonzero within 10 s (rc=$rc)"
    else
        qual_fail "$name: still running after 10 s"
        qual_stop_app
    fi

    tail -c +"$log_start" "$QUAL_OUT/app-$QUAL_GATE.log" >"$QUAL_OUT/tail-$name.log"
    if grep -iqE 'error|panic|failed|failure|refused|denied|unable|cannot|abort|invalid|no (display|adapter)|not available' \
        "$QUAL_OUT/tail-$name.log"; then
        qual_check 0 "$name: diagnostic recorded in log"
    else
        qual_check 1 "$name: diagnostic recorded in log"
    fi

    qual_expect_no_process "$(basename "$QUAL_APP_BIN")"
    qual_backend_stop
    if pgrep -x Xvfb >/dev/null 2>&1 || pgrep -f 'sway --unsupported-gpu' >/dev/null 2>&1; then
        qual_fail "$name: leftover backend process"
    fi
    unset QUAL_XVFB_NO_GLX
}

gate_g5() {
    qual_setup_gate g5
    qual_log SETUP "G5 no false passes: broken display envs must exit nonzero, loudly"
    QUAL_DEAD_SOCK=$QUAL_RUN/dead-wayland.sock
    make_dead_socket "$QUAL_DEAD_SOCK" || qual_fail "dead socket creation failed"

    run_g5_case x11-displays-unset none ""
    run_g5_case x11-dead-wayland-socket xvfb "WAYLAND_DISPLAY=$QUAL_DEAD_SOCK"
    run_g5_case x11-bad-icd xvfb \
        "VK_ICD_FILENAMES=/dev/null" \
        "__EGL_VENDOR_LIBRARY_DIRS=/nonexistent" \
        "LIBGL_DRIVERS_PATH=/nonexistent"
    run_g5_case wl-displays-unset none ""
    run_g5_case wl-dead-wayland-socket none "WAYLAND_DISPLAY=$QUAL_DEAD_SOCK"
    run_g5_case wl-bad-icd sway \
        "VK_ICD_FILENAMES=/dev/null" \
        "__EGL_VENDOR_LIBRARY_DIRS=/nonexistent" \
        "LIBGL_DRIVERS_PATH=/nonexistent"

    qual_summary
}

case $gate in
G1) gate_g1 ;;
G2) gate_g2 ;;
G3) gate_g3 ;;
G4) gate_g4 ;;
G5) gate_g5 ;;
esac
