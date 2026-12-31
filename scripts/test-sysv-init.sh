#!/usr/bin/env bash
set -euo pipefail

DAEMON=target/debug/v2ray-rsd
CTL=target/debug/v2ray-rsctl
INIT=pkg/services/sysv/v2ray-rsd

usage() {
    echo "usage: $0 [--daemon PATH] [--ctl PATH] [--script PATH]" >&2
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --daemon)
            if [ "$#" -lt 2 ]; then
                usage
                exit 2
            fi
            DAEMON=$2
            shift 2
            ;;
        --ctl)
            if [ "$#" -lt 2 ]; then
                usage
                exit 2
            fi
            CTL=$2
            shift 2
            ;;
        --script)
            if [ "$#" -lt 2 ]; then
                usage
                exit 2
            fi
            INIT=$2
            shift 2
            ;;
        *)
            usage
            exit 2
            ;;
    esac
done

if [ "${V2RAY_RS_SYSV_SMOKE:-0}" != 1 ]; then
    echo "SKIP: set V2RAY_RS_SYSV_SMOKE=1 to run this test in a disposable container"
    exit 77
fi

in_disposable_container() {
    [ -e /.dockerenv ] && return 0
    [ -e /run/.containerenv ] && return 0
    [ -n "${container:-}" ] && return 0
    if command -v systemd-detect-virt >/dev/null 2>&1; then
        systemd-detect-virt --quiet --container && return 0
    fi
    return 1
}
if ! in_disposable_container; then
    echo "SKIP: test-sysv-init requires a disposable container"
    exit 77
fi
if [ "$(id -u)" -eq 0 ]; then
    echo "SKIP: test-sysv-init requires an unprivileged user"
    exit 77
fi

SSD=
if command -v start-stop-daemon >/dev/null 2>&1; then
    SSD=$(command -v start-stop-daemon)
elif [ -x /sbin/start-stop-daemon ]; then
    SSD=/sbin/start-stop-daemon
elif [ -x /usr/sbin/start-stop-daemon ]; then
    SSD=/usr/sbin/start-stop-daemon
fi
if [ -z "$SSD" ]; then
    echo "SKIP: start-stop-daemon not found"
    exit 77
fi

for path in "$DAEMON" "$CTL" "$INIT"; do
    if [ ! -f "$path" ]; then
        echo "missing required file: $path" >&2
        exit 1
    fi
    if [ ! -x "$path" ]; then
        echo "required file is not executable: $path" >&2
        exit 1
    fi
done

DAEMON=$(readlink -f "$DAEMON")
CTL=$(readlink -f "$CTL")
INIT=$(readlink -f "$INIT")
DAEMON_REAL=$DAEMON

safe_private_dir() {
    local dir="$1" mode
    [ -n "$dir" ] || return 1
    [ -d "$dir" ] || return 1
    [ ! -L "$dir" ] || return 1
    [ -O "$dir" ] || return 1
    [ -w "$dir" ] || return 1
    [ -x "$dir" ] || return 1
    mode=$(stat -c %a "$dir") || return 1
    [ $((8#$mode & 8#022)) -eq 0 ]
}

runtime_dir=${XDG_RUNTIME_DIR:-}
tmp_dir=${TMPDIR:-}
BASE=
if safe_private_dir "$runtime_dir"; then
    BASE=$runtime_dir
elif safe_private_dir "$tmp_dir"; then
    BASE=$tmp_dir
else
    BASE=/tmp
fi
case "$BASE" in
    *[[:space:]]*) BASE=/tmp ;;
esac

T=
INIT_SOCKET=
PIDFILE=
CLEANED=0
ARMED=0
RUN_DIR_OK=0

cleanup() {
    local pids pid n
    if [ "$CLEANED" -eq 1 ]; then
        return 0
    fi
    CLEANED=1
    if [ -n "$T" ] && [ -d "$T" ]; then
        if [ "$ARMED" -eq 1 ]; then
            if [ -n "$INIT" ] && [ -x "$INIT" ]; then
                "$INIT" stop >/dev/null 2>&1 || true
            fi
            if [ -n "$DAEMON_REAL" ] && [ -n "$PIDFILE" ]; then
                pids=$(daemon_pids)
                if [ -n "$pids" ]; then
                    while IFS= read -r pid; do
                        [ -n "$pid" ] || continue
                        kill -TERM "$pid" 2>/dev/null || true
                    done <<< "$pids"
                    n=0
                    while [ "$n" -lt 20 ]; do
                        pids=$(daemon_pids)
                        [ -n "$pids" ] || break
                        sleep 0.1
                        n=$((n + 1))
                    done
                    if [ -n "$pids" ]; then
                        while IFS= read -r pid; do
                            [ -n "$pid" ] || continue
                            kill -KILL "$pid" 2>/dev/null || true
                        done <<< "$pids"
                    fi
                fi
            fi
            if [ "$RUN_DIR_OK" -eq 1 ]; then
                rm -f -- "$INIT_SOCKET"
            fi
        fi
        rm -rf "$T"
    fi
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

fail() {
    echo "FAIL: $*" >&2
    exit 1
}

show_last_output() {
    echo "--- stdout ---" >&2
    cat "$T/test.out" >&2 || true
    echo "--- stderr ---" >&2
    cat "$T/test.err" >&2 || true
}

expect_status() {
    local expected="$1" got
    shift
    set +e
    "$@" >"$T/test.out" 2>"$T/test.err"
    got=$?
    set -e
    if [ "$got" -ne "$expected" ]; then
        {
            printf 'FAIL: expected exit %s, got %s: ' "$expected" "$got"
            printf '%q ' "$@"
            printf '\n'
        } >&2
        show_last_output
        exit 1
    fi
}

expect_nonzero() {
    local got
    set +e
    "$@" >"$T/test.out" 2>"$T/test.err"
    got=$?
    set -e
    if [ "$got" -eq 0 ]; then
        {
            printf 'FAIL: expected non-zero exit: '
            printf '%q ' "$@"
            printf '\n'
        } >&2
        show_last_output
        exit 1
    fi
}

read_pid() {
    local pid
    [ -r "$PIDFILE" ] || return 1
    IFS= read -r pid < "$PIDFILE" || return 1
    case "$pid" in
        '' | *[!0-9]*) return 1 ;;
    esac
    [ "$pid" -gt 1 ] || return 1
    printf '%s\n' "$pid"
}

assert_pidfile_running() {
    local pid exe
    [ -f "$PIDFILE" ] || fail "pid file missing: $PIDFILE"
    pid=$(read_pid) || fail "invalid pid file: $PIDFILE"
    kill -0 "$pid" 2>/dev/null || fail "pid $pid from $PIDFILE is not alive"
    exe=$(readlink "/proc/$pid/exe" 2>/dev/null) || fail "cannot inspect executable for pid $pid"
    exe=${exe% (deleted)}
    [ "$exe" = "$DAEMON_REAL" ] || fail "pid $pid executable $exe does not match $DAEMON_REAL"
    printf '%s\n' "$pid"
}

daemon_pids() {
    local proc pid exe cmdline
    for proc in /proc/[0-9]*; do
        [ -r "$proc/exe" ] || continue
        exe=$(readlink "$proc/exe" 2>/dev/null) || continue
        exe=${exe% (deleted)}
        [ "$exe" = "$DAEMON_REAL" ] || continue
        cmdline=$(tr '\0' '\n' < "$proc/cmdline" 2>/dev/null) || continue
        if grep -Fqx -- "$PIDFILE" <<< "$cmdline"; then
            pid=${proc#/proc/}
            printf '%s\n' "$pid"
        fi
    done
}

assert_cmdline_has_system() {
    local pid="$1" args
    args=$(tr '\0' '\n' < "/proc/$pid/cmdline" 2>/dev/null) || fail "cannot read cmdline for pid $pid"
    grep -Fqx -- '--system' <<< "$args" ||
        fail "daemon $pid cmdline does not carry --system"
    grep -Fqx -- "$PIDFILE" <<< "$args" ||
        fail "daemon $pid cmdline does not carry --pid-file $PIDFILE"
}

assert_no_daemon() {
    local pids
    pids=$(daemon_pids)
    if [ -n "$pids" ]; then
        fail "live daemon left for $INIT_SOCKET (pids: $pids)"
    fi
}

wait_for_pid_exit() {
    local pid="$1" n=0 exe
    while [ "$n" -lt 100 ]; do
        if ! kill -0 "$pid" 2>/dev/null; then
            return 0
        fi
        exe=$(readlink "/proc/$pid/exe" 2>/dev/null || true)
        exe=${exe% (deleted)}
        if [ "$exe" != "$DAEMON_REAL" ]; then
            return 0
        fi
        sleep 0.1
        n=$((n + 1))
    done
    return 1
}

unset V2RAY_RS_PROFILE V2RAY_RS_DEV

if [ -z "${V2RAY_RS_PEER_GROUP:-}" ] && getent group v2ray-rs >/dev/null 2>&1; then
    if ! id -Gn | tr ' ' '\n' | grep -Fxq v2ray-rs; then
        fail "group 'v2ray-rs' exists; add smoke user '$(id -un)' to group 'v2ray-rs' or set V2RAY_RS_PEER_GROUP"
    fi
fi

RUN_DIR=/run/v2ray-rs
INIT_SOCKET=$RUN_DIR/v2ray-rsd.sock
if [ ! -d "$RUN_DIR" ] || [ -L "$RUN_DIR" ]; then
    fail "expected pre-provisioned real directory: $RUN_DIR"
fi
RUN_DIR_OWNER=$(stat -c %u "$RUN_DIR") || fail "cannot inspect owner of $RUN_DIR"
if [ "$RUN_DIR_OWNER" -ne "$(id -u)" ]; then
    fail "refusing $RUN_DIR owned by uid $RUN_DIR_OWNER; expected uid $(id -u)"
fi
RUN_DIR_MODE=$(stat -c %a "$RUN_DIR") || fail "cannot inspect mode of $RUN_DIR"
if [ $((8#$RUN_DIR_MODE & 8#022)) -ne 0 ]; then
    fail "refusing group/world-writable $RUN_DIR (mode $RUN_DIR_MODE)"
fi
shopt -s nullglob dotglob
RUN_DIR_ENTRIES=("$RUN_DIR"/*)
shopt -u nullglob dotglob
if [ "${#RUN_DIR_ENTRIES[@]}" -ne 0 ]; then
    fail "refusing nonempty $RUN_DIR"
fi
RUN_DIR_OK=1

T=$(mktemp -d "$BASE/v2ray-rs-sysv.XXXXXX")
chmod 0700 "$T"
for dir in etc data cache state run; do
    mkdir -m 0700 "$T/$dir"
done
mkdir -m 0700 "$T/run/private"
PIDFILE="$T/run/private/v2ray-rsd.pid"

export V2RAY_RS_BIN="$DAEMON"
export V2RAY_RS_CTL="$CTL"
export V2RAY_RS_RUN_DIR="$T/run/private"
export V2RAY_RS_SOCKET="$INIT_SOCKET"
export V2RAY_RS_CHUID=
BASE_ARGS="--config-dir $T/etc --data-dir $T/data --cache-dir $T/cache --state-dir $T/state --runtime-dir $T/run/private"
export V2RAY_RS_ARGS="$BASE_ARGS"
export V2RAY_RS_CONFIG_DIR="$T/etc"
export V2RAY_RS_DATA_DIR="$T/data"
export V2RAY_RS_CACHE_DIR="$T/cache"
export V2RAY_RS_RUNTIME_DIR="$T/run/private"
export V2RAY_RS_STATE_DIR="$T/state"
ARMED=1

echo "== status before start =="
expect_status 3 "$INIT" status

echo "== start =="
expect_status 0 "$INIT" start
start_pid=$(assert_pidfile_running)
assert_cmdline_has_system "$start_pid"
expect_status 0 "$CTL" --socket "$INIT_SOCKET" status

echo "== status while running =="
expect_status 0 "$INIT" status

echo "== second start =="
expect_status 0 "$INIT" start
second_pid=$(assert_pidfile_running)
[ "$second_pid" = "$start_pid" ] || fail "second start changed pid $start_pid -> $second_pid"
expect_status 0 "$CTL" --socket "$INIT_SOCKET" status

echo "== failed repeated start with live pid =="
expect_nonzero env V2RAY_RS_CTL=/bin/false "$INIT" start
probe_pid=$(assert_pidfile_running)
[ "$probe_pid" = "$start_pid" ] || fail "failed repeated start changed pid $start_pid -> $probe_pid"
expect_status 0 "$CTL" --socket "$INIT_SOCKET" status

echo "== restart =="
expect_status 0 "$INIT" restart
restart_pid=$(assert_pidfile_running)
[ "$restart_pid" != "$start_pid" ] || fail "restart kept pid $start_pid"
assert_cmdline_has_system "$restart_pid"
expect_status 0 "$CTL" --socket "$INIT_SOCKET" status

echo "== stop =="
expect_status 0 "$INIT" stop
[ ! -e "$PIDFILE" ] || fail "pid file still exists after stop"
expect_status 3 "$INIT" status

echo "== stale pid file =="
printf '%s\n' "$$" > "$PIDFILE"
expect_nonzero "$INIT" status
expect_status 0 "$INIT" stop
kill -0 "$$" 2>/dev/null || fail "test shell was terminated by stale pid stop"
[ ! -e "$PIDFILE" ] || fail "stale pid file still exists after stop"

echo "== stale pid file before start =="
printf '%s\n' "$$" > "$PIDFILE"
expect_status 0 "$INIT" start
stale_start_pid=$(assert_pidfile_running)
[ "$stale_start_pid" != "$$" ] || fail "start kept stale pid $$"
expect_status 0 "$INIT" stop
[ ! -e "$PIDFILE" ] || fail "pid file still exists after stale pid start stop"

echo "== unsupported nondefault socket =="
expect_nonzero env V2RAY_RS_SOCKET="$T/run/other.sock" "$INIT" start
assert_no_daemon
[ ! -e "$PIDFILE" ] || fail "pid file created for unsupported socket"

echo "== conflicting socket argument =="
expect_nonzero env V2RAY_RS_ARGS="$BASE_ARGS --socket $T/run/other.sock" "$INIT" start
assert_no_daemon
[ ! -e "$PIDFILE" ] || fail "pid file created for conflicting socket argument"
expect_nonzero env V2RAY_RS_ARGS="$BASE_ARGS --socket=$T/run/other.sock" "$INIT" start
assert_no_daemon
[ ! -e "$PIDFILE" ] || fail "pid file created for conflicting socket option"

echo "== start timeout cleanup =="
expect_nonzero env V2RAY_RS_CTL=/bin/false V2RAY_RS_START_TIMEOUT=1 "$INIT" start
assert_no_daemon
[ ! -e "$PIDFILE" ] || fail "pid file left after start timeout"

echo "== stale socket handshake for repeated start =="
expect_status 0 "$INIT" start
stale_pid=$(assert_pidfile_running)
kill -KILL "$stale_pid"
if ! wait_for_pid_exit "$stale_pid"; then
    fail "daemon $stale_pid did not exit after SIGKILL"
fi
[ -S "$INIT_SOCKET" ] || fail "expected stale socket at $INIT_SOCKET after SIGKILL"
expect_status 0 "$INIT" start
stale_restart_pid=$(assert_pidfile_running)
[ "$stale_restart_pid" != "$stale_pid" ] || fail "stale socket start reused pid $stale_pid"
expect_status 0 "$CTL" --socket "$INIT_SOCKET" status
expect_status 0 "$INIT" stop
[ ! -e "$PIDFILE" ] || fail "pid file still exists after stale socket stop"

echo "== plain file at socket path =="
rm -f "$INIT_SOCKET"
: > "$INIT_SOCKET"
expect_nonzero "$INIT" start
assert_no_daemon

echo "OK: test-sysv-init"
