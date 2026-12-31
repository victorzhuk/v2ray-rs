#!/usr/bin/env bash
set -uo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/v2ray-rs-deb-hook-ns.XXXXXX") || exit 1
trap 'rm -rf "$work"' EXIT INT TERM

shell_bin=$(command -v dash || command -v sh)

root="$work/root"
mkdir -p "$root/etc" "$root/case/usr/bin" "$root/case/etc/v2ray-rs" \
    "$root/case/var/lib/v2ray-rs/data" "$root/case/var/cache/v2ray-rs"
printf 'etc-sentinel\n' >"$root/case/etc/v2ray-rs/sentinel"
printf 'data-sentinel\n' >"$root/case/var/lib/v2ray-rs/data/sentinel"
printf 'root:x:0:\nv2ray-rs:x:0:\n' >"$root/etc/group"
printf 'root:x:0:0:root:/root:/bin/sh\nv2ray-rs:x:0:0::/nonexistent:/usr/sbin/nologin\nv2ray-rs-bypass:x:0:0::/nonexistent:/usr/sbin/nologin\n' >"$root/etc/passwd"

for hook in postinst prerm postrm; do
    sed -e "s|/usr/bin/v2ray-rs-|$root/case/usr/bin/v2ray-rs-|g" \
        -e "s|/var/cache/v2ray-rs|$root/case/var/cache/v2ray-rs|g" \
        "$repo/pkg/debian/$hook" >"$root/case/$hook"
    chmod 0755 "$root/case/$hook"
done

if ! unshare -rm true 2>/dev/null; then
    if [ "${V2RAY_RS_REQUIRE_NETNS:-0}" = 1 ]; then
        printf 'FAIL: user namespaces are unavailable and V2RAY_RS_REQUIRE_NETNS=1\n' >&2
        exit 1
    fi
    printf 'skip: user namespaces are unavailable\n'
    exit 0
fi
# shellcheck disable=SC2016  # $1 belongs to the inner shell
if ! unshare -rm bash -c 'mkdir -p "$1" && mount -t tmpfs tmpfs "$1"' _ "$work/probe" 2>/dev/null; then
    if [ "${V2RAY_RS_REQUIRE_NETNS:-0}" = 1 ]; then
        printf 'FAIL: namespaced tmpfs mounts are unavailable and V2RAY_RS_REQUIRE_NETNS=1\n' >&2
        exit 1
    fi
    printf 'skip: namespaced tmpfs mounts are unavailable\n'
    exit 0
fi

note() { printf 'namespace: %s\n' "$*"; }
failures=0

note "configure, remove, abort-remove, purge, and reinstall"
# shellcheck disable=SC2016  # script body belongs to the inner shell
if unshare -rm bash -c '
set -euo pipefail
root=$1
shell_bin=$2
export V2RAY_RS_SYSTEMD_RUN_DIR="$root/no-systemd"
mount --bind "$root/etc/group" /etc/group
mount --bind "$root/etc/passwd" /etc/passwd
mount -t tmpfs tmpfs "$root/case/usr/bin"
netctl="$root/case/usr/bin/v2ray-rs-netctl"
run="$root/case/usr/bin/v2ray-rs-run"
antidpi="$root/case/usr/bin/v2ray-rs-antidpi"
printf "#!/bin/sh\nexit 0\n" >"$netctl"
printf "#!/bin/sh\nexit 0\n" >"$run"
printf "#!/bin/sh\nexit 0\n" >"$antidpi"
chmod 0755 "$netctl" "$run" "$antidpi"

"$shell_bin" "$root/case/postinst" configure
[ "$(stat -c %U:%G "$netctl")" = root:v2ray-rs ]
[ "$(stat -c %a "$netctl")" = 750 ]
[ "$(stat -c %U:%G "$run")" = root:v2ray-rs ]
[ "$(stat -c %a "$run")" = 4750 ]
[ "$(stat -c %U:%G "$antidpi")" = root:v2ray-rs ]
[ "$(stat -c %a "$antidpi")" = 750 ]
getcap "$netctl" | grep -q cap_net_admin
getcap "$antidpi" | grep -q cap_net_admin,cap_net_raw

"$shell_bin" "$root/case/prerm" remove
[ "$(stat -c %a "$netctl")" = 750 ]
[ "$(stat -c %a "$run")" = 750 ]
[ "$(stat -c %a "$antidpi")" = 750 ]
if getcap "$netctl" | grep -q cap_net_admin; then
    echo "capability survived removal" >&2
    exit 1
fi
if getcap "$antidpi" | grep -q cap_net_admin; then
    echo "anti-DPI capability survived removal" >&2
    exit 1
fi

"$shell_bin" "$root/case/postinst" abort-remove
[ "$(stat -c %a "$run")" = 4750 ]
getcap "$netctl" | grep -q cap_net_admin
getcap "$antidpi" | grep -q cap_net_admin,cap_net_raw

"$shell_bin" "$root/case/prerm" remove
"$shell_bin" "$root/case/postrm" purge
[ ! -e "$root/case/var/cache/v2ray-rs" ]
[ -f "$root/case/etc/v2ray-rs/sentinel" ]
[ -f "$root/case/var/lib/v2ray-rs/data/sentinel" ]

"$shell_bin" "$root/case/postinst" configure
[ "$(stat -c %a "$netctl")" = 750 ]
[ "$(stat -c %a "$run")" = 4750 ]
[ "$(stat -c %a "$antidpi")" = 750 ]
getcap "$netctl" | grep -q cap_net_admin
getcap "$antidpi" | grep -q cap_net_admin,cap_net_raw
' _ "$root" "$shell_bin"; then
    note "real metadata, rollback, purge, and reinstall checks passed"
else
    printf 'FAIL: namespaced Debian hook run failed\n' >&2
    failures=$((failures + 1))
fi

if [ "$failures" -ne 0 ]; then
    exit 1
fi
