#!/usr/bin/env bash
set -uo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/v2ray-rs-deb-hooks.XXXXXX") || exit 1
trap 'rm -rf "$work"' EXIT INT TERM

failures=0
pass() { printf 'ok: %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }
note() { printf '\n== %s\n' "$*"; }

shell_bin=$(command -v dash || command -v sh)
real_stat=$(type -P stat)

note "static checks and drift check"
for hook in postinst prerm postrm; do
    path="$repo/pkg/debian/$hook"
    [ -f "$path" ] || { fail "missing $path"; continue; }
    [ "$(head -n 1 "$path")" = '#!/bin/sh' ] || fail "$hook: missing #!/bin/sh shebang"
    grep -Fxq '# shellcheck shell=dash' "$path" || fail "$hook: missing # shellcheck shell=dash"
    grep -Fq 'PATH="/usr/sbin:/sbin:' "$path" || fail "$hook: does not prepend /usr/sbin:/sbin to PATH"
    "$shell_bin" -n "$path" || fail "$hook: syntax error under $shell_bin"
done

extract_shared() {
    awk '
        /^# BEGIN SHARED HELPER BLOCK$/ { in_block = 1; next }
        /^# END SHARED HELPER BLOCK$/ { in_block = 0; next }
        in_block { print }
    ' "$1"
}
shared_postinst=$(extract_shared "$repo/pkg/debian/postinst")
shared_prerm=$(extract_shared "$repo/pkg/debian/prerm")
if [ -z "$shared_postinst" ] || [ -z "$shared_prerm" ]; then
    fail "shared helper block markers missing in postinst or prerm"
elif ! diff -u <(printf '%s\n' "$shared_postinst") <(printf '%s\n' "$shared_prerm"); then
    fail "shared helper block drifted between postinst and prerm"
else
    pass "static checks and shared helper parity"
fi

stub_bin="$work/stub-bin"
stub_sbin="$work/stub-sbin"
mkdir -p "$stub_bin" "$stub_sbin"

for cmd in chmod mktemp rm sort tr cat grep sh env; do
    real=$(type -P "$cmd" 2>/dev/null || true)
    [ -n "$real" ] && ln -sf "$real" "$stub_bin/$cmd"
done

cat >"$stub_bin/getent" <<'EOF'
#!/bin/sh
if [ "${GETENT_FAIL:-0}" != 0 ]; then
    exit "$GETENT_FAIL"
fi
case "$1" in
    group)
        grep -qx "group:$2" "$IDENTITY_LEDGER" || exit 2
        printf '%s:x:1000:\n' "$2"
        ;;
    passwd)
        grep -qx "user:$2" "$IDENTITY_LEDGER" || exit 2
        printf '%s:x:999:999::/nonexistent:/usr/sbin/nologin\n' "$2"
        ;;
    *)
        exit 2
        ;;
esac
EOF

cat >"$stub_sbin/groupadd" <<'EOF'
#!/bin/sh
name=""
for arg in "$@"; do name="$arg"; done
printf 'group:%s\n' "$name" >>"$IDENTITY_LEDGER"
printf 'groupadd %s\n' "$*" >>"$CALL_LOG"
EOF

cat >"$stub_sbin/useradd" <<'EOF'
#!/bin/sh
name=""
for arg in "$@"; do name="$arg"; done
printf 'user:%s\n' "$name" >>"$IDENTITY_LEDGER"
printf 'useradd %s\n' "$*" >>"$CALL_LOG"
EOF

cat >"$stub_bin/userdel" <<'EOF'
#!/bin/sh
printf 'userdel %s\n' "$*" >>"$CALL_LOG"
printf 'userdel %s\n' "$*" >>"$UNEXPECTED_LOG"
exit 0
EOF

cat >"$stub_bin/groupdel" <<'EOF'
#!/bin/sh
printf 'groupdel %s\n' "$*" >>"$CALL_LOG"
printf 'groupdel %s\n' "$*" >>"$UNEXPECTED_LOG"
exit 0
EOF

cat >"$stub_bin/chown" <<'EOF'
#!/bin/sh
[ "${CHOWN_FAIL:-0}" = 1 ] && exit 1
[ "${CHOWN_NOOP:-0}" = 1 ] && exit 0
owner=$1
shift
for file in "$@"; do
    printf '%s\n' "$owner" >"$file.owner"
    rm -f "$file.caps"
done
printf 'chown %s %s\n' "$owner" "$*" >>"$CALL_LOG"
EOF

cat >"$stub_bin/stat" <<'EOF'
#!/bin/sh
[ "$1" = -c ] || exit 2
format=$2
file=$3
case "$format" in
    '%U:%G')
        if [ -f "$file.owner" ]; then cat "$file.owner"; else printf 'root:root\n'; fi
        ;;
    '%a')
        @REAL_STAT@ -c %a "$file"
        ;;
    *)
        @REAL_STAT@ -c "$format" "$file"
        ;;
esac
EOF
sed -i "s|@REAL_STAT@|$real_stat|g" "$stub_bin/stat"

cat >"$stub_sbin/getcap" <<'EOF'
#!/bin/sh
[ "${GETCAP_FAIL:-0}" = 1 ] && exit 1
[ "${GETCAP_WARN:-0}" = 1 ] && printf 'getcap: diagnostic noise\n' >&2
[ -f "$1.caps" ] && cat "$1.caps"
exit 0
EOF

cat >"$stub_sbin/setcap" <<'EOF'
#!/bin/sh
if [ "${SETCAP_FAIL:-0}" = 1 ]; then
    printf 'setcap failed\n' >>"$CALL_LOG"
    exit 1
fi
if [ "$1" = -r ]; then
    shift
    for file in "$@"; do rm -f "$file.caps"; done
    printf 'setcap -r %s\n' "$*" >>"$CALL_LOG"
    exit 0
fi
capabilities=$1
shift
if [ "${SETCAP_NOOP:-0}" = 1 ]; then
    printf 'setcap %s %s\n' "$capabilities" "$*" >>"$CALL_LOG"
    exit 0
fi
for file in "$@"; do
    printf '%s %s\n' "$file" "$capabilities" >"$file.caps"
done
printf 'setcap %s %s\n' "$capabilities" "$*" >>"$CALL_LOG"
EOF

cat >"$stub_sbin/update-rc.d" <<'EOF'
#!/bin/sh
printf 'update-rc.d %s\n' "$*" >>"$CALL_LOG"
exit "${UPDATE_RCD_FAIL:-0}"
EOF

cat >"$stub_bin/systemctl" <<'EOF'
#!/bin/sh
printf 'systemctl %s\n' "$*" >>"$CALL_LOG"
exit "${SYSTEMCTL_FAIL:-0}"
EOF

cat >"$stub_bin/systemd-tmpfiles" <<'EOF'
#!/bin/sh
printf 'systemd-tmpfiles %s\n' "$*" >>"$CALL_LOG"
printf 'systemd-tmpfiles %s\n' "$*" >>"$UNEXPECTED_LOG"
exit 1
EOF

cat >"$stub_bin/update-desktop-database" <<'EOF'
#!/bin/sh
printf 'update-desktop-database %s\n' "$*" >>"$CALL_LOG"
exit "${CACHE_TOOL_FAIL:-0}"
EOF

cat >"$stub_bin/gtk-update-icon-cache" <<'EOF'
#!/bin/sh
printf 'gtk-update-icon-cache %s\n' "$*" >>"$CALL_LOG"
exit "${CACHE_TOOL_FAIL:-0}"
EOF

chmod 0755 "$stub_sbin"/*
find "$stub_bin" -type f -exec chmod 0755 {} +

setup_case() {
    local name=$1 root="$work/$1" bin hook
    mkdir -p "$root/usr/bin" "$root/etc/v2ray-rs" "$root/var/lib/v2ray-rs/data" "$root/var/cache/v2ray-rs"
    printf 'etc-sentinel\n' >"$root/etc/v2ray-rs/sentinel"
    printf 'data-sentinel\n' >"$root/var/lib/v2ray-rs/data/sentinel"
    printf 'cache-sentinel\n' >"$root/var/cache/v2ray-rs/sentinel"
    for bin in v2ray-rs-netctl v2ray-rs-run v2ray-rs-antidpi; do
        printf '#!/bin/sh\nexit 0\n' >"$root/usr/bin/$bin"
        chmod 0755 "$root/usr/bin/$bin"
    done
    for hook in postinst prerm postrm; do
        sed -e "s|/usr/bin/v2ray-rs-|$root/usr/bin/v2ray-rs-|g" \
            -e "s|/var/cache/v2ray-rs|$root/var/cache/v2ray-rs|g" \
            -e "s|PATH=\"/usr/sbin:/sbin:|PATH=\"$stub_sbin:|g" \
            "$repo/pkg/debian/$hook" >"$root/$hook"
        chmod 0755 "$root/$hook"
    done
    : >"$root/identities"
    : >"$root/calls"
    : >"$root/unexpected"
    : >"$root/out"
}

seed_caps() {
    local name=$1 bin=$2 spec=$3
    printf '%s %s\n' "$work/$name/usr/bin/$bin" "$spec" >"$work/$name/usr/bin/$bin.caps"
}

seed_owner() {
    printf 'root:v2ray-rs\n' >"$work/$1/usr/bin/$2.owner"
}

# Caller PATH intentionally excludes stub_sbin so each script must prepend it.
run_hook() {
    local name=$1 hook=$2 action=$3
    shift 3
    env -i PATH="$stub_bin" TMPDIR="$work" \
        IDENTITY_LEDGER="$work/$name/identities" \
        CALL_LOG="$work/$name/calls" \
        UNEXPECTED_LOG="$work/$name/unexpected" \
        V2RAY_RS_SYSTEMD_RUN_DIR="$work/$name/no-systemd" \
        CHOWN_FAIL=0 CHOWN_NOOP=0 SETCAP_FAIL=0 SETCAP_NOOP=0 \
        GETCAP_FAIL=0 GETCAP_WARN=0 GETENT_FAIL=0 SYSTEMCTL_FAIL=0 \
        CACHE_TOOL_FAIL=0 UPDATE_RCD_FAIL=0 "$@" \
        "$shell_bin" "$work/$name/$hook" "$action" \
        >"$work/$name/out" 2>&1
}

mode_of() { "$real_stat" -c %a "$1"; }
owner_of() {
    if [ -f "$1.owner" ]; then cat "$1.owner"; else printf 'root:root\n'; fi
}
caps_of() { cat "$1.caps" 2>/dev/null || true; }
identity_count() { grep -c "^$1:" "$work/$2/identities" 2>/dev/null || true; }
call_count() { grep -c "^$1" "$work/$2/calls" 2>/dev/null || true; }
output_has() { grep -q -- "$1" "$work/$2/out"; }

assert_helpers() {
    local name=$1
    local netctl="$work/$1/usr/bin/v2ray-rs-netctl"
    local run="$work/$1/usr/bin/v2ray-rs-run"
    local antidpi="$work/$1/usr/bin/v2ray-rs-antidpi"

    [ "$(mode_of "$netctl")" = 750 ] || fail "$name: netctl mode is $(mode_of "$netctl"), want 750"
    [ "$(mode_of "$run")" = 4750 ] || fail "$name: wrapper mode is $(mode_of "$run"), want 4750"
    [ "$(mode_of "$antidpi")" = 750 ] || fail "$name: anti-DPI mode is $(mode_of "$antidpi"), want 750"
    [ "$(owner_of "$netctl")" = root:v2ray-rs ] || fail "$name: netctl owner mismatch"
    [ "$(owner_of "$run")" = root:v2ray-rs ] || fail "$name: wrapper owner mismatch"
    [ "$(owner_of "$antidpi")" = root:v2ray-rs ] || fail "$name: anti-DPI owner mismatch"
    [ "$(caps_of "$netctl")" = "$netctl cap_net_admin+ep" ] ||
        fail "$name: netctl capset is '$(caps_of "$netctl")'"
    [ "$(caps_of "$antidpi")" = "$antidpi cap_net_admin,cap_net_raw+ep" ] ||
        fail "$name: anti-DPI capset is '$(caps_of "$antidpi")'"
}

assert_unprivileged() {
    local name=$1
    local netctl="$work/$1/usr/bin/v2ray-rs-netctl"
    local run="$work/$1/usr/bin/v2ray-rs-run"
    local antidpi="$work/$1/usr/bin/v2ray-rs-antidpi"

    [ "$(mode_of "$netctl")" = 750 ] || fail "$name: netctl mode is $(mode_of "$netctl"), want 750"
    [ "$(mode_of "$run")" = 750 ] || fail "$name: wrapper mode is $(mode_of "$run"), want 750"
    [ "$(mode_of "$antidpi")" = 750 ] || fail "$name: anti-DPI mode is $(mode_of "$antidpi"), want 750"
    for bin in "$netctl" "$antidpi"; do
        [ -z "$(caps_of "$bin")" ] || fail "$name: $bin kept capabilities: $(caps_of "$bin")"
    done
    return 0
}

note "fresh configure without sbin on caller PATH or systemd"
setup_case install
if run_hook install postinst configure; then
    assert_helpers install
    [ "$(identity_count group install)" = 1 ] || fail "install: group count != 1"
    [ "$(identity_count user install)" = 2 ] || fail "install: expected v2ray-rs and v2ray-rs-bypass users"
    [ "$(call_count groupadd install)" = 1 ] || fail "install: expected 1 groupadd"
    [ "$(call_count useradd install)" = 2 ] || fail "install: expected 2 useradd"
    grep -Fq 'useradd --system --gid v2ray-rs --home-dir /nonexistent --no-create-home' "$work/install/calls" ||
        fail "install: v2ray-rs useradd flags missing --gid or --home-dir /nonexistent"
    grep -Fq 'useradd --system --home-dir /nonexistent --no-create-home' "$work/install/calls" ||
        fail "install: v2ray-rs-bypass useradd flags missing --home-dir /nonexistent"
    [ "$(call_count systemctl install)" = 0 ] || fail "install: systemctl called without systemd runtime dir"
    [ ! -s "$work/install/unexpected" ] || fail "install: unexpected tool call: $(cat "$work/install/unexpected")"
    output_has "usermod -aG v2ray-rs" install || fail "install: group guidance missing"
    output_has "sudo systemd-tmpfiles --create" install || fail "install: tmpfiles guidance missing"
    tmpfiles_line=$(grep -n 'sudo systemd-tmpfiles --create' "$work/install/out" | head -n 1 | cut -d: -f1)
    import_line=$(grep -n 'sudo v2ray-rsd import-user-data' "$work/install/out" | head -n 1 | cut -d: -f1)
    if [ -z "$tmpfiles_line" ] || [ -z "$import_line" ] || [ "$tmpfiles_line" -ge "$import_line" ]; then
        fail "install: sudo systemd-tmpfiles --create must appear before v2ray-rsd import-user-data"
    fi
    output_has '--source-runtime "$XDG_RUNTIME_DIR/v2ray-rs"' install || fail "install: source-runtime note missing"
    output_has "sudo systemctl enable --now v2ray-rsd.service" install || fail "install: systemd opt-in missing"
    output_has "sudo /etc/init.d/v2ray-rsd start" install || fail "install: SysV opt-in missing"
    output_has "v2ray-rsctl status" install || fail "install: status hint missing"
    pass "fresh configure with minimal PATH and no systemd"
else
    fail "install: postinst configure failed: $(tail -n 4 "$work/install/out" | tr '\n' ' ')"
fi

note "configure with systemd runtime dir runs daemon-reload only"
setup_case install_sd
mkdir -p "$work/install_sd/systemd-run"
if run_hook install_sd postinst configure V2RAY_RS_SYSTEMD_RUN_DIR="$work/install_sd/systemd-run"; then
    [ "$(call_count systemctl install_sd)" = 1 ] || fail "install_sd: expected exactly one systemctl call"
    grep -Fxq 'systemctl daemon-reload' "$work/install_sd/calls" ||
        fail "install_sd: expected systemctl daemon-reload, got $(grep '^systemctl' "$work/install_sd/calls")"
    pass "configure triggers best-effort daemon-reload when systemd is running"
else
    fail "install_sd: postinst configure failed"
fi

note "upgrade/reconfigure preserves existing identities"
if run_hook install postinst configure; then
    assert_helpers install
    [ "$(call_count groupadd install)" = 1 ] || fail "upgrade: groupadd ran again"
    [ "$(call_count useradd install)" = 2 ] || fail "upgrade: useradd ran again"
    pass "upgrade/reconfigure reuses existing identities"
else
    fail "upgrade: postinst configure failed"
fi

note "abort-upgrade, abort-remove, abort-deconfigure restore privileges"
for act in abort-upgrade abort-remove abort-deconfigure; do
    setup_case "rollback_$act"
    if run_hook "rollback_$act" postinst "$act"; then
        assert_helpers "rollback_$act"
        pass "postinst $act restores privileges"
    else
        fail "postinst $act failed"
    fi
done

note "unknown and empty actions rejected"
setup_case unknown
for hook in postinst prerm postrm; do
    if run_hook unknown "$hook" bogus-action; then
        fail "$hook accepted bogus-action"
    elif run_hook unknown "$hook" ""; then
        fail "$hook accepted empty action"
    else
        pass "$hook rejects unknown and empty actions"
    fi
done

note "NSS error fails closed without creating accounts"
for code in 1 3; do
    setup_case "nss_$code"
    if run_hook "nss_$code" postinst configure GETENT_FAIL="$code"; then
        fail "nss_$code: postinst succeeded on getent exit $code"
    else
        [ "$(call_count groupadd "nss_$code")" = 0 ] || fail "nss_$code: groupadd ran on NSS error"
        [ "$(call_count useradd "nss_$code")" = 0 ] || fail "nss_$code: useradd ran on NSS error"
        pass "nss_$code: getent exit $code fails closed"
    fi
done

note "missing and symlinked helpers fail closed on postinst"
setup_case missing_post
rm -f "$work/missing_post/usr/bin/v2ray-rs-netctl"
if run_hook missing_post postinst configure; then
    fail "missing_post: postinst succeeded with missing helper"
else
    output_has "Missing or non-regular helper" missing_post || fail "missing_post: missing error text"
    [ "$(call_count setcap missing_post)" = 0 ] || fail "missing_post: setcap ran"
    pass "missing helper fails closed on postinst"
fi

setup_case symlink_post
rm -f "$work/symlink_post/usr/bin/v2ray-rs-run"
ln -s "$work/symlink_post/usr/bin/v2ray-rs-netctl" "$work/symlink_post/usr/bin/v2ray-rs-run"
if run_hook symlink_post postinst configure; then
    fail "symlink_post: postinst succeeded with symlinked helper"
else
    output_has "Missing or non-regular helper" symlink_post || fail "symlink_post: missing error text"
    pass "symlinked helper fails closed on postinst"
fi

note "CHOWN_FAIL rollback followed by prerm remove succeeds"
setup_case chown_recover
if run_hook chown_recover postinst configure CHOWN_FAIL=1; then
    fail "chown_recover: postinst succeeded despite CHOWN_FAIL=1"
else
    output_has "Privilege cleanup verified" chown_recover ||
        fail "chown_recover: root:root 0750 rollback should verify clean"
    assert_unprivileged chown_recover
    if run_hook chown_recover prerm remove; then
        output_has "Privilege cleanup verified" chown_recover ||
            fail "chown_recover: prerm remove did not verify cleanup"
        pass "CHOWN_FAIL rollback stays removable via prerm remove"
    else
        fail "chown_recover: prerm remove bricked after CHOWN_FAIL: $(cat "$work/chown_recover/out")"
    fi
fi

note "missing non-symlink helper on prerm remove/deconfigure succeeds; symlink fails closed"
for act in remove deconfigure; do
    setup_case "missing_prerm_$act"
    run_hook "missing_prerm_$act" postinst configure || fail "missing_prerm_$act: setup failed"
    rm -f "$work/missing_prerm_$act/usr/bin/v2ray-rs-netctl"
    if run_hook "missing_prerm_$act" prerm "$act"; then
        output_has "Privilege cleanup verified" "missing_prerm_$act" ||
            fail "missing_prerm_$act: cleanup message missing"
        [ "$(mode_of "$work/missing_prerm_$act/usr/bin/v2ray-rs-run")" = 750 ] ||
            fail "missing_prerm_$act: remaining wrapper not reset to 750"
        [ -z "$(caps_of "$work/missing_prerm_$act/usr/bin/v2ray-rs-antidpi")" ] ||
            fail "missing_prerm_$act: remaining antidpi kept caps"
        pass "prerm $act tolerates missing non-symlink helper"
    else
        fail "missing_prerm_$act: prerm $act failed on missing helper"
    fi
done

setup_case symlink_prerm
run_hook symlink_prerm postinst configure || fail "symlink_prerm: setup failed"
rm -f "$work/symlink_prerm/usr/bin/v2ray-rs-netctl"
ln -s "$work/symlink_prerm/usr/bin/v2ray-rs-antidpi" "$work/symlink_prerm/usr/bin/v2ray-rs-netctl"
if run_hook symlink_prerm prerm remove; then
    fail "symlink_prerm: prerm remove succeeded on symlinked helper"
else
    output_has "Unresolved: helper privilege cleanup did not verify" symlink_prerm ||
        fail "symlink_prerm: unresolved message missing"
    pass "symlinked helper fails closed on prerm remove"
fi

note "capability validation, normalization, and failure rollback"
setup_case setcap_fail
if run_hook setcap_fail postinst configure SETCAP_FAIL=1; then
    fail "setcap_fail: postinst succeeded"
else
    output_has "Privilege cleanup verified" setcap_fail || fail "setcap_fail: cleanup not verified"
    assert_unprivileged setcap_fail
    pass "SETCAP_FAIL rolls back cleanly"
fi

setup_case chown_noop
if run_hook chown_noop postinst configure CHOWN_NOOP=1; then
    fail "chown_noop: postinst succeeded"
else
    output_has "not root:v2ray-rs" chown_noop || fail "chown_noop: ownership error missing"
    assert_unprivileged chown_noop
    pass "CHOWN_NOOP rolls back cleanly"
fi

for spec_case in \
    "wrongflags|v2ray-rs-netctl|cap_net_admin=eip|cap_net_admin verification" \
    "extracaps|v2ray-rs-netctl|cap_net_admin+ep cap_chown+ep|cap_net_admin verification" \
    "mixedflags|v2ray-rs-antidpi|cap_net_admin=ep cap_net_raw=e|anti-DPI capability verification" \
    "mixedflagsrev|v2ray-rs-antidpi|cap_net_raw=e cap_net_admin=ep|anti-DPI capability verification" \
    "emptynames|v2ray-rs-antidpi|cap_net_admin,,cap_net_raw=ep|anti-DPI capability verification" \
    "dupflags|v2ray-rs-netctl|cap_net_admin=epe|cap_net_admin verification" \
    "globname|v2ray-rs-netctl|cap_net_admin=ep cap_*=ei|cap_net_admin verification" \
    "garbled|v2ray-rs-netctl|cap_net_admin=ex cap_net_admin=ep|cap_net_admin verification" \
    "malformed|v2ray-rs-netctl|cap_net_admin|cap_net_admin verification" \
    "dupname|v2ray-rs-netctl|cap_net_admin=ep cap_net_admin=ep|cap_net_admin verification" \
    "whitespace|v2ray-rs-netctl|   |cap_net_admin verification"; do
    IFS='|' read -r cname target spec want_err <<<"$spec_case"
    setup_case "$cname"
    seed_owner "$cname" v2ray-rs-netctl
    seed_owner "$cname" v2ray-rs-run
    seed_owner "$cname" v2ray-rs-antidpi
    seed_caps "$cname" v2ray-rs-netctl 'cap_net_admin=ep'
    seed_caps "$cname" v2ray-rs-antidpi 'cap_net_admin=ep cap_net_raw=ep'
    seed_caps "$cname" "$target" "$spec"
    if run_hook "$cname" postinst configure SETCAP_NOOP=1 CHOWN_NOOP=1; then
        fail "$cname: accepted malformed/wrong capset '$spec'"
    else
        output_has "$want_err" "$cname" || fail "$cname: missing '$want_err'"
        assert_unprivileged "$cname"
        pass "$cname rejected and revoked"
    fi
done

setup_case extraout
seed_owner extraout v2ray-rs-netctl
seed_owner extraout v2ray-rs-run
seed_owner extraout v2ray-rs-antidpi
seed_caps extraout v2ray-rs-netctl 'cap_net_admin=ep'
printf '/elsewhere cap_chown=ep\n' >>"$work/extraout/usr/bin/v2ray-rs-netctl.caps"
seed_caps extraout v2ray-rs-antidpi 'cap_net_admin=ep cap_net_raw=ep'
if run_hook extraout postinst configure SETCAP_NOOP=1 CHOWN_NOOP=1; then
    fail "extraout: accepted extra getcap output line"
else
    output_has "cap_net_admin verification" extraout || fail "extraout: missing verification error"
    assert_unprivileged extraout
    pass "extra getcap output line rejected and revoked"
fi

for ok_case in \
    "multiname|cap_net_admin=ep|cap_net_admin,cap_net_raw=ep" \
    "mixedorders|cap_net_admin=pe|cap_net_raw=ep cap_net_admin=ep"; do
    IFS='|' read -r cname net_spec anti_spec <<<"$ok_case"
    setup_case "$cname"
    seed_owner "$cname" v2ray-rs-netctl
    seed_owner "$cname" v2ray-rs-run
    seed_owner "$cname" v2ray-rs-antidpi
    seed_caps "$cname" v2ray-rs-netctl "$net_spec"
    seed_caps "$cname" v2ray-rs-antidpi "$anti_spec"
    if run_hook "$cname" postinst configure SETCAP_NOOP=1 CHOWN_NOOP=1; then
        pass "$cname normalized valid capset"
    else
        fail "$cname rejected valid capset: $(cat "$work/$cname/out")"
    fi
done

note "unreadable and noisy getcap fail closed on postinst and prerm"
for env_flag in GETCAP_FAIL=1 GETCAP_WARN=1; do
    cname="probe_${env_flag%%=*}"
    setup_case "$cname"
    if run_hook "$cname" postinst configure "$env_flag"; then
        fail "$cname: postinst succeeded with $env_flag"
    else
        output_has "Revocation could not be verified" "$cname" || fail "$cname: missing unverified message"
        output_has "Privilege cleanup verified" "$cname" && fail "$cname: falsely reported verified cleanup"
        pass "$cname: postinst fails closed on $env_flag"
    fi
    if run_hook "$cname" prerm remove "$env_flag"; then
        fail "$cname: prerm remove succeeded with $env_flag"
    else
        output_has "Unresolved: helper privilege cleanup did not verify" "$cname" ||
            fail "$cname: missing unresolved message"
        [ ! -s "$work/$cname/unexpected" ] || fail "$cname: unexpected identity deletion"
        pass "$cname: prerm remove fails closed on $env_flag"
    fi
done

note "prerm remove, deconfigure, upgrade, failed-upgrade"
for act in remove deconfigure; do
    setup_case "prerm_$act"
    run_hook "prerm_$act" postinst configure || fail "prerm_$act: setup failed"
    : >"$work/prerm_$act/calls"
    if run_hook "prerm_$act" prerm "$act"; then
        assert_unprivileged "prerm_$act"
        output_has "Privilege cleanup verified" "prerm_$act" || fail "prerm_$act: missing verified message"
        output_has "not revoked automatically" "prerm_$act" || fail "prerm_$act: missing backend cap notice"
        [ ! -s "$work/prerm_$act/unexpected" ] || fail "prerm_$act: unexpected identity deletion"
        [ "$(call_count systemctl "prerm_$act")" = 0 ] || fail "prerm_$act: systemctl called"
        [ -f "$work/prerm_$act/etc/v2ray-rs/sentinel" ] || fail "prerm_$act: /etc sentinel removed"
        [ -f "$work/prerm_$act/var/lib/v2ray-rs/data/sentinel" ] || fail "prerm_$act: /var/lib sentinel removed"
        pass "prerm $act revokes privileges and retains accounts/data"
    else
        fail "prerm_$act: failed: $(cat "$work/prerm_$act/out")"
    fi
done

setup_case prerm_noop
run_hook prerm_noop postinst configure || fail "prerm_noop: setup failed"
for act in upgrade failed-upgrade; do
    : >"$work/prerm_noop/calls"
    if run_hook prerm_noop prerm "$act"; then
        assert_helpers prerm_noop
        [ ! -s "$work/prerm_noop/calls" ] || fail "prerm $act executed commands"
        pass "prerm $act is a no-op"
    else
        fail "prerm $act failed"
    fi
done

note "postrm remove, purge, and no-op actions"
setup_case postrm_remove_nosd
if run_hook postrm_remove_nosd postrm remove; then
    [ "$(call_count systemctl postrm_remove_nosd)" = 0 ] ||
        fail "postrm_remove_nosd: systemctl called without systemd runtime dir"
    [ "$(call_count update-desktop-database postrm_remove_nosd)" = 1 ] ||
        fail "postrm_remove_nosd: desktop db refresh missing"
    [ "$(call_count gtk-update-icon-cache postrm_remove_nosd)" = 1 ] ||
        fail "postrm_remove_nosd: icon cache refresh missing"
    pass "postrm remove skips systemctl when absent and refreshes caches"
else
    fail "postrm_remove_nosd failed"
fi

setup_case postrm_remove_sd
mkdir -p "$work/postrm_remove_sd/systemd-run"
if run_hook postrm_remove_sd postrm remove \
    V2RAY_RS_SYSTEMD_RUN_DIR="$work/postrm_remove_sd/systemd-run" \
    SYSTEMCTL_FAIL=1 CACHE_TOOL_FAIL=1; then
    grep -Fxq 'systemctl daemon-reload' "$work/postrm_remove_sd/calls" ||
        fail "postrm_remove_sd: expected systemctl daemon-reload"
    pass "postrm remove runs best-effort daemon-reload and ignores tool errors"
else
    fail "postrm_remove_sd failed on best-effort tools"
fi

setup_case postrm_purge
run_hook postrm_purge postinst configure || fail "postrm_purge: setup failed"
: >"$work/postrm_purge/calls"
if run_hook postrm_purge postrm purge UPDATE_RCD_FAIL=1; then
    [ ! -e "$work/postrm_purge/var/cache/v2ray-rs" ] || fail "postrm_purge: cache dir survived"
    [ -f "$work/postrm_purge/etc/v2ray-rs/sentinel" ] || fail "postrm_purge: /etc sentinel lost"
    [ -f "$work/postrm_purge/var/lib/v2ray-rs/data/sentinel" ] || fail "postrm_purge: /var/lib sentinel lost"
    [ ! -s "$work/postrm_purge/unexpected" ] || fail "postrm_purge: unexpected account deletion"
    grep -Fxq 'update-rc.d v2ray-rsd remove' "$work/postrm_purge/calls" ||
        fail "postrm_purge: update-rc.d remove missing"
    output_has '/etc/v2ray-rs' postrm_purge || fail "postrm_purge: retirement guidance missing /etc/v2ray-rs"
    output_has 'v2ray-rs-bypass' postrm_purge || fail "postrm_purge: retirement guidance missing v2ray-rs-bypass"
    pass "postrm purge removes cache, runs update-rc.d remove, retains config/data/accounts"
else
    fail "postrm_purge failed"
fi

setup_case postrm_purge_symlink
rm -rf "$work/postrm_purge_symlink/var/cache/v2ray-rs"
mkdir -p "$work/postrm_purge_symlink/cache-target"
printf 'keep\n' >"$work/postrm_purge_symlink/cache-target/sentinel"
ln -s "$work/postrm_purge_symlink/cache-target" "$work/postrm_purge_symlink/var/cache/v2ray-rs"
if run_hook postrm_purge_symlink postrm purge; then
    [ -L "$work/postrm_purge_symlink/var/cache/v2ray-rs" ] || fail "postrm_purge_symlink: symlink removed"
    [ -f "$work/postrm_purge_symlink/cache-target/sentinel" ] || fail "postrm_purge_symlink: target wiped"
    pass "postrm purge leaves symlinked cache dir untouched"
else
    fail "postrm_purge_symlink failed"
fi

setup_case postrm_noop
for act in upgrade failed-upgrade abort-install abort-upgrade disappear; do
    : >"$work/postrm_noop/calls"
    if run_hook postrm_noop postrm "$act"; then
        [ ! -s "$work/postrm_noop/calls" ] || fail "postrm $act executed commands"
        [ -f "$work/postrm_noop/var/cache/v2ray-rs/sentinel" ] || fail "postrm $act touched cache"
        pass "postrm $act is a no-op"
    else
        fail "postrm $act failed"
    fi
done

if [ "$failures" -ne 0 ]; then
    printf '\n%d Debian hook check(s) failed\n' "$failures" >&2
    exit 1
fi
printf '\nall Debian hook checks passed\n'
