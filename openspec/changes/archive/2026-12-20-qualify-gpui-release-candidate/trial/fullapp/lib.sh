#!/usr/bin/env bash
# Shared contract for the full-application qualification harness.
# Runs inside the BOUNDED container: /work is the scratch mount, /work/out/<gate>
# holds logs and frames, /work/run/<gate> holds private per-case XDG trees.
#
# Host side: qual_docker wraps the one bounded docker invocation every gate uses.
# Container side: everything else. Source this file; no global shell options are
# set or unset, so callers keep their own strict mode.

# --- constants (overridable through the environment) -------------------------

QUAL_APP_ID=${QUAL_APP_ID:-com.github.v2ray-rs.dev}
QUAL_APP_TITLE=${QUAL_APP_TITLE:-V2Ray Manager}
QUAL_SNI_BASE=${QUAL_SNI_BASE:-org.kde.StatusNotifierItem}
QUAL_WORK=${QUAL_WORK:-/work}
QUAL_OUT_ROOT=${QUAL_OUT_ROOT:-$QUAL_WORK/out}
QUAL_LIB_DIR=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)
QUAL_FIXTURE=${QUAL_FIXTURE:-$QUAL_LIB_DIR/fixture.sh}
QUAL_WATCHER=${QUAL_WATCHER:-$QUAL_LIB_DIR/fake_watcher.py}
QUAL_APP_BIN=${APP_BIN:-/work/bin/candidate/v2ray-rs}
QUAL_WINDOW_WAIT=${QUAL_WINDOW_WAIT:-30}
QUAL_EXIT_WAIT=${QUAL_EXIT_WAIT:-5}
QUAL_KEY_PID=
QUAL_KEY_FD=

# --- host side ---------------------------------------------------------------

# Frozen at source time: qual_env_xdg rewrites HOME inside the container, and
# qual_docker must still point at the real scratch root.
QUAL_SCRATCH_DEFAULT=${BOUNDED_WORK:-$HOME/.cache/omp/scratch/v2ray-rs-ship-retire}

# Rebuild the BOUNDED docker invocation. Optional env:
#   QUAL_WITH_GPU=1     add the AMD render node
#   QUAL_WITH_WAYLAND=1 add the host niri socket
#   QUAL_WITH_NETADMIN=1 add CAP_NET_ADMIN and drop back to uid 1000 with the
#                       capability kept in the inherited/ambient sets
#   BOUNDED_IMAGE, BOUNDED_WORK  image and scratch root
qual_host_niri_socket() {
    local rt=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
    local sock
    if [[ -n ${NIRI_SOCKET:-} && -S ${NIRI_SOCKET:-} ]]; then
        printf '%s\n' "$NIRI_SOCKET"
        return 0
    fi
    for sock in "$rt"/niri.wayland-1.*.sock "$rt"/niri.wayland-*.sock; do
        if [[ -S $sock ]]; then
            printf '%s\n' "$sock"
            return 0
        fi
    done
    return 1
}

qual_docker() {
    local script=$1
    shift
    local image=${BOUNDED_IMAGE:-v2ray-rs-qual:arch}
    local scratch=${BOUNDED_WORK:-$QUAL_SCRATCH_DEFAULT}
    local -a mounts=()
    [[ ${QUAL_WITH_GPU:-0} = 1 ]] && mounts+=(--device /dev/dri/renderD128)
    if [[ ${QUAL_WITH_WAYLAND:-0} = 1 ]]; then
        local rt=${XDG_RUNTIME_DIR:-/run/user/$(id -u)}
        local niri_sock
        niri_sock=$(qual_host_niri_socket) || niri_sock="$rt/niri.wayland-1.25863.sock"
        mounts+=(
            -v "$rt/wayland-1:/run/wayland-0"
            -v "$niri_sock:/run/user/1000/niri.wayland-0.sock"
        )
    fi
    local -a docker_args=(--rm --init --cpus "${QUAL_CPUS:-4}" --memory 8g --memory-swap 8g
        --pids-limit 512 --network none --ipc private
        -e QUAL_WITH_GPU="${QUAL_WITH_GPU:-0}"
        -e QUAL_WITH_WAYLAND="${QUAL_WITH_WAYLAND:-0}"
        -e QUAL_OUT_ROOT="${QUAL_CONTAINER_OUT_ROOT:-/work/out}"
        -e HOST_WORK="$scratch"
        --user 1000:1000 -v "$scratch:/work" "${mounts[@]}")
    local -a inner=(bash "/work/$script" "$@")
    local entrypoint=dbus-run-session
    local -a entry_pre=()
    if [[ ${QUAL_WITH_NETADMIN:-0} = 1 ]]; then
        docker_args+=(--cap-add NET_ADMIN --user 0:0 -e QUAL_WITH_NETADMIN=1)
        # Root starts setpriv, which drops to uid 1000 with NET_ADMIN kept in
        # the inherited/ambient sets and execs dbus-run-session: the session
        # bus and every app under it then run as uid 1000.
        entrypoint=setpriv
        entry_pre=(--reuid 1000 --regid 1000 --init-groups
            --inh-caps +net_admin --ambient-caps +net_admin --)
        inner=(dbus-run-session -- "${inner[@]}")
    fi
    docker run "${docker_args[@]}" \
        --entrypoint "$entrypoint" "$image" "${entry_pre[@]}" "${inner[@]}"
}

qual_is_container() {
    [[ -d $QUAL_WORK && ( -e /.dockerenv || ${QUAL_FORCE_CONTAINER:-0} = 1 )]]
}

qual_binary_sha256() {
    local sum
    sum=$(sha256sum -- "$1" 2>/dev/null) || return 1
    sum=${sum%% *}
    [[ $sum =~ ^[0-9a-f]{64}$ ]] || return 1
    printf '%s\n' "$sum"
}

# --- container side: bookkeeping ---------------------------------------------

qual_setup_gate() {
    QUAL_GATE=$1
    QUAL_OUT=$QUAL_OUT_ROOT/$QUAL_GATE
    QUAL_RUN=$QUAL_WORK/run/$QUAL_GATE
    mkdir -p "$QUAL_OUT/frames" "$QUAL_RUN"
    QUAL_HARNESS_LOG=$QUAL_OUT/harness.log
    : >"$QUAL_HARNESS_LOG"
}

# qual_out_suffix <backend>: call right after qual_setup_gate when one gate
# runs per backend. Outputs move to out/<gate>-<backend>, the private run tree
# to run/<gate>-<backend>, and the harness log restarts in the new directory.
qual_out_suffix() {
    local backend=$1
    QUAL_OUT=$QUAL_OUT-$backend
    QUAL_RUN=$QUAL_RUN-$backend
    mkdir -p "$QUAL_OUT/frames" "$QUAL_RUN"
    QUAL_HARNESS_LOG=$QUAL_OUT/harness.log
    : >"$QUAL_HARNESS_LOG"
}

qual_log() {
    local tag=$1
    shift
    printf '%s [%s] %s\n' "$(date -u +%H:%M:%S)" "$tag" "$*" | tee -a "$QUAL_HARNESS_LOG" >&2
}

qual_fail() {
    qual_log FAIL "$*"
    QUAL_FAILURES=$((QUAL_FAILURES + 1))
}

# Tracked assertions; the gate script prints the tally at the end.
QUAL_FAILURES=0
qual_check() {
    local ok=$1
    shift
    if [[ $ok = 0 ]]; then
        qual_log PASS "$*"
    else
        qual_fail "$*"
    fi
    return $ok
}

qual_summary() {
    if ((QUAL_FAILURES == 0)); then
        qual_log DONE "$QUAL_GATE: all checks passed"
        return 0
    fi
    qual_log DONE "$QUAL_GATE: $QUAL_FAILURES failing checks"
    return 1
}

# --- container side: private XDG profile -------------------------------------

# qual_env_xdg <case>: create an isolated profile tree and point the current
# shell at it. AppPaths joins the dev qualifier itself, so the dirs here are
# the plain XDG roots.
qual_env_xdg() {
    local case=$1
    local root=$QUAL_RUN/$case
    local runtime=$root/runtime
    if [[ -n ${QUAL_SHORT_RUNTIME:-} ]]; then
        runtime=$QUAL_SHORT_RUNTIME/app-$case
    fi
    export QUAL_XDG=$root
    QUAL_HOME=$root/home
    mkdir -p "$QUAL_HOME"/{config,data,cache} "$runtime" "$root/state"
    chmod 700 "$runtime"
    export HOME=$QUAL_HOME
    export XDG_CONFIG_HOME=$QUAL_HOME/config
    export XDG_DATA_HOME=$QUAL_HOME/data
    export XDG_CACHE_HOME=$QUAL_HOME/cache
    export XDG_STATE_HOME=$root/state
    export XDG_RUNTIME_DIR=$runtime
    if [[ -n ${QUAL_BACKEND_RUNTIME:-} && $QUAL_BACKEND_RUNTIME != "$XDG_RUNTIME_DIR" && -d $QUAL_BACKEND_RUNTIME ]]; then
        local sock
        for sock in "$QUAL_BACKEND_RUNTIME"/wayland-* \
            "$QUAL_BACKEND_RUNTIME"/sway-ipc.*.sock \
            "$QUAL_BACKEND_RUNTIME"/niri.wayland-*.sock; do
            [[ -S $sock ]] || continue
            ln -sf "$sock" "$XDG_RUNTIME_DIR/$(basename "$sock")"
        done
        if [[ ${SWAYSOCK:-} == "$QUAL_BACKEND_RUNTIME"/* ]]; then
            SWAYSOCK=$XDG_RUNTIME_DIR/$(basename "$SWAYSOCK")
            export SWAYSOCK
        fi
        if [[ ${NIRI_SOCKET:-} == "$QUAL_BACKEND_RUNTIME"/* ]]; then
            NIRI_SOCKET=$XDG_RUNTIME_DIR/$(basename "$NIRI_SOCKET")
            export NIRI_SOCKET
        fi
    fi
}

# Seed settings.toml and subscriptions.json into the current XDG tree.
# FIXTURE_LANGUAGE / FIXTURE_APPEARANCE steer the content (see fixture.sh).
qual_fixture() {
    FIXTURE_HOME=${XDG_CONFIG_HOME%/config} python3 "$QUAL_FIXTURE" "$@" \
        || qual_fail "fixture generation failed"
}

# --- container side: app lifecycle --------------------------------------------

# qual_start_app [--tray] [extra args...]
#   --tray adds --install-icons, the only way a development profile installs
#   its tray service (crates/ui/src/platform.rs should_install_icons).
qual_start_app() {
    local tray=0
    local -a extra=()
    local arg
    for arg in "$@"; do
        case $arg in
        --tray) tray=1 ;;
        *) extra+=("$arg") ;;
        esac
    done
    local -a cmd=("$QUAL_APP_BIN" --profile development)
    ((tray)) && cmd+=(--install-icons)
    cmd+=("${extra[@]}")
    local digest
    digest=$(qual_binary_sha256 "${cmd[0]}") || digest=missing
    qual_log APP "start: ${cmd[*]} sha256=$digest"
    PATH="$QUAL_WORK/bin:$PATH" \
        V2RAY_RS_LOCALE_DIR="${V2RAY_RS_LOCALE_DIR:-$QUAL_WORK/locale}" \
        "${cmd[@]}" >>"$QUAL_OUT/app-$QUAL_GATE.log" 2>&1 &
    QUAL_APP_PID=$!
    echo "$QUAL_APP_PID" >"$QUAL_OUT/app.pid"
}

# qual_enable_a11y: flip the bus-level accessibility switch. accesskit_unix
# only registers its AT-SPI adapter after org.a11y.Status.IsEnabled becomes
# true, so gates that read the tree through AT-SPI must set it once the app
# runs. A missing org.a11y.Bus only means no screen reader support on this
# rung: the failure is suppressed, never fatal.
qual_enable_a11y() {
    gdbus call --session --dest org.a11y.Bus --object-path /org/a11y/bus \
        --method org.freedesktop.DBus.Properties.Set \
        org.a11y.Status IsEnabled '<true>' >/dev/null 2>&1 || true
}

qual_app_alive() {
    [[ -n ${QUAL_APP_PID:-} ]] && kill -0 "$QUAL_APP_PID" 2>/dev/null
}

# qual_wait_exit <pid> <seconds>: 0 when the process exited in time.
qual_wait_exit() {
    local pid=$1 limit=$2 waited=0
    while kill -0 "$pid" 2>/dev/null; do
        ((waited >= limit * 5)) && return 1
        sleep 0.2
        waited=$((waited + 1))
    done
    return 0
}

qual_stop_app() {
    local pid=${1:-${QUAL_APP_PID:-}}
    [[ -n $pid ]] || return 0
    kill -TERM "$pid" 2>/dev/null || return 0
    qual_wait_exit "$pid" "$QUAL_EXIT_WAIT" || kill -KILL "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
}

# Fail when the settings loader logged a corrupt file and fell back.
qual_check_log_clean() {
    local log=$QUAL_OUT/app-$QUAL_GATE.log
    if grep -Fq 'corrupt config file, using defaults' "$log"; then
        qual_fail "app log reports corrupt config file"
        return 1
    fi
    return 0
}

# qual_expect_no_process <pattern>: no stranded process matching the pattern.
qual_expect_no_process() {
    local pattern=$1
    if pgrep -f "$pattern" >/dev/null 2>&1; then
        qual_fail "stranded process matches: $pattern"
        pgrep -af "$pattern" >>"$QUAL_HARNESS_LOG" || true
        return 1
    fi
    return 0
}

# --- container side: tray watcher ---------------------------------------------

# Start the watcher with its stdin on a FIFO the harness holds open, so
# dbus-run-session's closed stdin never signals EOF to the control loop.
qual_start_watcher() {
    local outfile=$QUAL_OUT/watcher.log
    local ctl=$QUAL_RUN/watcher.ctl
    rm -f "$ctl"
    mkfifo "$ctl" || return 1
    exec {QUAL_WATCHER_CTL_FD}<> "$ctl"
    QUAL_WATCHER_CTL=$ctl
    : >"$outfile"
    python3 "$QUAL_WATCHER" <"$ctl" >>"$outfile" 2>&1 &
    QUAL_WATCHER_PID=$!
    local i=0
    while ((i < 50)); do
        if gdbus call --session --dest org.freedesktop.DBus \
            --object-path /org/freedesktop/DBus \
            --method org.freedesktop.DBus.NameHasOwner \
            org.kde.StatusNotifierWatcher 2>/dev/null | grep -q true; then
            return 0
        fi
        sleep 0.1
        i=$((i + 1))
    done
    return 1
}

# qual_watcher_ctl <command>: exit | drop | restore | host on|off | items
qual_watcher_ctl() {
    if [[ -z ${QUAL_WATCHER_CTL:-} ]]; then
        qual_fail "watcher control pipe missing"
        return 1
    fi
    printf '%s\n' "$1" >"$QUAL_WATCHER_CTL"
}

qual_stop_watcher() {
    [[ -n ${QUAL_WATCHER_PID:-} ]] || return 0
    if [[ -n ${QUAL_WATCHER_CTL_FD:-} ]]; then
        eval "exec ${QUAL_WATCHER_CTL_FD}>&-" 2>/dev/null || true
        QUAL_WATCHER_CTL_FD=
    fi
    kill -TERM "$QUAL_WATCHER_PID" 2>/dev/null || true
    wait "$QUAL_WATCHER_PID" 2>/dev/null || true
    rm -f "${QUAL_WATCHER_CTL:-}" 2>/dev/null || true
    QUAL_WATCHER_PID=
    QUAL_WATCHER_CTL=
}

# Resolve the item's bus name (ksni suffixes -<pid>-<n>).
qual_sni_name() {
    local pid=${1:-${QUAL_APP_PID:-}}
    gdbus call --session --dest org.freedesktop.DBus \
        --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.ListNames 2>/dev/null |
        tr ',' '\n' | tr -d "[]' \"()" |
        grep -m1 "^${QUAL_SNI_BASE}-${pid}-" || true
}

qual_wait_sni() {
    local pid=$1 limit=${QUAL_WINDOW_WAIT} waited=0
    while ((waited < limit)); do
        if [[ -n $(qual_sni_name "$pid") ]]; then
            return 0
        fi
        sleep 0.5
        waited=$((waited + 1))
    done
    return 1
}

# --- container side: backend and windows --------------------------------------

QUAL_BACKEND=${QUAL_BACKEND:-xvfb}

# Starts a headless sway in the private runtime dir and exports WAYLAND_DISPLAY
# and SWAYSOCK. The container's /usr/bin/sway carries file capabilities that
# fail under the container bounding set, so a copied binary is used.
qual_newest_socket() {
    local dir=$1 pattern=$2 exclude=${3:-}
    local -a find_args=("$dir" -maxdepth 1 -name "$pattern" ! -name '*.lock')
    [[ -n $exclude ]] && find_args+=(! -name "$exclude")
    local path
    while read -r _ path; do
        [[ -S $path ]] || continue
        printf '%s\n' "$path"
        return 0
    done < <(find "${find_args[@]}" -printf '%T@ %p\n' 2>/dev/null | sort -nr)
    return 1
}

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
        "$sway_bin" --unsupported-gpu -c /dev/null >/dev/null 2>&1 &
    QUAL_BACKEND_PID=$!
    local i=0 sock=""
    while ((i < 50)); do
        sock=$(qual_newest_socket "$XDG_RUNTIME_DIR" 'wayland-*')
        [[ -n $sock ]] && break
        sleep 0.1
        i=$((i + 1))
    done
    local i=0 sock=""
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

# --- container side: persistent Wayland virtual keyboard ----------------------

# Build a small client that keeps one zwp_virtual_keyboard_v1 alive for the
# whole gate. Transient wtype devices make headless sway drop keyboard focus,
# and niri 26.04 virtual keyboards bypass the input-method grab. Keys are sent
# on the compositor display passed to qual_wlinject_start; for nested niri that
# is the outer sway display, so niri receives them as normal keyboard input.
qual_wlinject_build() {
    local bin=$QUAL_RUN/_wlinject
    [[ -x $bin ]] && return 0
    local -a pc_flags=()
    read -r -a pc_flags <<<"$(pkg-config --cflags --libs wayland-client xkbcommon)"
    wayland-scanner client-header "$QUAL_LIB_DIR/virtual-keyboard.xml" \
        "$QUAL_RUN/virtual-keyboard-protocol.h" &&
        wayland-scanner private-code "$QUAL_LIB_DIR/virtual-keyboard.xml" \
            "$QUAL_RUN/virtual-keyboard-protocol.c" &&
        gcc -O2 -I"$QUAL_RUN" -o "$bin" "$QUAL_LIB_DIR/wlinject.c" \
            "$QUAL_RUN/virtual-keyboard-protocol.c" "${pc_flags[@]}"
}

qual_wlinject_start() {
    local display=$1
    qual_wlinject_build || {
        qual_fail "Wayland key injector build failed"
        return 1
    }
    local fifo=$QUAL_RUN/wlinject.fifo
    rm -f "$fifo"
    mkfifo "$fifo" || return 1
    exec {QUAL_KEY_FD}<>"$fifo"
    WAYLAND_DISPLAY=$display "$QUAL_RUN/_wlinject" <"$fifo" \
        >"$QUAL_RUN/wlinject.log" 2>&1 &
    QUAL_KEY_PID=$!
    local i
    for i in $(seq 1 60); do
        if ! kill -0 "$QUAL_KEY_PID" 2>/dev/null; then
            qual_fail "Wayland key injector exited before ready"
            return 1
        fi
        if grep -Fq ready "$QUAL_RUN/wlinject.log" 2>/dev/null; then
            return 0
        fi
        sleep 0.05
    done
    qual_fail "Wayland key injector did not become ready"
    return 1
}

qual_wlinject_stop() {
    if [[ -n ${QUAL_KEY_PID:-} ]]; then
        kill -TERM "$QUAL_KEY_PID" 2>/dev/null || true
        wait "$QUAL_KEY_PID" 2>/dev/null || true
    fi
    QUAL_KEY_PID=
    if [[ -n ${QUAL_KEY_FD:-} ]]; then
        eval "exec ${QUAL_KEY_FD}>&-" 2>/dev/null || true
    fi
    QUAL_KEY_FD=
}

qual_vk_send() {
    [[ -n ${QUAL_KEY_FD:-} ]] || return 1
    printf '%s\n' "$1" >&"$QUAL_KEY_FD"
}

qual_vk_code() {
    case ${1,,} in
    space) echo 57 ;;
    backspace) echo 14 ;;
    tab) echo 15 ;;
    return | enter) echo 28 ;;
    escape | esc) echo 1 ;;
    comma) echo 51 ;;
    period) echo 52 ;;
    minus) echo 12 ;;
    0) echo 11 ;; 1) echo 2 ;; 2) echo 3 ;; 3) echo 4 ;; 4) echo 5 ;;
    5) echo 6 ;; 6) echo 7 ;; 7) echo 8 ;; 8) echo 9 ;; 9) echo 10 ;;
    a) echo 30 ;; b) echo 48 ;; c) echo 46 ;; d) echo 32 ;; e) echo 18 ;;
    f) echo 33 ;; g) echo 34 ;; h) echo 35 ;; i) echo 23 ;; j) echo 36 ;;
    k) echo 37 ;; l) echo 38 ;; m) echo 50 ;; n) echo 49 ;; o) echo 24 ;;
    p) echo 25 ;; q) echo 16 ;; r) echo 19 ;; s) echo 31 ;; t) echo 20 ;;
    u) echo 22 ;; v) echo 47 ;; w) echo 17 ;; x) echo 45 ;; y) echo 21 ;;
    z) echo 44 ;;
    *) return 1 ;;
    esac
}

qual_vk_mod_mask() {
    case $1 in
    shift) echo 1 ;;
    ctrl | control) echo 4 ;;
    alt) echo 8 ;;
    super | logo) echo 64 ;;
    *) return 1 ;;
    esac
}

qual_vk_mod_key() {
    case $1 in
    shift) echo 42 ;;
    ctrl | control) echo 29 ;;
    alt) echo 56 ;;
    super | logo) echo 125 ;;
    *) return 1 ;;
    esac
}

qual_vk_tap_code() {
    qual_vk_send "key $1 1"
    sleep 0.04
    qual_vk_send "key $1 0"
    sleep 0.04
}

qual_vk_key_spec() {
    local spec=$1
    local k=$spec
    local part code mask=0
    local -a mods=()
    while [[ $k == *+* ]]; do
        part=${k%%+*}
        k=${k#*+}
        mods+=("$part")
        mask=$((mask | $(qual_vk_mod_mask "$part"))) || return 1
    done
    code=$(qual_vk_code "$k") || return 1
    local i modkey
    local -a modkeys=()
    for i in "${!mods[@]}"; do
        modkey=$(qual_vk_mod_key "${mods[$i]}") || return 1
        modkeys+=("$modkey")
        qual_vk_send "key $modkey 1"
    done
    if ((${#mods[@]})); then
        qual_vk_send "mods $mask"
        sleep 0.04
    fi
    qual_vk_tap_code "$code"
    if ((${#mods[@]})); then
        qual_vk_send "mods 0"
        for ((i = ${#modkeys[@]} - 1; i >= 0; i--)); do
            qual_vk_send "key ${modkeys[$i]} 0"
        done
    fi
}

qual_vk_type() {
    local text=$1 i ch code
    for ((i = 0; i < ${#text}; i++)); do
        ch=${text:i:1}
        if [[ $ch == ' ' ]]; then
            code=57
        elif [[ $ch =~ [A-Z] ]]; then
            code=$(qual_vk_code "${ch,,}") || return 1
            qual_vk_send "key 42 1"
            qual_vk_send "mods 1"
            qual_vk_tap_code "$code"
            qual_vk_send "mods 0"
            qual_vk_send "key 42 0"
            continue
        else
            code=$(qual_vk_code "$ch") || return 1
        fi
        qual_vk_tap_code "$code"
    done
}

qual_backend_start() {
    QUAL_BACKEND=${1:-$QUAL_BACKEND}
    if [[ -n ${QUAL_SHORT_RUNTIME:-} && $QUAL_BACKEND != xvfb ]]; then
        export XDG_RUNTIME_DIR=$QUAL_SHORT_RUNTIME/backend
        mkdir -p "$XDG_RUNTIME_DIR"
        chmod 700 "$XDG_RUNTIME_DIR"
    elif [[ $QUAL_BACKEND != xvfb && ( -z ${XDG_RUNTIME_DIR:-} || ! -d $XDG_RUNTIME_DIR ) ]]; then
        export XDG_RUNTIME_DIR=$QUAL_RUN/_backend-runtime
        rm -rf -- "$XDG_RUNTIME_DIR"
        mkdir -p "$XDG_RUNTIME_DIR"
        chmod 700 "$XDG_RUNTIME_DIR"
    fi
    QUAL_BACKEND_RUNTIME=${XDG_RUNTIME_DIR:-}
    case $QUAL_BACKEND in
    xvfb)
        unset WAYLAND_DISPLAY
        # QUAL_XVFB_NO_GLX=1 drops the GLX extension: with a broken Vulkan env
        # GPUI would otherwise fall back to Mesa GL on Xvfb and render anyway.
        local -a xvfb_args=(-screen 0 1280x800x24 -nolisten tcp)
        if [[ ${QUAL_XVFB_NO_GLX:-0} = 1 ]]; then
            xvfb_args+=(-extension GLX)
        fi
        Xvfb :99 "${xvfb_args[@]}" >/dev/null 2>&1 &
        QUAL_BACKEND_PID=$!
        export DISPLAY=:99
        sleep 0.5
        ;;
    xwayland)
        # Isolated satellite on a headless sway: rootless Xwayland has no
        # root-window pixels, so frames come from the outer compositor. With
        # the GPU node present, sway renders with GLES so Xwayland GLAMOR uses
        # the container's hardware render node rather than host compositor
        # dmabuf feedback.
        [[ ${QUAL_WITH_GPU:-0} = 1 ]] && QUAL_SWAY_RENDERER=gles2
        qual_start_headless_sway
        export QUAL_CAPTURE_WAYLAND_DISPLAY=$WAYLAND_DISPLAY
        QUAL_BACKEND_EXTRA_PID=$QUAL_BACKEND_PID
        xwayland-satellite :99 >/dev/null 2>&1 &
        QUAL_BACKEND_PID=$!
        export DISPLAY=:99
        unset WAYLAND_DISPLAY SWAYSOCK
        local i=0
        while ((i < 50)); do
            [[ -S /tmp/.X11-unix/X99 ]] && break
            sleep 0.1
            i=$((i + 1))
        done
        ;;
    niri)
        if [[ ${QUAL_WITH_GPU:-0} = 1 && -e /run/wayland-0 &&
            (${QUAL_USE_VK:-0} != 1 || -n ${QUAL_VK_FIFO:-}) ]]; then
            ln -sf /run/wayland-0 "$XDG_RUNTIME_DIR/wayland-0"
            export WAYLAND_DISPLAY=wayland-0
            export NIRI_SOCKET=${NIRI_SOCKET:-/run/user/1000/niri.wayland-0.sock}
            unset DISPLAY
            if [[ -n ${QUAL_VK_FIFO:-} ]]; then
                qual_wlinject_start "$WAYLAND_DISPLAY" ||
                    qual_fail "niri key injector failed to start"
            fi
            return 0
        fi
        # Nested niri on a headless sway keeps compositor actions reliable even
        # when the host session is locked; it uses the same pipes/protocols.
        export QUAL_NIRI_NESTED=1
        qual_start_headless_sway
        QUAL_BACKEND_EXTRA_PID=$QUAL_BACKEND_PID
        local outer_display=$WAYLAND_DISPLAY
        niri >/dev/null 2>&1 &
        QUAL_BACKEND_PID=$!
        local i=0 wsock=""
        while ((i < 50)); do
            wsock=$(qual_newest_socket "$XDG_RUNTIME_DIR" 'wayland-*' "$outer_display")
            [[ -n $wsock ]] && break
            sleep 0.1
            i=$((i + 1))
        done
        [[ -n $wsock ]] || {
            qual_fail "niri backend never created a Wayland socket"
            return 1
        }
        WAYLAND_DISPLAY=$(basename "$wsock")
        export WAYLAND_DISPLAY
        i=0
        NIRI_SOCKET=""
        while ((i < 50)); do
            NIRI_SOCKET=$(ls -t "$XDG_RUNTIME_DIR"/niri.wayland-*.sock 2>/dev/null | head -n1)
            [[ -n $NIRI_SOCKET ]] && break
            sleep 0.1
            i=$((i + 1))
        done
        [[ -n $NIRI_SOCKET ]] && export NIRI_SOCKET
        [[ -n $NIRI_SOCKET ]] || {
            qual_fail "niri backend never created an IPC socket"
            return 1
        }
        unset DISPLAY
        if [[ ${QUAL_USE_VK:-0} = 1 ]]; then
            qual_wlinject_start "$outer_display" ||
                qual_fail "niri key injector failed to start"
        fi
        ;;
    sway)
        qual_start_headless_sway
        if [[ ${QUAL_USE_VK:-0} = 1 ]]; then
            qual_wlinject_start "$WAYLAND_DISPLAY" ||
                qual_fail "sway key injector failed to start"
        fi
        ;;
    *)
        qual_fail "unknown backend: $QUAL_BACKEND"
        return 1
        ;;
    esac
}

qual_backend_stop() {
    qual_wlinject_stop
    [[ -z ${QUAL_BACKEND_PID:-} ]] || {
        kill -TERM "$QUAL_BACKEND_PID" 2>/dev/null || true
        wait "$QUAL_BACKEND_PID" 2>/dev/null || true
    }
    [[ -z ${QUAL_BACKEND_EXTRA_PID:-} ]] || {
        kill -TERM "$QUAL_BACKEND_EXTRA_PID" 2>/dev/null || true
        wait "$QUAL_BACKEND_EXTRA_PID" 2>/dev/null || true
    }
    QUAL_BACKEND_PID=
    QUAL_BACKEND_EXTRA_PID=
    QUAL_BACKEND_RUNTIME=
}

qual_backend_is_x11() {
    [[ $QUAL_BACKEND = xvfb || $QUAL_BACKEND = xwayland ]]
}

# --- window helpers, per backend -----------------------------------------------

qual_window_ids() {
    if qual_backend_is_x11; then
        xdotool search --onlyvisible --class "$QUAL_APP_ID" 2>/dev/null ||
            xdotool search --onlyvisible --name "$QUAL_APP_TITLE" 2>/dev/null ||
            true
    else
        python3 - "$QUAL_BACKEND" <<'PY'
import json, subprocess, sys
backend = sys.argv[1]
app_id = "com.github.v2ray-rs.dev"
if backend == "sway":
    raw = subprocess.check_output(["swaymsg", "-t", "get_tree", "--raw"])
    tree = json.loads(raw or "{}")
    found = []
    def walk(node):
        if node.get("app_id") == app_id and node.get("visible", True):
            found.append(node["id"])
        for child in node.get("nodes", []) + node.get("floating_nodes", []):
            walk(child)
    walk(tree)
    print("\n".join(str(i) for i in found))
else:
    raw = subprocess.check_output(["niri", "msg", "--json", "windows"])
    wins = [w for w in json.loads(raw or "[]") if w.get("app_id") == app_id]
    for wid in [w["id"] for w in wins if w.get("is_hidden")]:
        # niri reports a window as hidden while it is outside the active
        # workspace view; bring it into view before the next visibility poll.
        subprocess.run(["niri", "msg", "action", "focus-window", "--id", str(wid)],
                       check=False, timeout=3)
    print("\n".join(str(w["id"]) for w in wins if not w.get("is_hidden")))
PY
    fi
}

qual_window_count() {
    qual_window_ids | grep -c . || true
}

# qual_wait_window <seconds>: 0 when a visible, nonblank window exists.
qual_wait_window() {
    local limit=${1:-$QUAL_WINDOW_WAIT} waited=0
    while ((waited < limit)); do
        if [[ $(qual_window_count) -ge 1 ]]; then
            local frame
            frame=$QUAL_OUT/frames/probe.png
            if qual_capture_frame probe && qual_frame_nonblank "$frame"; then
                return 0
            fi
        fi
        sleep 0.5
        waited=$((waited + 1))
    done
    return 1
}

# qual_close_window: deliver the close request a window manager sends. On X11
# that is a WM_DELETE_WINDOW client message; `xdotool windowclose` instead
# destroys the window behind the client's back, which no real WM does.
qual_close_window() {
    if qual_backend_is_x11; then
        local wid
        wid=$(qual_window_ids | head -n1)
        [[ -n $wid ]] || return 0
        python3 - "$wid" <<'PY'
import sys

from Xlib import X, display, protocol

wid = int(sys.argv[1])
dpm = display.Display()
message = protocol.event.ClientMessage(
    window=wid,
    client_type=dpm.intern_atom("WM_PROTOCOLS"),
    data=(32, [dpm.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]),
)
dpm.send_event(wid, message, event_mask=X.NoEventMask, propagate=False)
dpm.flush()
dpm.close()
PY
    elif [[ $QUAL_BACKEND = sway ]]; then
        swaymsg "[app_id=\"$QUAL_APP_ID\"] kill" >/dev/null
    else
        local wid
        wid=$(qual_window_ids | head -n1)
        [[ -n $wid ]] || return 0
        niri msg action close-window --id "$wid"
    fi
}

qual_focus_window() {
    if qual_backend_is_x11; then
        local wid
        wid=$(qual_window_ids | head -n1)
        [[ -n $wid ]] && xdotool windowfocus --sync "$wid"
    elif [[ $QUAL_BACKEND = sway ]]; then
        swaymsg "[app_id=\"$QUAL_APP_ID\"] focus" >/dev/null
    else
        local wid
        wid=$(qual_window_ids | head -n1)
        [[ -n $wid ]] && niri msg action focus-window --id "$wid"
    fi
}

# qual_compare_ae <a> <b>: differing pixel count as an integer, accepting the
# scientific notation ImageMagick prints for large counts.
qual_compare_ae() {
    local out
    out=$(compare -metric AE "$1" "$2" null: 2>&1 >/dev/null || true)
    out=${out%% *}
    [[ $out =~ ^[0-9]+(\.[0-9]+)?([eE][+-]?[0-9]+)?$ ]] || return 1
    awk -v v="$out" 'BEGIN { printf "%.0f\n", v }'
}

# qual_capture_frame <name>: shot into $QUAL_OUT/frames/<name>.png. On host
# niri capture the app window itself: a full-output grim shot includes the
# user's other windows, so unrelated desktop changes disturb frame deltas.
qual_capture_frame() {
    local name=$1
    local path=$QUAL_OUT/frames/$name.png
    rm -f -- "$path" || return 1
    # The compositor screenshot path only applies to the host niri socket;
    # a nested niri rung (QUAL_USE_VK) is captured with grim like sway.
    if [[ $QUAL_BACKEND = niri && ${QUAL_WITH_GPU:-0} = 1 &&
        ${NIRI_SOCKET:-} = /run/user/1000/* && -e /run/wayland-0 && -n ${HOST_WORK:-} ]]; then
        local wid host_path try=0
        wid=$(qual_window_ids | head -n1)
        [[ -n $wid ]] || return 1
        host_path=$HOST_WORK${path#/work}
        if [[ $host_path != "$path" ]]; then
            rm -f -- "$host_path" || return 1
        fi
        niri msg action screenshot-window --id "$wid" --write-to-disk true \
            --show-pointer false --path "$host_path" >/dev/null 2>&1 || return 1
        while ((try < 50)); do
            if [[ -s $path ]] &&
                identify -quiet -format '%w' "$path" >/dev/null 2>&1; then
                return 0
            fi
            sleep 0.1
            try=$((try + 1))
        done
        return 1
    fi
    if [[ $QUAL_BACKEND = xwayland && -n ${QUAL_CAPTURE_WAYLAND_DISPLAY:-} ]]; then
        WAYLAND_DISPLAY=$QUAL_CAPTURE_WAYLAND_DISPLAY grim "$path" || return 1
    elif qual_backend_is_x11; then
        import -window root -silent "$path" || return 1
    else
        grim "$path" || return 1
    fi
    [[ -s $path ]]
}

# 0 when the frame carries real content (more than a flat fill).
qual_frame_nonblank() {
    local path=$1
    [[ -s $path ]] || return 1
    local colors
    colors=$(identify -quiet -format '%k' "$path" 2>/dev/null || echo 0)
    ((colors > 4))
}

# --- restore-path helpers ------------------------------------------------------

# SNI Activate: the click on the tray icon itself.
qual_tray_activate() {
    local sni
    sni=$(qual_sni_name)
    [[ -n $sni ]] || {
        qual_fail "no StatusNotifierItem bus name for pid $QUAL_APP_PID"
        return 1
    }
    gdbus call --session --dest "$sni" --object-path /StatusNotifierItem \
        --method org.kde.StatusNotifierItem.Activate 0 0 >/dev/null
}

# D-Bus application activation (org.freedesktop.Application on the app id).
qual_dbus_activate() {
    gdbus call --session --dest "$QUAL_APP_ID" \
        --object-path /com/github/v2ray_rs/dev \
        --method org.freedesktop.Application.Activate "{}" >/dev/null
}

# Menu Event("clicked") on "Open Main Window"; the item id comes from the layout.
qual_menu_open() {
    local sni
    sni=$(qual_sni_name)
    [[ -n $sni ]] || {
        qual_fail "no StatusNotifierItem bus name for pid $QUAL_APP_PID"
        return 1
    }
    python3 - "$sni" <<'PY'
import sys
import dbus

sni = sys.argv[1]
bus = dbus.SessionBus()
menu = bus.get_object(sni, "/MenuBar")
root = menu.GetLayout(0, -1, ["label", "enabled"], dbus_interface="com.canonical.dbusmenu")

def find(nodes, label):
    for node in nodes:
        item = node
        if isinstance(item, dbus.types.Struct):
            item = tuple(item)
        iid, props, children = item[0], item[1], item[2]
        if str(props.get("label", "")) == label:
            return int(iid)
        hit = find(children, label)
        if hit is not None:
            return hit
    return None

mid = find(root[1][2], "Open Main Window")
if mid is None:
    sys.exit("Open Main Window item not found in menu layout")
menu.Event(mid, "clicked", "", dbus.UInt32(0), dbus_interface="com.canonical.dbusmenu")
PY
}
