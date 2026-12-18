#!/usr/bin/env bash
# Tray restore gate: every restore path opens exactly one window.
# Usage: tray-restore.sh [xvfb|xwayland|niri|sway]
# Run inside BOUNDED; the binary comes from APP_BIN (default /work/bin/candidate/v2ray-rs).
set -uo pipefail

cd "$(dirname "$0")" || exit 1
. ./lib.sh

backend=${1:-xvfb}
qual_setup_gate tray-restore
qual_log SETUP "backend=$backend app=$QUAL_APP_BIN"

trap 'qual_stop_app; qual_stop_watcher; qual_backend_stop' EXIT

cleanup_case() {
    qual_stop_app
    qual_stop_watcher
    qual_backend_stop
    unset QUAL_APP_PID QUAL_WATCHER_PID
}

# hide_and_expect: close request parks the window, the process stays alive.
hide_and_expect_hidden() {
    local label=$1
    qual_close_window
    sleep 1
    local count
    count=$(qual_window_count)
    if [[ $count = 0 ]] && qual_app_alive; then
        qual_log PASS "$label: hidden, process alive"
        return 0
    fi
    qual_fail "$label: count=$count alive=$(qual_app_alive && echo yes || echo no)"
    return 1
}

qual_restore_expect_window() {
    local label=$1
    local pid_before=${QUAL_APP_PID:-}
    if ! qual_wait_window "$QUAL_WINDOW_WAIT"; then
        qual_fail "$label: no window appeared"
        return 1
    fi
    local count ok=0
    count=$(qual_window_count)
    local pid_now
    pid_now=$(cat "$QUAL_OUT/app.pid" 2>/dev/null || echo '?')
    [[ $count = 1 ]] || ok=1
    [[ $pid_now = "$pid_before" ]] || ok=1
    qual_check $ok "$label: one window, pid stable (count=$count pid=$pid_now)"
    if qual_capture_frame "$label" && qual_frame_nonblank "$QUAL_OUT/frames/$label.png"; then
        qual_log PASS "$label: frame nonblank"
    else
        qual_fail "$label: frame blank or missing"
    fi
}

# --- case A: tray watcher host present -----------------------------------------

qual_env_xdg main
qual_backend_start "$backend" || exit 1
qual_fixture
qual_start_watcher
qual_start_app --tray

if qual_wait_sni "$QUAL_APP_PID"; then
    qual_log PASS "SNI item registered with the watcher"
else
    qual_fail "SNI item never registered"
fi
qual_check_log_clean || qual_fail "settings fixture rejected"

if qual_wait_window; then
    local_count=$(qual_window_count)
    qual_check "$((local_count == 1 ? 0 : 1))" "initial: one window (count=$local_count)"
    qual_capture_frame initial
else
    qual_fail "initial window never appeared"
    tail -n 40 "$QUAL_OUT/app-$QUAL_GATE.log" >>"$QUAL_HARNESS_LOG"
    exit 1
fi

# restore path 1: tray icon Activate
hide_and_expect_hidden before-tray
qual_tray_activate
qual_restore_expect_window tray-activate

# restore path 2: D-Bus org.freedesktop.Application Activate
hide_and_expect_hidden before-dbus
qual_dbus_activate
qual_restore_expect_window dbus-activate

# restore path 3: menu Event("clicked") on Open Main Window
hide_and_expect_hidden before-menu
if qual_menu_open; then
    qual_log PASS "menu layout carries Open Main Window"
else
    qual_fail "menu Event invocation failed"
fi
qual_restore_expect_window menu-event

# ten close-and-restore cycles stay at one window with a constant pid
cycles_ok=0
pid0=${QUAL_APP_PID:-}
for i in $(seq 1 10); do
    qual_close_window
    sleep 0.5
    qual_tray_activate
    if qual_wait_window "$QUAL_WINDOW_WAIT" \
        && [[ $(( $(qual_window_count) )) = 1 ]] \
        && qual_app_alive \
        && [[ ${QUAL_APP_PID:-} = "$pid0" ]]; then
        cycles_ok=$((cycles_ok + 1))
    else
        qual_fail "cycle $i: restore failed"
        break
    fi
done
qual_check "$((cycles_ok == 10 ? 0 : 1))" "10 close and restore cycles at one window ($cycles_ok/10)"
qual_capture_frame after-cycles

# triple Activate must not stack windows
qual_tray_activate
qual_tray_activate
qual_tray_activate
sleep 1
triple_count=$(qual_window_count)
qual_check "$((triple_count == 1 ? 0 : 1))" "triple Activate opens one window (count=$triple_count)"

# watcher loss while hidden: activation still presents the window
hide_and_expect_hidden before-hostlost
qual_watcher_ctl exit
sleep 1
owned=$(gdbus call --session \
    --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
    --method org.freedesktop.DBus.NameHasOwner org.kde.StatusNotifierWatcher 2>/dev/null \
    | grep -c true || true)
qual_check "$((owned == 0 ? 0 : 1))" "watcher gone after exit command"
qual_tray_activate
qual_restore_expect_window hostlost-present

# watcher return: item re-registers, window stays single
qual_start_watcher
sleep 1
qual_tray_activate
qual_restore_expect_window watcher-return
if grep -q "item registered $QUAL_SNI_BASE-$QUAL_APP_PID" "$QUAL_OUT/watcher.log"; then
    qual_log PASS "watcher saw the item re-register"
else
    qual_fail "watcher log lacks re-registration"
fi

cleanup_case

# --- case B: no watcher host at start -------------------------------------------

qual_env_xdg nohost
qual_backend_start "$backend" || exit 1
qual_fixture
qual_start_app --tray
qual_wait_window || qual_fail "nohost: initial window missing"
qual_close_window
if qual_wait_exit "$QUAL_APP_PID" "$QUAL_EXIT_WAIT"; then
    qual_log PASS "nohost: close exits the app"
else
    qual_fail "nohost: app survived close without a tray host"
    qual_stop_app
fi
qual_expect_no_process "$(basename "$QUAL_APP_BIN")" || true

qual_summary
rc=$?
qual_log DONE "frames and logs in $QUAL_OUT"
exit $rc
