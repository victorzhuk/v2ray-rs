#!/usr/bin/env bash
set -euo pipefail

usage() {
    cat <<'EOF'
usage: scripts/test-services.sh [--root DIR]

Tier A validates the service assets in pkg/services (or ROOT/share/v2ray-rs/services,
falling back to ROOT/pkg/services).

Tier B runs the systemd service smoke only when V2RAY_RS_SERVICE_SMOKE=1, euid is 0,
and /run/systemd/system exists.
EOF
}

fail() {
    printf 'FAIL: %s\n' "$*" >&2
    exit 1
}

pass() {
    printf 'ok: %s\n' "$*"
}

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
root=$repo
root_explicit=0

while (($# > 0)); do
    case "$1" in
        --root)
            (($# >= 2)) || { usage >&2; exit 2; }
            root=$2
            root_explicit=1
            shift 2
            ;;
        --root=*)
            root=${1#--root=}
            [[ -n $root ]] || { usage >&2; exit 2; }
            root_explicit=1
            shift
            ;;
        -h | --help)
            usage
            exit 0
            ;;
        *)
            printf 'unknown argument: %s\n' "$1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

if ((root_explicit)); then
    [[ -d $root ]] || fail "root directory does not exist: $root"
    root=$(cd "$root" && pwd)
    if [[ -d "$root/share/v2ray-rs/services" ]]; then
        assets=$root/share/v2ray-rs/services
    elif [[ -d "$root/pkg/services" ]]; then
        assets=$root/pkg/services
    else
        fail "missing service assets under $root/share/v2ray-rs/services or $root/pkg/services"
    fi
else
    assets=$repo/pkg/services
fi

system_unit=$assets/systemd/v2ray-rsd.service
user_unit=$assets/systemd/v2ray-rsd.user.service
sysusers_file=$assets/sysusers/v2ray-rs.conf
tmpfiles_file=$assets/tmpfiles/v2ray-rs.conf
sysv_script=$assets/sysv/v2ray-rsd

for asset in "$system_unit" "$user_unit" "$sysusers_file" "$tmpfiles_file" "$sysv_script"; do
    [[ -f $asset ]] || fail "missing service asset: $asset"
done

verify_tmp=
tierb_active=0
dropin_dir=/run/systemd/system/v2ray-rsd.service.d
dropin_90=$dropin_dir/90-smoke-probe.conf
dropin_91=$dropin_dir/91-smoke-nnp.conf
dropin_dir_created=0
probe_out=/run/v2ray-rs/private/probe.out
probe_owned=0
installed_files=()
dropin_files=()
created_users=()
created_groups=()

cleanup() {
    local i
    local path
    local stopped=0
    set +e
    trap - EXIT INT TERM

    if ((tierb_active)); then
        if systemctl stop v2ray-rsd.service >/dev/null 2>&1 &&
            ! systemctl is-active --quiet v2ray-rsd.service >/dev/null 2>&1; then
            stopped=1
        fi
    fi

    if ((${#dropin_files[@]} > 0)); then
        rm -f -- "${dropin_files[@]}"
    fi
    if ((dropin_dir_created)); then
        rmdir "$dropin_dir" >/dev/null 2>&1
    fi

    if ((${#installed_files[@]} > 0)); then
        rm -f -- "${installed_files[@]}"
    fi

    if ((tierb_active)); then
        systemctl daemon-reload >/dev/null 2>&1
        systemctl reset-failed v2ray-rsd.service >/dev/null 2>&1
    fi

    if ((probe_owned)); then
        rm -f -- "$probe_out"
    fi

    if ((stopped)); then
        for path in \
            /var/lib/v2ray-rs/data \
            /var/lib/v2ray-rs/state \
            /run/v2ray-rs/private \
            /etc/v2ray-rs \
            /var/cache/v2ray-rs \
            /run/v2ray-rs \
            /var/lib/v2ray-rs; do
            rmdir "$path" >/dev/null 2>&1
        done
    fi

    for ((i=${#created_users[@]} - 1; i >= 0; i--)); do
        userdel "${created_users[i]}" >/dev/null 2>&1
    done
    for ((i=${#created_groups[@]} - 1; i >= 0; i--)); do
        groupdel "${created_groups[i]}" >/dev/null 2>&1
    done

    if [[ -n $verify_tmp ]]; then
        rm -f -- "$verify_tmp/system/v2ray-rsd.service" "$verify_tmp/user/v2ray-rsd.service"
        rmdir "$verify_tmp/system" "$verify_tmp/user" "$verify_tmp" >/dev/null 2>&1
    fi
}

trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

require_lines() {
    local file=$1
    local line
    shift
    for line in "$@"; do
        if ! grep -Fqx -- "$line" "$file"; then
            fail "$(basename "$file"): missing required line: $line"
        fi
    done
}

system_required=(
    'Description=v2ray-rs daemon'
    'Wants=network-online.target'
    'After=network-online.target systemd-tmpfiles-setup.service'
    'StartLimitIntervalSec=120'
    'StartLimitBurst=5'
    'Type=notify'
    'User=v2ray-rs'
    'Group=v2ray-rs'
    'ExecStart=/usr/bin/v2ray-rsd --system'
    'Restart=on-failure'
    'RestartSec=3'
    'TimeoutStopSec=30'
    'UMask=0077'
    'CapabilityBoundingSet=CAP_NET_ADMIN CAP_NET_BIND_SERVICE CAP_NET_RAW CAP_SETUID CAP_SETGID'
    'WantedBy=multi-user.target'
)
require_lines "$system_unit" "${system_required[@]}"

user_required=(
    'StartLimitIntervalSec=120'
    'StartLimitBurst=5'
    'Type=notify'
    'ExecStart=/usr/bin/v2ray-rsd'
    'Restart=on-failure'
    'RestartSec=3'
    'TimeoutStopSec=30'
    'UMask=0077'
    'WantedBy=default.target'
)
require_lines "$user_unit" "${user_required[@]}"

if grep -Eq '^[[:space:]]*User[[:space:]]*=' "$user_unit"; then
    fail "user unit must not set User="
fi
if grep -Fq -- '--system' "$user_unit"; then
    fail "user unit must not use --system"
fi

forbidden_directives=(
    NoNewPrivileges
    SystemCallFilter
    SystemCallArchitectures
    SystemCallErrorNumber
    LockPersonality
    MemoryDenyWriteExecute
    RestrictRealtime
    RestrictSUIDSGID
    ProtectKernelTunables
    ProtectKernelModules
    ProtectKernelLogs
    ProtectClock
    PrivateDevices
    ProtectSystem
    ProtectHome
    PrivateTmp
    ProtectControlGroups
    ProtectProc
    ProcSubset
    PrivateNetwork
    PrivateIPC
    ProtectHostname
    DynamicUser
    RestrictNamespaces
    RestrictAddressFamilies
    RestrictFileSystems
    RootDirectory
    RootImage
    PrivateUsers
    PrivateMounts
    SystemCallLog
)

for unit in "$system_unit" "$user_unit"; do
    for directive in "${forbidden_directives[@]}"; do
        if grep -Eq "^[[:space:]]*${directive}([[:space:]]*=|$)" "$unit"; then
            fail "$(basename "$unit"): forbidden directive: $directive"
        fi
    done
done

service_block() {
    awk '
        /^\[/ { in_service = ($0 == "[Service]"); next }
        in_service && $0 != "" && $0 !~ /^[#;]/ { print }
    ' "$1"
}

expected_service=(
    'Type=notify'
    'User=v2ray-rs'
    'Group=v2ray-rs'
    'ExecStart=/usr/bin/v2ray-rsd --system'
    'Restart=on-failure'
    'RestartSec=3'
    'TimeoutStopSec=30'
    'UMask=0077'
    'CapabilityBoundingSet=CAP_NET_ADMIN CAP_NET_BIND_SERVICE CAP_NET_RAW CAP_SETUID CAP_SETGID'
)
if ! diff -u <(printf '%s\n' "${expected_service[@]}") <(service_block "$system_unit"); then
    fail "system unit [Service] block does not match the contract"
fi
pass "system unit and [Service] block"

expected_sysusers=(
    'u v2ray-rs - "v2ray-rs system service" -'
    'u v2ray-rs-bypass - "v2ray-rs TUN bypass" -'
)
if ! diff -u <(printf '%s\n' "${expected_sysusers[@]}") "$sysusers_file"; then
    fail "sysusers fragment does not match the contract"
fi
pass "sysusers fragment"

expected_tmpfiles=(
    'd /run/v2ray-rs 0750 v2ray-rs v2ray-rs -'
    'd /run/v2ray-rs/private 0700 v2ray-rs v2ray-rs -'
    'd /etc/v2ray-rs 0700 v2ray-rs v2ray-rs -'
    'd /var/lib/v2ray-rs 0755 root root -'
    'd /var/lib/v2ray-rs/data 0700 v2ray-rs v2ray-rs -'
    'd /var/lib/v2ray-rs/state 0700 v2ray-rs v2ray-rs -'
    'd /var/cache/v2ray-rs 0700 v2ray-rs v2ray-rs -'
)
if ! diff -u <(printf '%s\n' "${expected_tmpfiles[@]}") "$tmpfiles_file"; then
    fail "tmpfiles fragment does not match the contract"
fi
pass "tmpfiles fragment"

if ! sh -n "$sysv_script"; then
    fail "sh -n failed: $sysv_script"
fi
pass "SysV syntax"

if command -v shellcheck >/dev/null 2>&1; then
    if ! shellcheck "$sysv_script" "$repo/scripts/test-services.sh" "$repo/scripts/test-sysv-init.sh"; then
        fail "shellcheck reported errors"
    fi
    pass "shellcheck"
else
    printf 'NOTE: shellcheck not on PATH; skipping shell lint\n'
fi

if command -v systemd-analyze >/dev/null 2>&1; then
    verify_tmp=$(mktemp -d "${TMPDIR:-/tmp}/v2ray-rs-service-verify.XXXXXX")
    mkdir -p "$verify_tmp/system" "$verify_tmp/user"
    if [[ -e /usr/bin/v2ray-rsd ]]; then
        cp "$system_unit" "$verify_tmp/system/v2ray-rsd.service"
        cp "$user_unit" "$verify_tmp/user/v2ray-rsd.service"
    else
        sed 's|^ExecStart=.*|ExecStart=/bin/true|' "$system_unit" >"$verify_tmp/system/v2ray-rsd.service"
        sed 's|^ExecStart=.*|ExecStart=/bin/true|' "$user_unit" >"$verify_tmp/user/v2ray-rsd.service"
    fi
    if ! systemd-analyze verify "$verify_tmp/system/v2ray-rsd.service"; then
        fail "systemd-analyze verify failed for the system unit"
    fi
    if ! systemd-analyze verify "$verify_tmp/user/v2ray-rsd.service"; then
        fail "systemd-analyze verify failed for the user unit"
    fi
    rm -f -- "$verify_tmp/system/v2ray-rsd.service" "$verify_tmp/user/v2ray-rsd.service"
    rmdir "$verify_tmp/system" "$verify_tmp/user" "$verify_tmp"
    verify_tmp=
    pass "systemd-analyze verify"
else
    printf 'NOTE: systemd-analyze not on PATH; skipping unit verification\n'
fi

pass "Tier A service assets"

if [[ ${V2RAY_RS_SERVICE_SMOKE:-0} != 1 ]]; then
    printf 'SKIP: Tier B requires V2RAY_RS_SERVICE_SMOKE=1\n'
    exit 0
fi
if ((EUID != 0)); then
    fail "Tier B requires root"
fi
if [[ ! -d /run/systemd/system ]]; then
    fail "Tier B requires a running systemd"
fi

resolve_bin() {
    local name=$1
    local dir
    if ((root_explicit)); then
        if [[ -x "$root/bin/$name" ]]; then
            printf '%s\n' "$root/bin/$name"
            return 0
        fi
        return 1
    fi
    for dir in "$repo/target/release" "$repo/target/debug"; do
        if [[ -x "$dir/$name" ]]; then
            printf '%s\n' "$dir/$name"
            return 0
        fi
    done
    return 1
}

assert_path() {
    local path=$1
    local expected_mode=$2
    local expected_owner=$3
    local actual
    actual=$(stat -c '%a %U:%G' -- "$path") || fail "missing path: $path"
    if [[ $actual != "$expected_mode $expected_owner" ]]; then
        fail "$path has '$actual', expected '$expected_mode $expected_owner'"
    fi
}

preflight_tier_b() {
    local cmd
    local path
    local load_state
    for cmd in systemctl systemd-sysusers systemd-tmpfiles sudo useradd userdel groupdel \
        stat install id chmod chown mkdir rm rmdir getent awk sed; do
        command -v "$cmd" >/dev/null 2>&1 || fail "Tier B requires command: $cmd"
    done

    for path in \
        /etc/v2ray-rs \
        /run/v2ray-rs \
        /var/lib/v2ray-rs \
        /var/cache/v2ray-rs \
        /usr/bin/v2ray-rsd \
        /usr/bin/v2ray-rsctl \
        /usr/local/lib/v2ray-rs/v2ray-rs-run \
        /usr/lib/systemd/system/v2ray-rsd.service \
        /usr/lib/systemd/user/v2ray-rsd.service \
        /usr/lib/sysusers.d/v2ray-rs.conf \
        /usr/lib/tmpfiles.d/v2ray-rs.conf \
        /etc/init.d/v2ray-rsd \
        /etc/systemd/system/v2ray-rsd.service \
        /etc/systemd/system/v2ray-rsd.service.d \
        /etc/systemd/system/multi-user.target.wants/v2ray-rsd.service \
        /run/systemd/system/v2ray-rsd.service \
        "$dropin_dir" \
        /run/v2ray-rs/v2ray-rsd.sock \
        /run/v2ray-rs/private/v2ray-rsd.pid \
        "$probe_out"; do
        [[ ! -e $path && ! -L $path ]] || fail "existing installation or state at $path; refusing Tier B"
    done

    load_state=$(systemctl show -p LoadState --value v2ray-rsd.service 2>/dev/null || true)
    if [[ -n $load_state && $load_state != not-found ]]; then
        fail "v2ray-rsd.service is loaded ($load_state); refusing Tier B"
    fi
    if systemctl cat v2ray-rsd.service >/dev/null 2>&1; then
        fail "v2ray-rsd.service is already loaded; refusing Tier B"
    fi
    if systemctl is-active --quiet v2ray-rsd.service >/dev/null 2>&1; then
        fail "v2ray-rsd.service is already active; refusing Tier B"
    fi
    if id -u v2ray-rs-smoke >/dev/null 2>&1 || id -u v2ray-rs-outsider >/dev/null 2>&1 ||
        getent group v2ray-rs-smoke >/dev/null 2>&1 || getent group v2ray-rs-outsider >/dev/null 2>&1; then
        fail "existing smoke identities; refusing Tier B"
    fi
}

preflight_tier_b

daemon_bin=$(resolve_bin v2ray-rsd) || fail "Tier B requires bin/v2ray-rsd"
ctl_bin=$(resolve_bin v2ray-rsctl) || fail "Tier B requires bin/v2ray-rsctl"
run_bin=$(resolve_bin v2ray-rs-run) || fail "Tier B requires bin/v2ray-rs-run"

default_pid_file=/run/v2ray-rs/private/v2ray-rsd.pid
socket_path=/run/v2ray-rs/v2ray-rsd.sock
run_dest=/usr/local/lib/v2ray-rs/v2ray-rs-run
sysusers_dest=/usr/lib/sysusers.d/v2ray-rs.conf
tmpfiles_dest=/usr/lib/tmpfiles.d/v2ray-rs.conf

tierb_active=1
installed_files=(
    /usr/bin/v2ray-rsd
    /usr/bin/v2ray-rsctl
    "$run_dest"
    /usr/lib/systemd/system/v2ray-rsd.service
    /usr/lib/systemd/user/v2ray-rsd.service
    "$sysusers_dest"
    "$tmpfiles_dest"
)

install -Dm755 "$daemon_bin" /usr/bin/v2ray-rsd
install -Dm755 "$ctl_bin" /usr/bin/v2ray-rsctl
install -Dm644 "$system_unit" /usr/lib/systemd/system/v2ray-rsd.service
install -Dm644 "$user_unit" /usr/lib/systemd/user/v2ray-rsd.service
install -Dm644 "$sysusers_file" "$sysusers_dest"
install -Dm644 "$tmpfiles_file" "$tmpfiles_dest"

for name in v2ray-rs v2ray-rs-bypass; do
    id -u "$name" >/dev/null 2>&1 || created_users+=("$name")
    getent group "$name" >/dev/null 2>&1 || created_groups+=("$name")
done
if ! systemd-sysusers "$sysusers_dest"; then
    fail "systemd-sysusers failed"
fi

install -Dm755 "$run_bin" "$run_dest"
chown root:v2ray-rs "$run_dest"
chmod 4750 "$run_dest"

if ! systemd-tmpfiles --create "$tmpfiles_dest"; then
    fail "systemd-tmpfiles --create failed"
fi

assert_path /run/v2ray-rs 750 v2ray-rs:v2ray-rs
assert_path /run/v2ray-rs/private 700 v2ray-rs:v2ray-rs
assert_path /etc/v2ray-rs 700 v2ray-rs:v2ray-rs
assert_path /var/lib/v2ray-rs 755 root:root
assert_path /var/lib/v2ray-rs/data 700 v2ray-rs:v2ray-rs
assert_path /var/lib/v2ray-rs/state 700 v2ray-rs:v2ray-rs
assert_path /var/cache/v2ray-rs 700 v2ray-rs:v2ray-rs
assert_path "$run_dest" 4750 root:v2ray-rs
pass "installed identities, fragments, helper, and directories"

created_users+=(v2ray-rs-smoke v2ray-rs-outsider)
created_groups+=(v2ray-rs-outsider)
useradd --no-create-home --shell /bin/sh --no-user-group --gid v2ray-rs v2ray-rs-smoke
useradd --no-create-home --shell /bin/sh --user-group v2ray-rs-outsider

if ! smoke_groups=$(id -nG v2ray-rs-smoke); then
    fail "id -nG v2ray-rs-smoke failed"
fi
if [[ " $smoke_groups " != *" v2ray-rs "* ]]; then
    fail "v2ray-rs-smoke is not in group v2ray-rs"
fi
if ! outsider_groups=$(id -nG v2ray-rs-outsider); then
    fail "id -nG v2ray-rs-outsider failed"
fi
if [[ " $outsider_groups " == *" v2ray-rs "* ]]; then
    fail "v2ray-rs-outsider must not be in group v2ray-rs"
fi
pass "smoke users"

dropin_dir_created=1
mkdir -p "$dropin_dir"
dropin_files+=("$dropin_90" "$dropin_91")
cat >"$dropin_90" <<'EOF'
[Service]
Type=oneshot
Restart=no
ExecStart=
ExecStart=/bin/sh -c 'exec /usr/local/lib/v2ray-rs/v2ray-rs-run /usr/bin/id -u > /run/v2ray-rs/private/probe.out'
EOF
probe_owned=1
systemctl daemon-reload

if ! systemctl start v2ray-rsd.service; then
    fail "positive probe failed to start"
fi
main_status=$(systemctl show -p ExecMainStatus --value v2ray-rsd.service)
if [[ $main_status != 0 ]]; then
    fail "positive probe ExecMainStatus is '$main_status', expected 0"
fi
bypass_uid=$(id -u v2ray-rs-bypass)
if [[ ! -f $probe_out ]]; then
    fail "positive probe did not create $probe_out"
fi
probe_value=$(cat "$probe_out")
if [[ $probe_value != "$bypass_uid" ]]; then
    fail "positive probe wrote '$probe_value', expected '$bypass_uid'"
fi
pass "positive setuid probe"

rm -f -- "$probe_out"
cat >"$dropin_91" <<'EOF'
[Service]
NoNewPrivileges=yes
EOF
systemctl daemon-reload

negative_rc=0
systemctl start v2ray-rsd.service >/dev/null 2>&1 || negative_rc=$?
if ((negative_rc == 0)); then
    fail "negative control unexpectedly succeeded with NoNewPrivileges=yes"
fi
if [[ -e $probe_out ]]; then
    negative_value=$(cat "$probe_out")
    if [[ $negative_value == "$bypass_uid" ]]; then
        fail "negative control probe output held the bypass uid"
    fi
fi
systemctl stop v2ray-rsd.service >/dev/null 2>&1 || true
pass "negative setuid probe control"

rm -f -- "$dropin_90" "$dropin_91"
systemctl daemon-reload
systemctl reset-failed v2ray-rsd.service >/dev/null 2>&1 || true
if ((dropin_dir_created)); then
    if rmdir "$dropin_dir" >/dev/null 2>&1; then
        dropin_dir_created=0
    fi
fi
rm -f -- "$probe_out"

if ! systemctl start v2ray-rsd.service; then
    fail "v2ray-rsd.service failed to start"
fi
if ! systemctl is-active --quiet v2ray-rsd.service; then
    fail "v2ray-rsd.service is not active"
fi

main_pid=$(systemctl show -p MainPID --value v2ray-rsd.service)
if [[ ! $main_pid =~ ^[0-9]+$ ]] || ((main_pid <= 1)); then
    fail "invalid MainPID: '$main_pid'"
fi

proc_status=/proc/$main_pid/status
[[ -r $proc_status ]] || fail "missing $proc_status"
no_new_privs=$(awk '$1 == "NoNewPrivs:" { print $2 }' "$proc_status")
if [[ $no_new_privs != 0 ]]; then
    fail "service NoNewPrivs is '$no_new_privs', expected 0"
fi
cap_bnd=$(awk '$1 == "CapBnd:" { print $2 }' "$proc_status")
if [[ $cap_bnd != 00000000000034c0 ]]; then
    fail "service CapBnd is '$cap_bnd', expected 00000000000034c0"
fi
pass "service process security state"

assert_path "$socket_path" 660 v2ray-rs:v2ray-rs
assert_path /run/v2ray-rs 750 v2ray-rs:v2ray-rs
assert_path /run/v2ray-rs/private 700 v2ray-rs:v2ray-rs
pass "runtime socket and directory permissions"

if ! /usr/bin/v2ray-rsctl status >/dev/null 2>&1; then
    fail "root v2ray-rsctl status failed"
fi
if ! sudo -u v2ray-rs-smoke /usr/bin/v2ray-rsctl status >/dev/null 2>&1; then
    fail "v2ray-rs-smoke v2ray-rsctl status failed"
fi
if ! sudo -u v2ray-rs-smoke test ! -r /run/v2ray-rs/private; then
    fail "v2ray-rs-smoke can read /run/v2ray-rs/private"
fi

outsider_rc=0
sudo -u v2ray-rs-outsider /usr/bin/v2ray-rsctl --socket "$socket_path" status >/dev/null 2>&1 ||
    outsider_rc=$?
if ((outsider_rc != 4)); then
    fail "v2ray-rs-outsider status exit is $outsider_rc, expected 4"
fi
pass "root, group member, and outsider CLI checks"

kill -9 "$main_pid" || fail "failed to kill MainPID $main_pid"
restarted_pid=
deadline=$((SECONDS + 15))
while ((SECONDS < deadline)); do
    if systemctl is-active --quiet v2ray-rsd.service 2>/dev/null; then
        restarted_pid=$(systemctl show -p MainPID --value v2ray-rsd.service 2>/dev/null || true)
        if [[ $restarted_pid =~ ^[0-9]+$ ]] && ((restarted_pid > 1)) &&
            [[ $restarted_pid != "$main_pid" ]]; then
            break
        fi
    fi
    sleep 0.1
done
if [[ ! $restarted_pid =~ ^[0-9]+$ ]] || ((restarted_pid <= 1)) ||
    [[ $restarted_pid == "$main_pid" ]]; then
    fail "service did not become active again within 15s"
fi
pass "Restart=on-failure after SIGKILL"

if ! systemctl stop v2ray-rsd.service; then
    fail "systemctl stop failed"
fi
[[ ! -e $socket_path ]] || fail "socket still exists after stop"
[[ ! -e $default_pid_file ]] || fail "pid file still exists after stop"
stopped_rc=0
/usr/bin/v2ray-rsctl status >/dev/null 2>&1 || stopped_rc=$?
if ((stopped_rc != 3)); then
    fail "stopped v2ray-rsctl status exit is $stopped_rc, expected 3"
fi
pass "clean shutdown"

pass "Tier B systemd service smoke"
