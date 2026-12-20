#!/usr/bin/env bash
# Keyboard gate (G6): Ctrl+, opens preferences, Escape closes it, Ctrl+Q exits,
# Tab reaches the connect button and Space/Enter toggle the connection.
# Runs for the english and russian fixtures in one invocation.
# Usage: keyboard.sh [xvfb|xwayland|niri|sway]
# Run inside BOUNDED; binary from APP_BIN; artifacts in /work/out/keyboard/.
set -uo pipefail

cd "$(dirname "$0")" || exit 1
. ./lib.sh

backend=${1:-xvfb}
qual_setup_gate keyboard
qual_log SETUP "backend=$backend app=$QUAL_APP_BIN"

qual_backend_start "$backend" || exit 1
trap 'qual_stop_app; qual_backend_stop' EXIT

# Deterministic pixel thresholds (image is 1280x800 at 1x scale).
PREFS_DELTA_MIN=10000    # the preferences modal repaints most of the window
CLOSE_DELTA_MAX=8000     # closing the modal returns to the baseline frame
TOGGLE_DELTA_MIN=1000    # connect state change repaints status bar and button
RETURN_DELTA_MIN=3000    # the second toggle changes the frame again
RESET_DELTA_MAX=25000    # after toggle-off the frame is near the pre-toggle one
CROP_FOCUS_MIN=50        # connect-button crop changes when focus lands on it
CROP_TOGGLE_MIN=300      # crop changes again when the label toggles
# qual_key <spec>: spec uses '+' for modifiers, e.g. ctrl+comma, Escape, Tab.
qual_key() {
    local spec=$1
    if qual_backend_is_x11; then
        xdotool key --clearmodifiers "$spec"
    else
        local -a args=(-s 300)
        local -a rel=()
        local k=$spec part
        while [[ $k == *+* ]]; do
            part=${k%%+*}
            k=${k#*+}
            args+=(-M "$part" -s 200)
            rel+=(-m "$part")
        done
        args+=(-k "$k" -s 200 "${rel[@]}")
        wtype "${args[@]}"
    fi
}

# qual_type <text>: plain keystrokes into the focused window.
qual_type() {
    if qual_backend_is_x11; then
        xdotool type --clearmodifiers --delay 60 "$1"
    else
        wtype -s 150 "$1"
    fi
}

# qual_delta <a.png> <b.png>: differing pixel count (compare -metric AE).
qual_delta() {
    qual_compare_ae "$1" "$2" || printf '%s' 0
}

# snap <name>: capture a frame and fail when it is blank or missing.
snap() {
    local name=$1
    if qual_capture_frame "$name" && qual_frame_nonblank "$QUAL_OUT/frames/$name.png"; then
        return 0
    fi
    qual_fail "frame $name blank or missing"
    return 1
}

# connect_crop <frame.png> <out.png>: crop the bottom-right status bar region
# that holds the connect button. X11 only (window geometry via xdotool).
connect_crop() {
    local frame=$1 out=$2 wid X=0 Y=0 W=0 H=0 cx cy
    wid=$(qual_window_ids | head -n1)
    [[ -n $wid ]] || return 1
    eval "$(xdotool getwindowgeometry --shell "$wid")"
    X=${X:-0} Y=${Y:-0} W=${WIDTH:-0} H=${HEIGHT:-0}
    ((W > 0 && H > 0)) || return 1
    cx=$((X + W - 250))
    cy=$((Y + H - 72))
    ((cx < 0)) && cx=0
    ((cy < 0)) && cy=0
    convert "$frame" -crop "250x72+${cx}+${cy}" +repage "$out"
}

run_case() {
    local lang=$1
    local f=$QUAL_OUT/frames
    qual_log CASE "language=$lang"

    qual_env_xdg "kb-$lang"
    FIXTURE_LANGUAGE=$lang qual_fixture
    qual_start_app
    if ! qual_wait_window; then
        qual_fail "$lang: no window appeared"
        qual_stop_app
        return 1
    fi
    qual_check_log_clean || qual_fail "$lang: settings fixture rejected"
    qual_focus_window
    sleep 0.5

    snap "baseline-$lang" || { qual_stop_app; return 1; }

    # --- Ctrl+, opens the preferences modal -------------------------------
    if qual_key ctrl+comma; then
        sleep 1
        local d
        snap "prefs-open-$lang" || true
        d=$(qual_delta "$f/baseline-$lang.png" "$f/prefs-open-$lang.png")
        qual_check "$((d >= PREFS_DELTA_MIN ? 0 : 1))" \
            "$lang: Ctrl+, opens preferences (delta=$d)"

        # --- Escape closes it ---------------------------------------------
        if qual_key Escape; then
            sleep 1
            snap "prefs-closed-$lang" || true
            d=$(qual_delta "$f/prefs-open-$lang.png" "$f/prefs-closed-$lang.png")
            qual_check "$((d >= PREFS_DELTA_MIN ? 0 : 1))" \
                "$lang: Escape closes preferences (delta=$d)"
            d=$(qual_delta "$f/baseline-$lang.png" "$f/prefs-closed-$lang.png")
            qual_check "$((d <= CLOSE_DELTA_MAX ? 0 : 1))" \
                "$lang: Escape returns to baseline (delta=$d)"
        else
            qual_fail "$lang: Escape key not delivered"
        fi
    else
        qual_fail "$lang: ctrl+comma key not delivered"
    fi

    # --- Ctrl+Q exits ------------------------------------------------------
    local pid=${QUAL_APP_PID:-}
    if qual_key ctrl+q; then
        if qual_wait_exit "$pid" "$QUAL_EXIT_WAIT"; then
            local rc=0
            wait "$pid" 2>/dev/null || rc=$?
            qual_check "$((rc == 0 ? 0 : 1))" "$lang: Ctrl+Q exits (rc=$rc)"
        else
            qual_fail "$lang: Ctrl+Q did not exit within ${QUAL_EXIT_WAIT}s"
        fi
        qual_expect_no_process "$(basename "$QUAL_APP_BIN")" || true
        unset QUAL_APP_PID
    else
        qual_fail "$lang: ctrl+q key not delivered"
        qual_stop_app
        unset QUAL_APP_PID
    fi

    # --- relaunch and reach the connect button from the keyboard -----------
    qual_start_app
    if ! qual_wait_window; then
        qual_fail "$lang: relaunched window missing"
        qual_stop_app
        return 1
    fi
    qual_focus_window
    sleep 0.5
    snap "connect-before-$lang" || { qual_stop_app; return 1; }

    local crop_ref="" crop_reached="" crop_cur="" crop_fin=""
    if qual_backend_is_x11; then
        crop_ref=$f/connect-crop-ref-$lang.png
        connect_crop "$f/connect-before-$lang.png" "$crop_ref" || crop_ref=""
    fi

    local d dcrop reached=0 prev="$f/connect-before-$lang.png" cur
    if ! qual_key shift+Tab; then
        qual_fail "$lang: Shift+Tab key not delivered"
    else
        sleep 0.5
        cur=$f/connect-focus-$lang.png
        snap "connect-focus-$lang" || true
        d=$(qual_delta "$prev" "$cur")
        if [[ -n $crop_ref ]]; then
            crop_cur=$f/connect-crop-focus-$lang.png
            if connect_crop "$cur" "$crop_cur"; then
                dcrop=$(qual_delta "$crop_ref" "$crop_cur")
                if ((dcrop >= CROP_FOCUS_MIN)); then
                    reached=1
                    crop_reached=$crop_cur
                fi
            fi
        elif ((d >= CROP_FOCUS_MIN)); then
            reached=1
        fi
        qual_log KEY "shift+Tab ($lang): delta=$d crop=${dcrop:-n/a} reached=$reached"
        if qual_backend_is_x11; then
            qual_check "$((reached == 1 ? 0 : 1))" \
                "$lang: Shift+Tab reaches connect button (crop delta=${dcrop:-0})"
        else
            qual_check "$((reached == 1 ? 0 : 1))" \
                "$lang: Shift+Tab reaches connect button (delta=$d)"
            qual_log NOTE "$lang: wayland rung detects the toggle by frame signature only"
        fi
    fi

    # --- Space toggles connect --------------------------------------------
    if qual_key space; then
        sleep 2.0
        snap "space-$lang" || true
        d=$(qual_delta "$f/connect-before-$lang.png" "$f/space-$lang.png")
        qual_check "$((d >= TOGGLE_DELTA_MIN ? 0 : 1))" \
            "$lang: Space toggles connect (delta=$d)"
        if [[ -n ${crop_reached:-} ]]; then
            crop_cur=$f/connect-crop-space-$lang.png
            connect_crop "$f/space-$lang.png" "$crop_cur" || true
            dcrop=$(qual_delta "$crop_reached" "${crop_cur:-$crop_reached}")
            qual_check "$((dcrop >= CROP_TOGGLE_MIN ? 0 : 1))" \
                "$lang: connect button label changed after Space (crop delta=$dcrop)"
        fi
    else
        qual_fail "$lang: space key not delivered"
    fi

    # --- Enter toggles back -------------------------------------------------
    if qual_key Return; then
        sleep 2.5
        snap "enter-$lang" || true
        d=$(qual_delta "$f/space-$lang.png" "$f/enter-$lang.png")
        qual_check "$((d >= RETURN_DELTA_MIN ? 0 : 1))" \
            "$lang: Enter toggles again (delta=$d)"
        d=$(qual_delta "$f/connect-before-$lang.png" "$f/enter-$lang.png")
        qual_check "$((d <= RESET_DELTA_MAX ? 0 : 1))" \
            "$lang: connection returns to initial state (delta=$d)"
        if [[ -n ${crop_reached:-} ]]; then
            crop_fin=$f/connect-crop-enter-$lang.png
            connect_crop "$f/enter-$lang.png" "$crop_fin" || true
            dcrop=$(qual_delta "$crop_fin" "${crop_cur:-$crop_fin}")
            qual_check "$((dcrop >= CROP_TOGGLE_MIN ? 0 : 1))" \
                "$lang: connect button label restored after Enter (crop delta=$dcrop)"
        fi
    else
        qual_fail "$lang: Return key not delivered"
    fi

    if qual_app_alive; then
        qual_log PASS "$lang: app alive after keyboard sequence"
    else
        qual_fail "$lang: app died during toggle sequence"
    fi
    qual_capture_frame "final-$lang" || true

    qual_check_log_clean || qual_fail "$lang: corrupt config after sequence"
    qual_stop_app
    qual_expect_no_process "$(basename "$QUAL_APP_BIN")" || true
    qual_expect_no_process xray || true
}

run_case english
run_case russian

qual_summary
rc=$?
qual_log DONE "frames and logs in $QUAL_OUT"
exit $rc
