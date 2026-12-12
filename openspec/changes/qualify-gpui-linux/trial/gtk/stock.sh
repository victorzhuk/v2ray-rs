#!/usr/bin/env bash
set -euo pipefail

if [[ ${1:-} != --inside ]]; then
    script=$(realpath "$0")
    binary=$(realpath "${1:?pass the release binary or the replay test binary}")
    variant=${2:-stock}
    case "$variant" in
        stock) deadline=45s ;;
        baseline|keyed) deadline=8m ;;
        *) printf 'Use stock, baseline or keyed\n' >&2; exit 2 ;;
    esac
    masks=()
    for dir in /usr/bin /usr/local/bin; do
        for name in v2ray xray sing-box v2ray-rs-netctl v2ray-rs-run v2ray-rs-antidpi; do
            if [[ -e "$dir/$name" ]]; then
                masks+=(--ro-bind /dev/null "$dir/$name")
            fi
        done
    done
    exec timeout -k 5s "$deadline" bwrap --ro-bind / / --dev /dev --proc /proc \
        --unshare-net --unshare-pid --die-with-parent --chdir /tmp \
        --tmpfs /home --tmpfs /run/user --tmpfs /tmp \
        --ro-bind "$binary" /tmp/v2ray-rs-ui --ro-bind "$script" /tmp/stock.sh \
        --ro-bind "${XVFB_BIN_DIR:-/usr/bin}" /tmp/xbin \
        --unsetenv DISPLAY --unsetenv WAYLAND_DISPLAY --unsetenv DBUS_SESSION_BUS_ADDRESS \
        --setenv XDG_RUNTIME_DIR /tmp/trial/runtime --setenv GDK_BACKEND x11 \
        --setenv GSK_RENDERER cairo --setenv PATH /tmp/xbin:/usr/bin \
        --setenv V2RAY_RS_GTK_TRIAL "$variant" --setenv V2RAY_RS_REQUIRE_DISPLAY 1 \
        "${masks[@]}" /bin/bash /tmp/stock.sh --inside
fi

if [[ ${2:-} != --session ]]; then
    mkdir -p /tmp/.X11-unix /tmp/trial/{config,data,cache,state,runtime}
    chmod 1777 /tmp/.X11-unix
    chmod 0700 /tmp/trial/runtime
    printf '%s\n' 'version = 1' 'socks_port = 1080' 'http_port = 1081' \
        'onboarding_complete = true' 'auto_update_subscriptions = false' \
        'subscription_update_interval_secs = 86400' 'auto_update_geodata = false' \
        'geodata_update_interval_secs = 604800' 'language = "english"' \
        'minimize_to_tray = false' 'notifications_enabled = false' \
        '[backend]' 'backend_type = "xray"' \
        > /tmp/trial/config/settings.toml
    exec xvfb-run -a -e /dev/stderr -s '-screen 0 1280x800x24 -nolisten tcp -extension GLX' \
        dbus-run-session -- /bin/bash /tmp/stock.sh --inside --session
fi

export XDG_CONFIG_HOME=/tmp/trial/config
export XDG_DATA_HOME=/tmp/trial/data
export XDG_CACHE_HOME=/tmp/trial/cache
export XDG_STATE_HOME=/tmp/trial/state
export LC_ALL=C.UTF-8
if [[ $V2RAY_RS_GTK_TRIAL != stock ]]; then
    /tmp/v2ray-rs-ui subscriptions::replay::gtk_replay --exact --nocapture --test-threads=1 |
        tee /tmp/trial/replay.stdout
    [[ $(< /tmp/trial/replay.stdout) == *'RESULT ticks='* ]]
    exit
fi
/tmp/v2ray-rs-ui --profile test --config-dir /tmp/trial/config --data-dir /tmp/trial/data \
    --cache-dir /tmp/trial/cache --state-dir /tmp/trial/state --runtime-dir /tmp/trial/runtime \
    2>/tmp/trial/stock.stderr &
pid=$!
for (( attempt = 0; attempt < 100; attempt++ )); do
    kill -0 "$pid"
    if properties=$(xprop -name 'V2Ray Manager' _NET_WM_PID 2>/dev/null) &&
        [[ $properties == *"= $pid" ]]; then
        kill -TERM "$pid"
        wait "$pid"
        cat /tmp/trial/stock.stderr >&2
        log=$(< /tmp/trial/stock.stderr)
        [[ $log != *'corrupt config file'* && $log == *'quit requested plan=exit'* ]]
        printf 'STOCK GTK window matched PID %s and exited on SIGTERM\n' "$pid"
        exit 0
    fi
    sleep 0.1
done
cat /tmp/trial/stock.stderr >&2
printf 'Stock GTK window did not appear\n' >&2
exit 1
