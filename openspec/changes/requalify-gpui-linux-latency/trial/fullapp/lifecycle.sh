#!/usr/bin/env bash
# G13 (suspend/resume, network link, display loss) and G14 (SIGTERM during
# writes) gates.
# G13: PrepareForSleep true then false on a private system bus; network link
#      down/up in the container netns (unmeasured when CAP_NET_ADMIN is
#      missing); compositor killed while visible: exit within 5 s with a
#      diagnostic and no stranded process; app responds after resume and
#      restores from tray.
# G14: preferences toggles every 50 ms, SIGTERM mid-loop: exit 0 within 5 s,
#      settings.toml and state JSON files parse, no stranded process.
# Usage: lifecycle.sh [suspend|sigterm|sway|xvfb|xwayland|niri]
#      (default sway: a killable compositor with working close-to-tray; niri is
#      the host session and is never killed)
set -uo pipefail

cd "$(dirname "$0")" || exit 1
. ./lib.sh

arg=${1:-sway}
case $arg in
suspend | sigterm) backend=sway ;;
sway | xvfb | xwayland | niri) backend=$arg ;;
*)
    echo "usage: lifecycle.sh [suspend|sigterm|sway|xvfb|xwayland|niri]" >&2
    exit 2
    ;;
esac
qual_setup_gate lifecycle
qual_log SETUP "backend=$backend app=$QUAL_APP_BIN"

qual_backend_start "$backend" || exit 1
trap 'qual_stop_app; qual_stop_watcher; qual_backend_stop' EXIT

QUAL_SESSION_ADDR=${DBUS_SESSION_BUS_ADDRESS:-}
qual_case_xdg() {
    qual_env_xdg "$1"
    [[ -n $QUAL_SESSION_ADDR ]] && export DBUS_SESSION_BUS_ADDRESS=$QUAL_SESSION_ADDR
    return 0
}

AE_DIFF_MIN=150

frame_ae() {
    qual_compare_ae "$1" "$2" || echo 999999999
}

send_key() {
    local key=$1 mod=${2:-}
    if qual_backend_is_x11; then
        [[ -n $mod ]] && key="$mod+$key"
        xdotool key "$key" 2>/dev/null
    elif [[ -n $mod ]]; then
        wtype -M "$mod" -s 100 -k "$key" -s 100 -m "$mod" 2>/dev/null
    else
        wtype -s 150 -k "$key" 2>/dev/null
    fi
}

emit_result() { printf '%s=%s\n' "$1" "$2" >>"$QUAL_OUT/results.kv"; }
mark_unmeasured() { # mark_unmeasured <leg> <reason>
    qual_log UNMEASURED "$1: $2"
    printf '%s\n' "$2" >"$QUAL_OUT/UNMEASURED-$1"
}

# respond_check <label>: the window must react to ctrl+, (preferences modal)
respond_check() {
    local label=$1 a
    qual_focus_window || true
    sleep 0.3
    qual_capture_frame "$label-a" || return 1
    send_key comma ctrl
    sleep 1
    qual_capture_frame "$label-b" || return 1
    send_key Escape
    sleep 0.8
    a=$(frame_ae "$QUAL_OUT/frames/$label-a.png" "$QUAL_OUT/frames/$label-b.png")
    qual_check "$((a > AE_DIFF_MIN ? 0 : 1))" "$label: ui responds to input (ae=$a)"
}

# --- private system bus for PrepareForSleep ------------------------------------

start_system_bus() {
    local cfg=$QUAL_RUN/system.conf sock=$QUAL_RUN/system.sock
    rm -f "$sock"
    cat >"$cfg" <<XML
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-BUS Bus Configuration 1.0//EN"
  "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>system</type>
  <listen>unix:path=$sock</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow user="*"/>
    <allow own="*"/>
    <allow send_type="method_call"/>
    <allow send_type="method_return"/>
    <allow send_type="error"/>
    <allow send_type="signal"/>
    <allow receive_type="method_call"/>
    <allow receive_type="method_return"/>
    <allow receive_type="error"/>
    <allow receive_type="signal"/>
  </policy>
</busconfig>
XML
    dbus-daemon --config-file "$cfg" --nopidfile --fork \
        2>>"$QUAL_OUT/system-bus.log" || return 1
    QUAL_SYSTEM_BUS="unix:path=$sock"
    export DBUS_SYSTEM_BUS_ADDRESS=$QUAL_SYSTEM_BUS
}

emit_sleep() { # emit_sleep true|false
    python3 - "$QUAL_SYSTEM_BUS" "$1" <<'PY_EMIT'
import sys

import dbus

conn = dbus.bus.BusConnection(sys.argv[1])
msg = dbus.lowlevel.SignalMessage(
    "/org/freedesktop/login1", "org.freedesktop.login1.Manager", "PrepareForSleep"
)
msg.append(dbus.Boolean(sys.argv[2] == "true"))
ok = conn.send_message(msg)
conn.flush()
sys.exit(0 if ok else 1)
PY_EMIT
}

# --- case A: suspend, resume, tray restore --------------------------------------

qual_case_xdg suspend
qual_fixture --language english
if ! start_system_bus; then
    mark_unmeasured suspend "private system bus failed to start"
else
    qual_start_watcher
    qual_start_app --tray
    qual_wait_sni "$QUAL_APP_PID" || qual_log WARN "tray item did not register"
    if qual_wait_window; then
        qual_check_log_clean || qual_fail "suspend case rejected the fixture"
        emit_sleep true || mark_unmeasured suspend "PrepareForSleep true emit failed"
        sleep 2
        emit_sleep false || mark_unmeasured suspend "PrepareForSleep false emit failed"
        sleep 2
        qual_check "$(qual_app_alive && echo 0 || echo 1)" "app alive after resume"
        respond_check resume
        qual_capture_frame after-resume || true

        # restore from tray where applicable
        qual_close_window
        sleep 1
        if [[ $(qual_window_count) = 0 ]] && qual_app_alive; then
            qual_log PASS "resume: hidden to tray, process alive"
            qual_tray_activate
            if qual_wait_window 10; then
                qual_check "$(( $(qual_window_count) == 1 ? 0 : 1 ))" \
                    "resume: tray restore opens exactly one window"
            else
                qual_fail "resume: tray restore did not reopen the window"
            fi
        else
            qual_fail "resume: close-to-tray failed (count=$(qual_window_count) alive=$(qual_app_alive && echo yes || echo no))"
        fi
    else
        qual_fail "suspend case: no window"
    fi
fi
MAIN_PID=${QUAL_APP_PID:-}

# --- case B: network link down and up -------------------------------------------

network_lo_down_rc=unmeasured
network_alive_lo_down=unmeasured
network_alive_lo_up=unmeasured
network_responds=unmeasured
if ! command -v ip >/dev/null 2>&1; then
    mark_unmeasured network "ip(8) not installed in the image"
elif ! qual_app_alive; then
    mark_unmeasured network "app died before the network leg"
else
    ip link set lo down 2>>"$QUAL_OUT/harness.log"
    down_rc=$?
    network_lo_down_rc=$down_rc
    if ((down_rc == 0)); then
        sleep 3
        network_alive_lo_down=no
        qual_app_alive && network_alive_lo_down=yes
        qual_check "$( [[ $network_alive_lo_down = yes ]] && echo 0 || echo 1 )" \
            "app alive with lo down"
        ip link set lo up 2>>"$QUAL_OUT/harness.log" || true
        sleep 2
        network_alive_lo_up=no
        qual_app_alive && network_alive_lo_up=yes
        qual_check "$( [[ $network_alive_lo_up = yes ]] && echo 0 || echo 1 )" \
            "app alive after lo up"
        if respond_check network; then
            network_responds=pass
        else
            network_responds=fail
        fi
    elif [[ ${QUAL_WITH_NETADMIN:-0} = 1 ]]; then
        qual_fail "network leg: ip link set lo down refused (rc=$down_rc) despite QUAL_WITH_NETADMIN=1"
    else
        mark_unmeasured network "CAP_NET_ADMIN unavailable (ip link set lo down refused)"
    fi
fi
emit_result network_lo_down_rc "$network_lo_down_rc"
emit_result network_alive_lo_down "$network_alive_lo_down"
emit_result network_alive_lo_up "$network_alive_lo_up"
emit_result network_responds "$network_responds"
qual_stop_app
sleep 1

# --- case C: SIGTERM during settings writes (G14) --------------------------------

qual_case_xdg sigterm
qual_fixture --language english
qual_start_app
if qual_wait_window; then
    qual_focus_window || true
    sleep 0.3
    send_key comma ctrl
    sleep 0.5
    toml=$XDG_CONFIG_HOME/v2ray-rs-dev/settings.toml
    mtime0=$(stat -c %y "$toml" 2>/dev/null || echo absent)

    # settings save loop: one commit attempt every 50 ms through the modal
    (
        for _ in $(seq 1 100); do
            send_key Tab
            sleep 0.025
            send_key space
            sleep 0.025
        done
    ) &
    LOOP_PID=$!
    sleep 2.5 # writes are in flight

    kill -TERM "$QUAL_APP_PID"
    if qual_wait_exit "$QUAL_APP_PID" 5; then
        qual_log PASS "SIGTERM: exited within 5 s"
    else
        qual_fail "SIGTERM: still running 5 s after the signal"
    fi
    wait "$QUAL_APP_PID" 2>/dev/null
    rc=$?
    qual_check "$((rc == 0 ? 0 : 1))" "SIGTERM: exit status 0 (rc=$rc)"
    wait "$LOOP_PID" 2>/dev/null || true

    mtime1=$(stat -c %y "$toml" 2>/dev/null || echo absent)
    qual_check "$([[ "$mtime0" != "$mtime1" ]] && echo 0 || echo 1)" \
        "settings save loop produced writes (mtime $mtime0 -> $mtime1)"
    files=("$toml" "$XDG_DATA_HOME/v2ray-rs-dev/subscriptions.json")
    for j in "$QUAL_XDG/state"/v2ray-rs-dev/*.json; do
        [[ -e $j ]] && files+=("$j")
    done
    if python3 - "${files[@]}" <<'PY_PARSE'
import json
import sys
import tomllib

ok = True
for path in sys.argv[1:]:
    try:
        with open(path, "rb") as fh:
            if path.endswith(".toml"):
                tomllib.load(fh)
            else:
                json.load(fh)
        print(f"parse ok: {path}")
    except Exception as exc:
        print(f"parse FAIL: {path}: {exc}")
        ok = False
sys.exit(0 if ok else 1)
PY_PARSE
    then
        qual_log PASS "settings.toml and state JSON parse after SIGTERM"
    else
        qual_fail "a settings or state file does not parse after SIGTERM"
    fi
    stranded=$(pgrep -f "$(basename "$QUAL_APP_BIN")" 2>/dev/null | grep -vx "$MAIN_PID" || true)
    if [[ -n $stranded ]]; then
        qual_fail "SIGTERM: stranded v2ray-rs process besides the suspend instance"
        printf '%s\n' "$stranded" >>"$QUAL_HARNESS_LOG"
    else
        qual_log PASS "SIGTERM: no stranded v2ray-rs process"
    fi
else
    qual_fail "sigterm case: no window"
    qual_stop_app
fi
qual_stop_app
sleep 1

# --- case D: display loss while visible (G13) ------------------------------------

if [[ $backend = niri ]]; then
    mark_unmeasured display-loss "niri is the host session; it is never killed here"
else
    qual_case_xdg display-loss
    qual_fixture --language english
    qual_start_app
    if ! qual_wait_window; then
        qual_fail "display loss: app not visible before the compositor kill"
        qual_stop_app
    else
        pid=$QUAL_APP_PID
        kill -KILL "$QUAL_BACKEND_PID" 2>/dev/null || true
        wait "$QUAL_BACKEND_PID" 2>/dev/null || true
        QUAL_BACKEND_PID=
        if qual_wait_exit "$pid" 5; then
            qual_log PASS "display loss: app exited within 5 s"
        else
            qual_fail "display loss: app still alive 5 s after the compositor died"
        fi
        log_tail=$(tail -n 50 "$QUAL_OUT/app-$QUAL_GATE.log")
        if grep -iqE 'error|panic|fatal|lost|disconnect|closed|aborted|connection' <<<"$log_tail"; then
            qual_log PASS "display loss: diagnostic present in the app log"
        else
            qual_fail "display loss: no diagnostic in the app log"
        fi
        qual_expect_no_process "$(basename "$QUAL_APP_BIN")" || true
        case $backend in
        xvfb) qual_expect_no_process "Xvfb" || true ;;
        xwayland) qual_expect_no_process "xwayland-satellite" || true ;;
        sway) qual_expect_no_process "sway" || true ;;
        esac
    fi
fi

write_results_json() {
    [[ -f $QUAL_OUT/results.kv ]] || : >"$QUAL_OUT/results.kv"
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
}
write_results_json

qual_summary
rc=$?
qual_log DONE "logs and frames in $QUAL_OUT"
exit $rc
