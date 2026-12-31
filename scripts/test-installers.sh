#!/usr/bin/env bash
# Exercises both release installers against local fixtures. Every failure mode
# must exit unsuccessfully, leave an existing prefix untouched, and avoid
# executing the downloaded payload.
set -uo pipefail

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
work=$(mktemp -d "${TMPDIR:-/tmp}/v2ray-rs-installers.XXXXXX") || exit 1
root_backup_dir="$work/root-backup"
root_test_paths=()
root_test_active=0
restore_root_paths() {
    [ "$root_test_active" = 1 ] || return 0
    local path backup
    for path in "${root_test_paths[@]}"; do
        backup="$root_backup_dir$path"
        if [ -e "$backup" ] || [ -L "$backup" ]; then
            mkdir -p "$(dirname "$path")"
            rm -rf "$path"
            cp -a "$backup" "$path"
        else
            rm -rf "$path"
        fi
    done
    root_test_active=0
}
cleanup() {
    restore_root_paths
    rm -rf "$work"
}
trap cleanup EXIT INT TERM

failures=0
note() { printf '\n== %s\n' "$*"; }
pass() { printf 'ok: %s\n' "$*"; }
fail() { printf 'FAIL: %s\n' "$*" >&2; failures=$((failures + 1)); }

marker="$work/executed"
: >"$marker"
chmod 0666 "$marker"
chmod 0755 "$work"

stubbin="$work/stubbin"
mkdir -p "$stubbin"
cat >"$stubbin/systemctl" <<EOF
#!/bin/sh
printf 'systemctl %s\n' "\$*" >>"$work/systemctl.log"
exit 1
EOF
chmod 0755 "$stubbin/systemctl"
: >"$work/systemctl.log"
chmod 0666 "$work/systemctl.log"
export PATH="$stubbin:$PATH"

fixtures="$work/fixtures"
mkdir -p "$fixtures"

# --- tarball fixture -------------------------------------------------------

tar_root="$fixtures/v2ray-rs-1.2.3-x86_64-linux"
mkdir -p "$tar_root/bin" \
    "$tar_root/share/applications" \
    "$tar_root/share/icons/hicolor/scalable/apps" \
    "$tar_root/share/icons/hicolor/symbolic/apps" \
    "$tar_root/share/icons/hicolor/256x256/apps" \
    "$tar_root/share/locale/en_US/LC_MESSAGES" \
    "$tar_root/share/locale/ru_RU/LC_MESSAGES" \
    "$tar_root/share/v2ray-rs/services/systemd" \
    "$tar_root/share/v2ray-rs/services/sysusers" \
    "$tar_root/share/v2ray-rs/services/tmpfiles" \
    "$tar_root/share/v2ray-rs/services/sysv"
for bin in v2ray-rs v2ray-rs-netctl v2ray-rs-run v2ray-rs-antidpi v2ray-rsd v2ray-rsctl; do
    printf '#!/bin/sh\nprintf "%%s\\n" "%s" >>"%s"\nexit 0\n' "$bin" "$marker" >"$tar_root/bin/$bin"
    chmod 0755 "$tar_root/bin/$bin"
done
for rel in \
    share/applications/com.github.v2ray-rs.desktop \
    share/icons/hicolor/scalable/apps/com.github.v2ray-rs.svg \
    share/icons/hicolor/symbolic/apps/com.github.v2ray-rs-symbolic.svg \
    share/icons/hicolor/256x256/apps/com.github.v2ray-rs.png \
    share/locale/en_US/LC_MESSAGES/v2ray-rs.mo \
    share/locale/ru_RU/LC_MESSAGES/v2ray-rs.mo; do
    printf 'fixture\n' >"$tar_root/$rel"
done
cat >"$tar_root/share/v2ray-rs/services/systemd/v2ray-rsd.service" <<'EOF'
[Unit]
Description=v2ray-rs fixture
[Service]
ExecStart=/usr/bin/v2ray-rsd --system
EOF
cat >"$tar_root/share/v2ray-rs/services/systemd/v2ray-rsd.user.service" <<'EOF'
[Unit]
Description=v2ray-rs fixture user
[Service]
ExecStart=/usr/bin/v2ray-rsd
EOF
cat >"$tar_root/share/v2ray-rs/services/sysusers/v2ray-rs.conf" <<'EOF'
# fixture service template /usr/bin/v2ray-rsd
u v2ray-rs - "v2ray-rs system service" -
EOF
cat >"$tar_root/share/v2ray-rs/services/tmpfiles/v2ray-rs.conf" <<'EOF'
# fixture service template /usr/bin/v2ray-rsd
d /run/v2ray-rs 0750 v2ray-rs v2ray-rs -
EOF
cat >"$tar_root/share/v2ray-rs/services/sysv/v2ray-rsd" <<'EOF'
#!/bin/sh
# fixture service template /usr/bin/v2ray-rsd
EOF
printf 'fixture license\n' >"$tar_root/LICENSE"

tarball="$fixtures/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$fixtures" -czf "$tarball" "$(basename "$tar_root")"
tarball_sha=$(sha256sum -b "$tarball" | awk '{print $1}')
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$tarball_sha" >"$tarball.sha256"

# --- AppImage fixture ------------------------------------------------------

appimage="$fixtures/v2ray-rs-x86_64.AppImage"
cat >"$appimage" <<EOF
#!/bin/sh
printf '%s\n' "\$*" >>"$marker"
case "\$1" in
  --appimage-extract)
    mkdir -p squashfs-root/usr/share/applications \\
        squashfs-root/usr/share/icons/hicolor/scalable/apps \\
        squashfs-root/usr/share/icons/hicolor/symbolic/apps \\
        squashfs-root/usr/share/icons/hicolor/256x256/apps
    printf '[Desktop Entry]\nType=Application\nName=v2ray-rs\nExec=v2ray-rs\nTryExec=v2ray-rs\nIcon=com.github.v2ray-rs\n' >squashfs-root/usr/share/applications/com.github.v2ray-rs.desktop
    printf 'fixture icon\n' >squashfs-root/usr/share/icons/hicolor/scalable/apps/com.github.v2ray-rs.svg
    printf 'fixture icon\n' >squashfs-root/usr/share/icons/hicolor/symbolic/apps/com.github.v2ray-rs-symbolic.svg
    printf 'fixture icon\n' >squashfs-root/usr/share/icons/hicolor/256x256/apps/com.github.v2ray-rs.png
    ;;
esac
exit 0
EOF
chmod 0755 "$appimage"
appimage_sha=$(sha256sum -b "$appimage" | awk '{print $1}')
printf '%s  v2ray-rs-x86_64.AppImage\n' "$appimage_sha" >"$appimage.sha256"

# --- Debian package fixture ------------------------------------------------

deb_fixture="$fixtures/v2ray-rs-amd64.deb"
printf 'fixture deb payload\n' >"$deb_fixture"
deb_sha=$(sha256sum -b "$deb_fixture" | awk '{print $1}')
printf '%s  v2ray-rs-amd64.deb\n' "$deb_sha" >"$deb_fixture.sha256"

# --- fixture variants ------------------------------------------------------

no_sidecar="$work/no-sidecar"
malformed="$work/malformed"
mismatch="$work/mismatch"
for dir in "$no_sidecar" "$malformed" "$mismatch"; do
    mkdir -p "$dir"
    cp "$tarball" "$dir/v2ray-rs-x86_64-linux.tar.gz"
    cp "$appimage" "$dir/v2ray-rs-x86_64.AppImage"
    cp "$deb_fixture" "$dir/v2ray-rs-amd64.deb"
done
: >"$no_sidecar/absent.marker"
printf 'not-a-digest\n' >"$malformed/v2ray-rs-x86_64-linux.tar.gz.sha256"
printf 'not-a-digest\n' >"$malformed/v2ray-rs-x86_64.AppImage.sha256"
printf 'not-a-digest\n' >"$malformed/v2ray-rs-amd64.deb.sha256"
zeroes=0000000000000000000000000000000000000000000000000000000000000000
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$zeroes" >"$mismatch/v2ray-rs-x86_64-linux.tar.gz.sha256"
printf '%s  v2ray-rs-x86_64.AppImage\n' "$zeroes" >"$mismatch/v2ray-rs-x86_64.AppImage.sha256"
printf '%s  v2ray-rs-amd64.deb\n' "$zeroes" >"$mismatch/v2ray-rs-amd64.deb.sha256"

# --- archive completeness fixtures -------------------------------------------

# An older release ships three binaries; the current release ships four.
old_fixture="$work/old-fixture"
old_root="$old_fixture/v2ray-rs-0.9.0-x86_64-linux"
mkdir -p "$old_fixture"
cp -R "$tar_root" "$old_root"
rm -f "$old_root/bin/v2ray-rs-antidpi"
old_tarball="$old_fixture/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$old_fixture" -czf "$old_tarball" "$(basename "$old_root")"
old_tarball_sha=$(sha256sum -b "$old_tarball" | awk '{print $1}')
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$old_tarball_sha" >"$old_tarball.sha256"

# A damaged current release: one required share file is missing.
damaged_fixture="$work/damaged-fixture"
damaged_root="$damaged_fixture/v2ray-rs-1.2.3-x86_64-linux"
mkdir -p "$damaged_fixture"
cp -R "$tar_root" "$damaged_root"
rm -f "$damaged_root/share/locale/ru_RU/LC_MESSAGES/v2ray-rs.mo"
damaged_tarball="$damaged_fixture/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$damaged_fixture" -czf "$damaged_tarball" "$(basename "$damaged_root")"
damaged_tarball_sha=$(sha256sum -b "$damaged_tarball" | awk '{print $1}')
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$damaged_tarball_sha" >"$damaged_tarball.sha256"

# A release before the daemon/CLI/service payload: four binaries, no services.
pre_daemon_fixture="$work/pre-daemon"
pre_daemon_root="$pre_daemon_fixture/v2ray-rs-0.23.1-x86_64-linux"
mkdir -p "$pre_daemon_fixture"
cp -R "$tar_root" "$pre_daemon_root"
rm -f "$pre_daemon_root/bin/v2ray-rsd" "$pre_daemon_root/bin/v2ray-rsctl"
rm -rf "$pre_daemon_root/share/v2ray-rs"
pre_daemon_tarball="$pre_daemon_fixture/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$pre_daemon_fixture" -czf "$pre_daemon_tarball" "$(basename "$pre_daemon_root")"
pre_daemon_tarball_sha=$(sha256sum -b "$pre_daemon_tarball" | awk '{print $1}')
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$pre_daemon_tarball_sha" >"$pre_daemon_tarball.sha256"

# Current release missing the CLI binary or the SysV service template.
damaged_missing_cli_fixture="$work/damaged-missing-cli"
damaged_missing_cli_root="$damaged_missing_cli_fixture/v2ray-rs-1.2.3-x86_64-linux"
mkdir -p "$damaged_missing_cli_fixture"
cp -R "$tar_root" "$damaged_missing_cli_root"
rm -f "$damaged_missing_cli_root/bin/v2ray-rsctl"
damaged_missing_cli_tarball="$damaged_missing_cli_fixture/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$damaged_missing_cli_fixture" -czf "$damaged_missing_cli_tarball" \
    "$(basename "$damaged_missing_cli_root")"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' \
    "$(sha256sum -b "$damaged_missing_cli_tarball" | awk '{print $1}')" \
    >"$damaged_missing_cli_tarball.sha256"

damaged_missing_service_fixture="$work/damaged-missing-service"
damaged_missing_service_root="$damaged_missing_service_fixture/v2ray-rs-1.2.3-x86_64-linux"
mkdir -p "$damaged_missing_service_fixture"
cp -R "$tar_root" "$damaged_missing_service_root"
rm -f "$damaged_missing_service_root/share/v2ray-rs/services/sysv/v2ray-rsd"
damaged_missing_service_tarball="$damaged_missing_service_fixture/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$damaged_missing_service_fixture" -czf "$damaged_missing_service_tarball" \
    "$(basename "$damaged_missing_service_root")"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' \
    "$(sha256sum -b "$damaged_missing_service_tarball" | awk '{print $1}')" \
    >"$damaged_missing_service_tarball.sha256"

# Malformed payloads that -f alone accepts: a zero-byte helper, a symlinked
# binary, and a symlinked payload directory. Each must be refused before the
# first prefix write.
malformed_fixture="$work/malformed-payload-fixture"
mkdir -p "$malformed_fixture"
empty_root="$malformed_fixture/v2ray-rs-1.2.3-x86_64-linux-empty"
cp -R "$tar_root" "$empty_root"
: >"$empty_root/bin/v2ray-rs-netctl"
mkdir -p "$malformed_fixture/empty"
empty_tarball="$malformed_fixture/empty/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$malformed_fixture" -czf "$empty_tarball" "$(basename "$empty_root")"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' \
    "$(sha256sum -b "$empty_tarball" | awk '{print $1}')" >"$empty_tarball.sha256"

link_root="$malformed_fixture/v2ray-rs-1.2.3-x86_64-linux-links"
cp -R "$tar_root" "$link_root"
rm "$link_root/bin/v2ray-rs"
ln -s /etc/passwd "$link_root/bin/v2ray-rs"
mkdir -p "$malformed_fixture/links"
link_tarball="$malformed_fixture/links/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$malformed_fixture" -czf "$link_tarball" "$(basename "$link_root")"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' \
    "$(sha256sum -b "$link_tarball" | awk '{print $1}')" >"$link_tarball.sha256"

# The directory symlink alone: the binary symlink above fires first, so the
# directory case needs its own archive to be reachable.
dirlink_root="$malformed_fixture/v2ray-rs-1.2.3-x86_64-linux-dirlink"
cp -R "$tar_root" "$dirlink_root"
mv "$dirlink_root/share/applications" "$dirlink_root/share/decoy"
ln -s decoy "$dirlink_root/share/applications"
mkdir -p "$malformed_fixture/dirlink"
dirlink_tarball="$malformed_fixture/dirlink/v2ray-rs-x86_64-linux.tar.gz"
tar -C "$malformed_fixture" -czf "$dirlink_tarball" "$(basename "$dirlink_root")"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' \
    "$(sha256sum -b "$dirlink_tarball" | awk '{print $1}')" >"$dirlink_tarball.sha256"

# --- helpers ---------------------------------------------------------------

mkdir -p "$work/home"

seed_prefix() {
    mkdir -p "$1/bin"
    printf 'existing install\n' >"$1/bin/v2ray-rs"
}

assert_prefix_untouched() {
    local prefix=$1 name=$2
    [ "$(cat "$prefix/bin/v2ray-rs" 2>/dev/null)" = "existing install" ] ||
        fail "$name: the existing installation was modified"
    [ -z "$(find "$prefix" -mindepth 1 ! -path "$prefix/bin" ! -path "$prefix/bin/v2ray-rs" -print -quit)" ] ||
        fail "$name: files appeared under the prefix"
}

assert_untouched() {
    local prefix=$1 name=$2
    assert_prefix_untouched "$prefix" "$name"
    [ ! -s "$marker" ] || fail "$name: the downloaded payload was executed"
}

run_installer() {
    local script=$1 prefix=$2 url=$3
    shift 3
    : >"$marker"
    env HOME="$work/home" XDG_CONFIG_HOME="$work/home/.config" \
        V2RAY_RS_INSTALL_DIR="$prefix" \
        V2RAY_RS_DOWNLOAD_URL="$url" V2RAY_RS_NO_MODIFY_PATH=1 \
        sh "$script" "$@"
}

add_systemctl_stub() {
    local dir=$1
    mkdir -p "$dir"
    cp "$work/stubbin/systemctl" "$dir/systemctl" ||
        fail "systemctl stub: could not copy into $dir"
    chmod 0755 "$dir/systemctl"
}

backup_root_paths() {
    local path backup
    for path in "${root_test_paths[@]}"; do
        [ -e "$path" ] || [ -L "$path" ] || continue
        backup="$root_backup_dir$path"
        mkdir -p "$(dirname "$backup")" || return 1
        cp -a "$path" "$backup" || return 1
    done
    return 0
}

nonroot_runner=()
nonroot_uid=""
nonroot_gid=""
nonroot_ok=1
if [ "$(id -u)" -eq 0 ]; then
    nonroot_uid=$(id -u nobody 2>/dev/null || printf '65534')
    nonroot_gid=$(id -g nobody 2>/dev/null || printf '65534')
    if type -P setpriv >/dev/null 2>&1; then
        nonroot_runner=(setpriv --reuid="$nonroot_uid" --regid="$nonroot_gid" --clear-groups)
    else
        nonroot_ok=0
    fi
fi

prepare_unpriv_path() {
    local path=$1
    mkdir -p "$path"
    if [ -n "$nonroot_uid" ]; then
        chown -R "$nonroot_uid:$nonroot_gid" "$path" ||
            fail "nonroot-service-tests: could not make $path writable by uid $nonroot_uid"
    fi
}

run_unprivileged_installer() {
    local script=$1 prefix=$2 url=$3 home=$4 xdg=$5
    shift 5
    : >"$marker"
    env HOME="$home" XDG_CONFIG_HOME="$xdg" \
        V2RAY_RS_INSTALL_USER_UNIT=1 \
        V2RAY_RS_INSTALL_DIR="$prefix" \
        V2RAY_RS_DOWNLOAD_URL="$url" V2RAY_RS_NO_MODIFY_PATH=1 \
        "${nonroot_runner[@]}" \
        sh "$script" "$@"
}

# Resolve the program argument of a desktop entry's Exec= line using the
# Desktop Entry spec: first undo the key-file string escapes, then undo Exec
# double-quote escaping and the %% field code. Nothing is executed.
desktop_exec_program() {
    awk '
        /^Exec=/ { line = substr($0, 6); found = 1; exit }
        END {
            if (!found) exit 1
            bs = "\\"
            val = ""
            n = length(line)
            for (i = 1; i <= n; i++) {
                c = substr(line, i, 1)
                if (c == bs) {
                    if (i == n) exit 1
                    i++
                    d = substr(line, i, 1)
                    if (d == "s") val = val " "
                    else if (d == "n") val = val "\n"
                    else if (d == "t") val = val "\t"
                    else if (d == "r") val = val "\r"
                    else if (d == bs) val = val bs
                    else exit 1
                } else {
                    val = val c
                }
            }
            n = length(val)
            i = 1
            t = 0
            while (i <= n && t < 5) {
                while (i <= n && (substr(val, i, 1) == " " || substr(val, i, 1) == "\t")) i++
                if (i > n) break
                tok = ""
                if (substr(val, i, 1) == "\"") {
                    i++
                    closed = 0
                    while (i <= n) {
                        c = substr(val, i, 1)
                        if (c == "\"") { i++; closed = 1; break }
                        if (c == bs) {
                            if (i == n) exit 1
                            i++
                            d = substr(val, i, 1)
                            if (d == bs || d == "\"" || d == "`" || d == "$") tok = tok d
                            else exit 1
                            i++
                            continue
                        }
                        if (c == "$" || c == "`") exit 1
                        if (c == "%") {
                            if (i < n && substr(val, i + 1, 1) == "%") { tok = tok "%"; i += 2; continue }
                            exit 1
                        }
                        tok = tok c
                        i++
                    }
                    if (!closed) exit 1
                } else {
                    while (i <= n && substr(val, i, 1) != " " && substr(val, i, 1) != "\t") {
                        c = substr(val, i, 1)
                        if (c == bs) {
                            if (i == n) exit 1
                            i++
                            d = substr(val, i, 1)
                            if (d == bs || d == "\"" || d == "`" || d == "$") tok = tok d
                            else exit 1
                            i++
                            continue
                        }
                        if (c == "$" || c == "`" || c == "\"") exit 1
                        if (c == "%") {
                            if (i < n && substr(val, i + 1, 1) == "%") { tok = tok "%"; i += 2; continue }
                            exit 1
                        }
                        tok = tok c
                        i++
                    }
                }
                if (tok == "") exit 1
                t++
                args[t] = tok
            }
            if (t == 0) exit 1
            if (args[1] == "/bin/sh") {
                if (t < 5 || args[2] != "-c" || args[3] != "exec \"$@\"" || args[4] != "sh") exit 1
                printf "%s\n", args[5]
            } else {
                printf "%s\n", args[1]
            }
        }
    ' "$1"
}

# Validate the entry with desktop-file-validate, replace the installed image
# with a shell logger, and launch the entry through GLib with no display or bus.
desktop_launch_check() {
    local desktop=$1 prefix=$2 name=$3
    local logger="$prefix/bin/v2ray-rs.AppImage"
    local log="$work/$name.launch"
    local expected

    if ! desktop-file-validate "$desktop" >"$work/$name.validate" 2>&1; then
        fail "$name: desktop-file-validate rejected the entry: $(tr '\n' ' ' <"$work/$name.validate")"
        return
    fi

    cat >"$logger" <<EOF
#!/bin/sh
{
    printf 'program=%s\n' "\$0"
    printf 'argc=%s\n' "\$#"
    for arg in "\$@"; do printf 'arg=%s\n' "\$arg"; done
} >>"$log"
EOF
    chmod 0755 "$logger"
    : >"$log"

    if ! env -i HOME="$work/home" TMPDIR="$work" PATH=/usr/bin:/bin LC_ALL=C \
        timeout 30 gio launch "$desktop" >"$work/$name.gio" 2>&1; then
        fail "$name: GLib launch failed: $(tr '\n' ' ' <"$work/$name.gio")"
        return
    fi
    expected=$(printf 'program=%s\nargc=0\n' "$logger")
    for _ in {1..100}; do
        [ "$(cat "$log" 2>/dev/null)" = "$expected" ] && break
        sleep 0.05
    done
    if [ "$(cat "$log" 2>/dev/null)" != "$expected" ]; then
        fail "$name: GLib launched '$(tr '\n' ' ' <"$log" 2>/dev/null)', expected '$(printf '%s' "$expected" | tr '\n' ' ')'"
        return
    fi
    pass "$name"
}

expect_failure() {
    local name=$1 expected=$2 script=$3 prefix=$4 url=$5
    shift 5
    local log="$work/$name.log"

    seed_prefix "$prefix"
    if run_installer "$script" "$prefix" "$url" "$@" >"$log" 2>&1; then
        fail "$name: installer exited successfully"
        return
    fi
    grep -q "$expected" "$log" || fail "$name: missing '$expected' in the output"
    assert_untouched "$prefix" "$name"
    pass "$name"
}

expect_success() {
    local name=$1 script=$2 prefix=$3 url=$4
    shift 4
    local log="$work/$name.log"

    if ! run_installer "$script" "$prefix" "$url" "$@" >"$log" 2>&1; then
        fail "$name: installer exited unsuccessfully: $(tail -n 3 "$log" | tr '\n' ' ')"
        return
    fi
    pass "$name"
}

# `type -P` resolves PATH entries only: `command -v` may answer with a shell
# builtin, which would symlink a name that no exec can run.
make_minbin() {
    local dir=$1 bin path
    mkdir -p "$dir"
    for bin in sh uname mktemp install rm sed awk cat grep tput curl tar gzip \
        dirname id mkdir chmod cp mv ln env cmp; do
        if path=$(type -P "$bin" 2>/dev/null) && [ -n "$path" ]; then
            ln -s "$path" "$dir/$bin"
        fi
    done
}

minbin="$work/minbin"
make_minbin "$minbin"
add_systemctl_stub "$minbin"

# A curl stand-in that serves the fixtures for any release URL, so the pinned
# installer (which cannot use V2RAY_RS_DOWNLOAD_URL without losing its digest)
# still performs a real end-to-end install.
fakebin="$work/fakebin"
mkdir -p "$fakebin"
cat >"$fakebin/curl" <<'EOF'
#!/bin/sh
url=""
out=""
while [ $# -gt 0 ]; do
    case "$1" in
        -o) out=$2; shift 2 ;;
        --) shift ;;
        -*) shift ;;
        *) url=$1; shift ;;
    esac
done
[ -n "$url" ] && [ -n "$out" ] || exit 2
printf '%s\n' "$url" >>"$CURL_LOG"
case "$url" in
    *v2ray-rs-x86_64-linux.tar.gz.sha256) cp "$FIXTURE_TARBALL_SHA" "$out" ;;
    *v2ray-rs-x86_64-linux.tar.gz) cp "$FIXTURE_TARBALL" "$out" ;;
    *v2ray-rs-x86_64.AppImage.sha256) cp "$FIXTURE_APPIMAGE_SHA" "$out" ;;
    *v2ray-rs-x86_64.AppImage) cp "$FIXTURE_APPIMAGE" "$out" ;;
    *v2ray-rs-amd64.deb.sha256) cp "$FIXTURE_DEB_SHA" "$out" ;;
    *v2ray-rs-amd64.deb) cp "$FIXTURE_DEB" "$out" ;;
    *) exit 22 ;;
esac
EOF
chmod 0755 "$fakebin/curl"

# A sha256sum that prints the correct digest and then fails: both installers
# must treat a failed verifier as fatal instead of trusting what it printed
# before dying.
real_sha256sum=$(type -P sha256sum 2>/dev/null || true)
[ -n "$real_sha256sum" ] || fail "verifier stubs: sha256sum is not on PATH"
failbin="$work/failbin"
mkdir -p "$failbin"
cat >"$failbin/sha256sum" <<'EOF'
#!/bin/sh
[ "$1" = -b ] && [ $# -eq 2 ] || exit 2
@REAL_SHA256SUM@ -b "$2" | awk '{print $1}'
exit 1
EOF
sed -i "s|@REAL_SHA256SUM@|$real_sha256sum|g" "$failbin/sha256sum"
chmod 0755 "$failbin/sha256sum"
add_systemctl_stub "$failbin"

# --- tarball installer -----------------------------------------------------

note "tarball installer"
tar_installer="$repo/scripts/install.sh"

expect_failure "tar-missing-sidecar" "no checksum available" \
    "$tar_installer" "$work/p-tar-missing" "file://$no_sidecar/v2ray-rs-x86_64-linux.tar.gz"
expect_failure "tar-malformed-digest" "no checksum available" \
    "$tar_installer" "$work/p-tar-malformed" "file://$malformed/v2ray-rs-x86_64-linux.tar.gz"
expect_failure "tar-digest-mismatch" "checksum mismatch" \
    "$tar_installer" "$work/p-tar-mismatch" "file://$mismatch/v2ray-rs-x86_64-linux.tar.gz"
expect_failure "tar-digest-mismatch-quiet" "checksum mismatch" \
    "$tar_installer" "$work/p-tar-quiet" "file://$mismatch/v2ray-rs-x86_64-linux.tar.gz" -q

seed_prefix "$work/p-tar-nosha"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-nosha" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$minbin" \
    sh "$tar_installer" >"$work/tar-nosha.log" 2>&1; then
    fail "tar-missing-verifier: installer exited successfully"
else
    grep -q "sha256sum not found" "$work/tar-nosha.log" ||
        fail "tar-missing-verifier: missing verifier was not reported"
    assert_untouched "$work/p-tar-nosha" "tar-missing-verifier"
    pass "tar-missing-verifier"
fi

# The verifier itself fails while printing the expected digest: the installer
# must refuse the download instead of trusting the printed digest.
seed_prefix "$work/p-tar-vfail"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-vfail" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$failbin:$PATH" \
    sh "$tar_installer" >"$work/tar-vfail.log" 2>&1; then
    fail "tar-verifier-fails: installer exited successfully"
else
    grep -q "could not hash" "$work/tar-vfail.log" ||
        fail "tar-verifier-fails: the failing verifier was not reported"
    assert_untouched "$work/p-tar-vfail" "tar-verifier-fails"
    pass "tar-verifier-fails"
fi

expect_success "tar-sidecar-install" "$tar_installer" "$work/p-tar-sidecar" \
    "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz"
[ -x "$work/p-tar-sidecar/bin/v2ray-rs" ] || fail "tar-sidecar-install: binary missing"
[ -x "$work/p-tar-sidecar/bin/v2ray-rsd" ] ||
    fail "tar-sidecar-install: bin/v2ray-rsd missing"
[ -x "$work/p-tar-sidecar/bin/v2ray-rsctl" ] ||
    fail "tar-sidecar-install: bin/v2ray-rsctl missing"
for rel in \
    share/v2ray-rs/services/systemd/v2ray-rsd.service \
    share/v2ray-rs/services/systemd/v2ray-rsd.user.service \
    share/v2ray-rs/services/sysusers/v2ray-rs.conf \
    share/v2ray-rs/services/tmpfiles/v2ray-rs.conf \
    share/v2ray-rs/services/sysv/v2ray-rsd; do
    [ -f "$work/p-tar-sidecar/$rel" ] ||
        fail "tar-sidecar-install: $rel missing"
done

pinned_installer="$work/install-pinned.sh"
bash "$repo/scripts/gen-installer.sh" 1.2.3 "$tarball" "$deb_fixture" "$pinned_installer" >/dev/null ||
    fail "gen-installer failed"
grep -q "^APP_VERSION=\"1.2.3\"$" "$pinned_installer" || fail "gen-installer: APP_VERSION missing"
grep -q "^ARTIFACT_SHA256=\"$tarball_sha\"$" "$pinned_installer" || fail "gen-installer: ARTIFACT_SHA256 missing"
grep -q "^DEB_SHA256=\"$deb_sha\"$" "$pinned_installer" || fail "gen-installer: DEB_SHA256 missing"
if grep -q '@VERSION@\|@SHA256@\|@DEB_SHA256@' "$pinned_installer"; then
    fail "gen-installer: unsubstituted placeholder left behind"
fi
if env PATH="$failbin:$PATH" bash "$repo/scripts/gen-installer.sh" 1.2.3 "$tarball" "$deb_fixture" "$work/install-gen-fail.sh" >/dev/null 2>&1; then
    fail "gen-installer: accepted failing sha256sum"
else
    pass "gen-installer-sha256-failure"
fi

: >"$work/curl-log"
: >"$marker"
if env -u V2RAY_RS_VERSION -u V2RAY_RS_DOWNLOAD_URL \
    HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-pinned" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_TARBALL="$tarball" \
    FIXTURE_TARBALL_SHA="$tarball.sha256" \
    sh "$pinned_installer" -v >"$work/tar-pinned.log" 2>&1; then
    [ -x "$work/p-tar-pinned/bin/v2ray-rs" ] || fail "tar-pinned-install: binary missing"
    grep -q "pinned in this installer" "$work/tar-pinned.log" ||
        fail "tar-pinned-install: baked digest was not used"
    grep -q "v1.2.3" "$work/curl-log" || fail "tar-pinned-install: wrong release URL"
    grep -q '\.sha256' "$work/curl-log" && fail "tar-pinned-install: sidecar was fetched"
    pass "tar-pinned-install"
else
    fail "tar-pinned-install: installer failed: $(tail -n 3 "$work/tar-pinned.log" | tr '\n' ' ')"
fi

: >"$work/curl-log"
if env V2RAY_RS_VERSION=2.0.0 HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-alt" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_TARBALL="$tarball" \
    FIXTURE_TARBALL_SHA="$tarball.sha256" \
    sh "$pinned_installer" >"$work/tar-alt.log" 2>&1; then
    [ -x "$work/p-tar-alt/bin/v2ray-rs" ] || fail "tar-alternate-version: binary missing"
    grep -q "v2.0.0" "$work/curl-log" || fail "tar-alternate-version: wrong release URL"
    grep -q '\.sha256' "$work/curl-log" || fail "tar-alternate-version: sidecar was not fetched"
    pass "tar-alternate-version"
else
    fail "tar-alternate-version: installer failed: $(tail -n 3 "$work/tar-alt.log" | tr '\n' ' ')"
fi

# --- tarball uninstaller ----------------------------------------------------

note "tarball uninstaller"
p_uninstall="$work/p-tar-uninstall"
seed_prefix "$p_uninstall"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$p_uninstall" \
    V2RAY_RS_NO_MODIFY_PATH=1 \
    sh "$tar_installer" --uninstall >"$work/tar-uninstall.log" 2>&1; then
    grep -q '/usr/local/lib/v2ray-rs/v2ray-rs-netctl' "$work/tar-uninstall.log" ||
        fail "tar-uninstall: netctl helper path missing from the output"
    grep -q '/usr/local/lib/v2ray-rs/v2ray-rs-antidpi' "$work/tar-uninstall.log" ||
        fail "tar-uninstall: antidpi helper path missing from the output"
    grep -q 'setcap -r' "$work/tar-uninstall.log" &&
        fail "tar-uninstall: output still hints at setcap -r"
    grep -q 'not revoked automatically' "$work/tar-uninstall.log" ||
        fail "tar-uninstall: the backend-grant note is missing from the output"
    grep -q 'with its administrator' "$work/tar-uninstall.log" ||
        fail "tar-uninstall: the administrator advice is missing from the output"
    [ ! -e "$p_uninstall/bin/v2ray-rs" ] ||
        fail "tar-uninstall: the seeded binary was left behind"
    pass "tar-uninstall"
else
    fail "tar-uninstall: uninstaller failed: $(tail -n 3 "$work/tar-uninstall.log" | tr '\n' ' ')"
fi

# --- archive completeness ---------------------------------------------------

note "archive completeness"
old_pinned="$work/install-pinned-old.sh"
bash "$repo/scripts/gen-installer.sh" 1.2.3 "$old_tarball" "$deb_fixture" "$old_pinned" >/dev/null ||
    fail "gen-installer-old failed"

# The pinned installer's own release must ship all four binaries: refusing a
# damaged current archive beats a partial overwrite of a working install.
seed_prefix "$work/p-tar-oldpin"
: >"$marker"
: >"$work/curl-log"
if env -u V2RAY_RS_VERSION -u V2RAY_RS_DOWNLOAD_URL \
    HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-oldpin" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_TARBALL="$old_tarball" \
    FIXTURE_TARBALL_SHA="$old_tarball.sha256" \
    sh "$old_pinned" >"$work/tar-oldpin.log" 2>&1; then
    fail "tar-current-missing-antidpi: installer exited successfully"
else
    grep -q "archive is missing bin/v2ray-rs-antidpi" "$work/tar-oldpin.log" ||
        fail "tar-current-missing-antidpi: the missing helper was not reported"
    assert_untouched "$work/p-tar-oldpin" "tar-current-missing-antidpi"
    pass "tar-current-missing-antidpi"
fi

# A required share file missing from the archive must also be refused before
# the first prefix write, whatever the selected version.
expect_failure "tar-damaged-missing-share" \
    "archive is missing share/locale/ru_RU/LC_MESSAGES/v2ray-rs.mo" \
    "$tar_installer" "$work/p-tar-dmg" "file://$damaged_fixture/v2ray-rs-x86_64-linux.tar.gz"

expect_failure "tar-damaged-missing-cli" \
    "archive is missing bin/v2ray-rsctl" \
    "$tar_installer" "$work/p-tar-dmg-cli" \
    "file://$damaged_missing_cli_fixture/v2ray-rs-x86_64-linux.tar.gz"

expect_failure "tar-damaged-missing-service" \
    "archive is missing share/v2ray-rs/services/sysv/v2ray-rsd" \
    "$tar_installer" "$work/p-tar-dmg-service" \
    "file://$damaged_missing_service_fixture/v2ray-rs-x86_64-linux.tar.gz"

# A pinned installer for a post-baseline release still requires the daemon/CLI
# payload, even when its baked digest accepts the damaged archive.
pinned_damaged_cli="$work/install-pinned-damaged-cli.sh"
bash "$repo/scripts/gen-installer.sh" 1.2.3 "$damaged_missing_cli_tarball" "$deb_fixture" \
    "$pinned_damaged_cli" >/dev/null || fail "gen-installer-damaged-cli failed"

seed_prefix "$work/p-tar-pinned-dmg-cli"
: >"$work/curl-log"
: >"$marker"
if env -u V2RAY_RS_VERSION -u V2RAY_RS_DOWNLOAD_URL \
    HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-pinned-dmg-cli" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_TARBALL="$damaged_missing_cli_tarball" \
    FIXTURE_TARBALL_SHA="$damaged_missing_cli_tarball.sha256" \
    sh "$pinned_damaged_cli" >"$work/tar-pinned-dmg-cli.log" 2>&1; then
    fail "tar-pinned-damaged-missing-cli: installer exited successfully"
else
    grep -q "archive is missing bin/v2ray-rsctl" "$work/tar-pinned-dmg-cli.log" ||
        fail "tar-pinned-damaged-missing-cli: the missing CLI was not reported"
    assert_untouched "$work/p-tar-pinned-dmg-cli" "tar-pinned-damaged-missing-cli"
    pass "tar-pinned-damaged-missing-cli"
fi

# The last release before system services installs without daemon/CLI/service
# files when its pinned installer is used.
pre_daemon_pinned="$work/install-pinned-pre-daemon.sh"
bash "$repo/scripts/gen-installer.sh" 0.23.1 "$pre_daemon_tarball" "$deb_fixture" \
    "$pre_daemon_pinned" >/dev/null || fail "gen-installer-pre-daemon failed"
: >"$work/curl-log"
: >"$marker"
if env -u V2RAY_RS_VERSION -u V2RAY_RS_DOWNLOAD_URL \
    HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-pre-daemon" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_TARBALL="$pre_daemon_tarball" \
    FIXTURE_TARBALL_SHA="$pre_daemon_tarball.sha256" \
    sh "$pre_daemon_pinned" >"$work/tar-pre-daemon.log" 2>&1; then
    for bin in v2ray-rs v2ray-rs-antidpi; do
        [ -x "$work/p-tar-pre-daemon/bin/$bin" ] ||
            fail "tar-pre-daemon-install: bin/$bin missing"
    done
    for rel in bin/v2ray-rsd bin/v2ray-rsctl share/v2ray-rs/services; do
        [ ! -e "$work/p-tar-pre-daemon/$rel" ] ||
            fail "tar-pre-daemon-install: $rel must not be installed"
    done
    grep -q "v0.23.1" "$work/curl-log" ||
        fail "tar-pre-daemon-install: wrong release URL"
    pass "tar-pre-daemon-install"
else
    fail "tar-pre-daemon-install: installer failed: $(tail -n 3 "$work/tar-pre-daemon.log" | tr '\n' ' ')"
fi

# A zero-byte required helper is a malformed archive, not an install.
expect_failure "tar-empty-helper" \
    "archive bin/v2ray-rs-netctl is empty" \
    "$tar_installer" "$work/p-tar-empty" \
    "file://$malformed_fixture/empty/v2ray-rs-x86_64-linux.tar.gz"

# A symlinked required binary must not be followed into the prefix.
expect_failure "tar-symlinked-helper" \
    "archive bin/v2ray-rs is a symlink" \
    "$tar_installer" "$work/p-tar-link" \
    "file://$malformed_fixture/links/v2ray-rs-x86_64-linux.tar.gz"

# A symlinked payload directory would scatter files outside the staging tree.
expect_failure "tar-symlinked-share-dir" \
    "crosses the symlinked directory share/applications" \
    "$tar_installer" "$work/p-tar-linkdir" \
    "file://$malformed_fixture/dirlink/v2ray-rs-x86_64-linux.tar.gz"

# A valid historical override (at or before the pre-anti-DPI baseline) selects
# a release that legitimately ships three binaries: install it completely, and
# a downgrade over an existing prefix must not remove anything already there.
seed_prefix "$work/p-tar-historical"
printf 'stale helper\n' >"$work/p-tar-historical/bin/v2ray-rs-antidpi"
: >"$work/curl-log"
: >"$marker"
if env V2RAY_RS_VERSION=0.20.0 HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-historical" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_TARBALL="$old_tarball" \
    FIXTURE_TARBALL_SHA="$old_tarball.sha256" \
    sh "$old_pinned" >"$work/tar-historical.log" 2>&1; then
    for bin in v2ray-rs v2ray-rs-netctl; do
        [ -x "$work/p-tar-historical/bin/$bin" ] ||
            fail "tar-historical-install: bin/$bin missing"
    done
    if [ "$(id -u)" -eq 0 ]; then
        [ -x "$work/p-tar-historical/bin/v2ray-rs-run" ] ||
            fail "tar-historical-install: bin/v2ray-rs-run missing"
    fi
    for rel in \
        share/applications/com.github.v2ray-rs.desktop \
        share/icons/hicolor/scalable/apps/com.github.v2ray-rs.svg \
        share/icons/hicolor/symbolic/apps/com.github.v2ray-rs-symbolic.svg \
        share/icons/hicolor/256x256/apps/com.github.v2ray-rs.png \
        share/locale/en_US/LC_MESSAGES/v2ray-rs.mo \
        share/locale/ru_RU/LC_MESSAGES/v2ray-rs.mo; do
        [ -f "$work/p-tar-historical/$rel" ] || fail "tar-historical-install: $rel missing"
    done
    [ -f "$work/p-tar-historical/share/licenses/v2ray-rs/LICENSE" ] ||
        fail "tar-historical-install: LICENSE missing"
    [ "$(cat "$work/p-tar-historical/bin/v2ray-rs-antidpi" 2>/dev/null)" = "stale helper" ] ||
        fail "tar-historical-install: the downgrade removed a pre-existing file"
    grep -q "v0.20.0" "$work/curl-log" || fail "tar-historical-install: wrong release URL"
    pass "tar-historical-install"
else
    fail "tar-historical-install: installer failed: $(tail -n 3 "$work/tar-historical.log" | tr '\n' ' ')"
fi

# Printed guidance follows the selected payload's binary list: a historical
# install never recommends granting the v2ray-rs-antidpi binary it does not
# ship, while the four-binary release names the anti-DPI engine.
if grep -q 'v2ray-rs-antidpi' "$work/tar-historical.log"; then
    fail "tar-historical-instructions: guidance recommends a binary the payload does not ship"
else
    pass "tar-historical-instructions"
fi
if grep -q 'anti-DPI' "$work/tar-sidecar-install.log"; then
    pass "tar-current-instructions"
else
    fail "tar-current-instructions: anti-DPI guidance missing for the four-binary release"
fi

# An override naming the pinned release itself keeps the four-binary layout:
# the same damaged archive must be refused before any prefix write.
seed_prefix "$work/p-tar-pinover"
: >"$marker"
: >"$work/curl-log"
if env V2RAY_RS_VERSION=1.2.3 HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-pinover" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_TARBALL="$old_tarball" \
    FIXTURE_TARBALL_SHA="$old_tarball.sha256" \
    sh "$old_pinned" >"$work/tar-pinover.log" 2>&1; then
    fail "tar-pinned-override-missing-antidpi: installer exited successfully"
else
    grep -q "archive is missing bin/v2ray-rs-antidpi" "$work/tar-pinover.log" ||
        fail "tar-pinned-override-missing-antidpi: the missing helper was not reported"
    assert_untouched "$work/p-tar-pinover" "tar-pinned-override-missing-antidpi"
    pass "tar-pinned-override-missing-antidpi"
fi

# A newer override also keeps the four-binary layout: a payload without the
# helper is refused before any prefix write.
seed_prefix "$work/p-tar-newermiss"
: >"$marker"
: >"$work/curl-log"
if env V2RAY_RS_VERSION=2.0.0 HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-newermiss" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_TARBALL="$old_tarball" \
    FIXTURE_TARBALL_SHA="$old_tarball.sha256" \
    sh "$old_pinned" >"$work/tar-newermiss.log" 2>&1; then
    fail "tar-newer-missing-antidpi: installer exited successfully"
else
    grep -q "archive is missing bin/v2ray-rs-antidpi" "$work/tar-newermiss.log" ||
        fail "tar-newer-missing-antidpi: the missing helper was not reported"
    assert_untouched "$work/p-tar-newermiss" "tar-newer-missing-antidpi"
    pass "tar-newer-missing-antidpi"
fi

# --- service integration ----------------------------------------------------

note "service integration (unprivileged)"
if [ "$nonroot_ok" -ne 1 ]; then
    fail "nonroot-service-tests: setpriv is required to exercise unprivileged cases as root"
else
    chmod -R a+rX "$fixtures"
    chmod 0755 "$stubbin"

    special_unpriv_home="$work/unpriv-special-home"
    special_unpriv_xdg="$special_unpriv_home/.config"
    special_unpriv_prefix="$work/unpriv special \"quote\" \$dollar \`tick\`"
    prepare_unpriv_path "$special_unpriv_home"
    prepare_unpriv_path "$special_unpriv_xdg"
    prepare_unpriv_path "$special_unpriv_prefix"
    special_log="$work/unpriv-special.log"
    if run_unprivileged_installer "$tar_installer" "$special_unpriv_prefix" \
        "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
        "$special_unpriv_home" "$special_unpriv_xdg" >"$special_log" 2>&1; then
        [ ! -e "$special_unpriv_xdg/systemd/user/v2ray-rsd.service" ] ||
            fail "unpriv-special-prefix: a user unit was written for a non-renderable prefix"
        grep -Fq "$special_unpriv_prefix/share/v2ray-rs/services" "$special_log" ||
            fail "unpriv-special-prefix: the share template note was not printed"
        for rel in \
            share/v2ray-rs/services/systemd/v2ray-rsd.service \
            share/v2ray-rs/services/systemd/v2ray-rsd.user.service \
            share/v2ray-rs/services/sysusers/v2ray-rs.conf \
            share/v2ray-rs/services/tmpfiles/v2ray-rs.conf \
            share/v2ray-rs/services/sysv/v2ray-rsd; do
            [ -f "$special_unpriv_prefix/$rel" ] ||
                fail "unpriv-special-prefix: $rel missing"
        done
        pass "unpriv-special-prefix"
    else
        fail "unpriv-special-prefix: installer failed: $(tail -n 3 "$special_log" | tr '\n' ' ')"
    fi

    unpriv_home="$work/unpriv-home"
    unpriv_xdg="$unpriv_home/.config"
    unpriv_prefix="$unpriv_home/.local"
    prepare_unpriv_path "$unpriv_home"
    prepare_unpriv_path "$unpriv_xdg"
    unpriv_unit="$unpriv_xdg/systemd/user/v2ray-rsd.service"
    unpriv_log="$work/unpriv-unit-install.log"
    if run_unprivileged_installer "$tar_installer" "$unpriv_prefix" \
        "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
        "$unpriv_home" "$unpriv_xdg" >"$unpriv_log" 2>&1; then
        if [ -f "$unpriv_unit" ]; then
            grep -Fq "ExecStart=$unpriv_prefix/bin/v2ray-rsd" "$unpriv_unit" ||
                fail "unpriv-user-unit: unit does not point at the prefix binary"
            sed "s#/usr/bin/#$unpriv_prefix/bin/#g" \
                "$tar_root/share/v2ray-rs/services/systemd/v2ray-rsd.user.service" \
                >"$work/unpriv-expected-unit"
            cmp -s "$unpriv_unit" "$work/unpriv-expected-unit" ||
                fail "unpriv-user-unit: unit does not match the rendered fixture"
        else
            fail "unpriv-user-unit: user unit was not written"
        fi
        grep -Fq 'systemctl --user daemon-reload && systemctl --user enable --now v2ray-rsd.service' "$unpriv_log" ||
            fail "unpriv-user-unit: enable command was not printed"
        pass "unpriv-user-unit"
    else
        fail "unpriv-user-unit: installer failed: $(tail -n 3 "$unpriv_log" | tr '\n' ' ')"
    fi

    if [ -f "$unpriv_unit" ]; then
        printf '# modified by test\n' >>"$unpriv_unit"
        cp "$unpriv_unit" "$work/unpriv-modified-unit"
        unpriv_rerun_log="$work/unpriv-unit-rerun.log"
        if run_unprivileged_installer "$tar_installer" "$unpriv_prefix" \
            "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
            "$unpriv_home" "$unpriv_xdg" >"$unpriv_rerun_log" 2>&1; then
            cmp -s "$unpriv_unit" "$work/unpriv-modified-unit" ||
                fail "unpriv-user-unit-rerun: modified unit was overwritten"
            grep -Fq "existing user unit $unpriv_unit differs; leaving it unchanged" "$unpriv_rerun_log" ||
                fail "unpriv-user-unit-rerun: differing-unit note was not printed"
            pass "unpriv-user-unit-rerun"
        else
            fail "unpriv-user-unit-rerun: installer failed: $(tail -n 3 "$unpriv_rerun_log" | tr '\n' ' ')"
        fi
    else
        fail "unpriv-user-unit-rerun: cannot rerun without the user unit"
    fi

    unpriv_clean_home="$work/unpriv-uninstall-home"
    unpriv_clean_xdg="$unpriv_clean_home/.config"
    unpriv_clean_prefix="$unpriv_clean_home/.local"
    prepare_unpriv_path "$unpriv_clean_home"
    prepare_unpriv_path "$unpriv_clean_xdg"
    unpriv_clean_unit="$unpriv_clean_xdg/systemd/user/v2ray-rsd.service"
    unpriv_clean_install_log="$work/unpriv-uninstall-install.log"
    if run_unprivileged_installer "$tar_installer" "$unpriv_clean_prefix" \
        "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
        "$unpriv_clean_home" "$unpriv_clean_xdg" >"$unpriv_clean_install_log" 2>&1; then
        if [ -f "$unpriv_clean_unit" ]; then
            unpriv_clean_uninstall_log="$work/unpriv-uninstall.log"
            if run_unprivileged_installer "$tar_installer" "$unpriv_clean_prefix" \
                "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
                "$unpriv_clean_home" "$unpriv_clean_xdg" --uninstall \
                >"$unpriv_clean_uninstall_log" 2>&1; then
                [ ! -e "$unpriv_clean_unit" ] ||
                    fail "unpriv-user-unit-uninstall: user unit was left behind"
                [ ! -e "$unpriv_clean_prefix/share/v2ray-rs/services" ] ||
                    fail "unpriv-user-unit-uninstall: share/v2ray-rs/services was left behind"
                grep -Fq 'systemctl --user disable --now v2ray-rsd.service' "$unpriv_clean_uninstall_log" ||
                    fail "unpriv-user-unit-uninstall: user disable reminder missing"
                pass "unpriv-user-unit-uninstall"
            else
                fail "unpriv-user-unit-uninstall: uninstaller failed: $(tail -n 3 "$unpriv_clean_uninstall_log" | tr '\n' ' ')"
            fi
        else
            fail "unpriv-user-unit-uninstall: user unit was not written before uninstall"
        fi
    else
        fail "unpriv-user-unit-uninstall: installer failed: $(tail -n 3 "$unpriv_clean_install_log" | tr '\n' ' ')"
    fi

    if [ -f "$unpriv_unit" ] && [ -f "$work/unpriv-modified-unit" ]; then
        unpriv_mod_uninstall_log="$work/unpriv-uninstall-modified.log"
        if run_unprivileged_installer "$tar_installer" "$unpriv_prefix" \
            "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
            "$unpriv_home" "$unpriv_xdg" --uninstall \
            >"$unpriv_mod_uninstall_log" 2>&1; then
            if [ -f "$unpriv_unit" ] &&
                cmp -s "$unpriv_unit" "$work/unpriv-modified-unit"; then
                grep -Fq "leaving modified $unpriv_unit" "$unpriv_mod_uninstall_log" ||
                    fail "unpriv-user-unit-uninstall-modified: modified-unit note was not printed"
                pass "unpriv-user-unit-uninstall-modified"
            else
                fail "unpriv-user-unit-uninstall-modified: modified unit was removed or changed"
            fi
        else
            fail "unpriv-user-unit-uninstall-modified: uninstaller failed: $(tail -n 3 "$unpriv_mod_uninstall_log" | tr '\n' ' ')"
        fi
    else
        fail "unpriv-user-unit-uninstall-modified: cannot uninstall without the modified unit"
    fi
fi

# --- service integration (root) ---------------------------------------------

note "service integration (root)"
if [ "$(id -u)" -ne 0 ] || [ ! -w /usr/local ]; then
    printf 'SKIP: root service integration requires uid 0 and a writable /usr/local\n'
else
    root_test_paths=(
        /usr/local/bin/v2ray-rs
        /usr/local/bin/v2ray-rs-netctl
        /usr/local/bin/v2ray-rs-run
        /usr/local/bin/v2ray-rs-antidpi
        /usr/local/bin/v2ray-rsd
        /usr/local/bin/v2ray-rsctl
        /usr/local/share/applications/com.github.v2ray-rs.desktop
        /usr/local/share/icons/hicolor/scalable/apps/com.github.v2ray-rs.svg
        /usr/local/share/icons/hicolor/symbolic/apps/com.github.v2ray-rs-symbolic.svg
        /usr/local/share/icons/hicolor/256x256/apps/com.github.v2ray-rs.png
        /usr/local/share/locale/en_US/LC_MESSAGES/v2ray-rs.mo
        /usr/local/share/locale/ru_RU/LC_MESSAGES/v2ray-rs.mo
        /usr/local/share/licenses/v2ray-rs
        /usr/local/share/v2ray-rs
        /usr/local/lib/systemd/system/v2ray-rsd.service
        /usr/local/lib/systemd/user/v2ray-rsd.service
        /usr/local/lib/sysusers.d/v2ray-rs.conf
        /usr/local/lib/tmpfiles.d/v2ray-rs.conf
        /etc/init.d/v2ray-rsd
        /usr/local/env
        /usr/local/env.fish
        /usr/local/share/applications/mimeinfo.cache
        /usr/local/share/icons/hicolor/icon-theme.cache
    )
    if backup_root_paths; then
        root_test_active=1
        root_failures=$failures
        root_log="$work/root-service-install.log"
        if run_installer "$tar_installer" /usr/local \
            "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" >"$root_log" 2>&1; then
            expected_render="$work/root-render.expected"
            for pair in \
                "/usr/local/lib/systemd/system/v2ray-rsd.service:$tar_root/share/v2ray-rs/services/systemd/v2ray-rsd.service" \
                "/usr/local/lib/systemd/user/v2ray-rsd.service:$tar_root/share/v2ray-rs/services/systemd/v2ray-rsd.user.service" \
                "/usr/local/lib/sysusers.d/v2ray-rs.conf:$tar_root/share/v2ray-rs/services/sysusers/v2ray-rs.conf" \
                "/usr/local/lib/tmpfiles.d/v2ray-rs.conf:$tar_root/share/v2ray-rs/services/tmpfiles/v2ray-rs.conf"; do
                dst=${pair%%:*}
                src=${pair#*:}
                if [ ! -f "$dst" ]; then
                    fail "root-service-install: $dst missing"
                    continue
                fi
                sed 's#/usr/bin/#/usr/local/bin/#g' "$src" >"$expected_render"
                cmp -s "$dst" "$expected_render" ||
                    fail "root-service-install: $dst does not match the rendered fixture"
            done
            grep -Fq 'ExecStart=/usr/local/bin/v2ray-rsd --system' \
                /usr/local/lib/systemd/system/v2ray-rsd.service ||
                fail "root-service-install: system unit ExecStart was not repointed"
            for line in \
                'sudo systemd-sysusers' \
                'sudo systemd-tmpfiles --create' \
                'sudo systemctl daemon-reload' \
                'sudo systemctl enable --now v2ray-rsd.service'; do
                grep -Fq -- "$line" "$root_log" ||
                    fail "root-service-install: opt-in output missing: $line"
            done
            grep -Eq 'sudo v2ray-rsd import-user-data --source-config "[^"]*/\.config/v2ray-rs" --source-data "[^"]*/\.local/share/v2ray-rs" --source-state "[^"]*/\.local/state/v2ray-rs"' "$root_log" ||
                fail "root-service-install: user-data migration command missing"
            if [ -d /etc/init.d ]; then
                [ -x /etc/init.d/v2ray-rsd ] ||
                    fail "root-service-install: /etc/init.d/v2ray-rsd missing or not executable"
                if [ -f /etc/init.d/v2ray-rsd ]; then
                    sed 's#/usr/bin/#/usr/local/bin/#g' \
                        "$tar_root/share/v2ray-rs/services/sysv/v2ray-rsd" >"$expected_render"
                    cmp -s /etc/init.d/v2ray-rsd "$expected_render" ||
                        fail "root-service-install: init script does not match the rendered fixture"
                fi
                grep -Fq 'sudo update-rc.d v2ray-rsd defaults && sudo service v2ray-rsd start' "$root_log" ||
                    fail "root-service-install: SysV opt-in command missing"
            else
                [ ! -e /etc/init.d/v2ray-rsd ] ||
                    fail "root-service-install: init script installed without /etc/init.d"
                if grep -Fq 'update-rc.d' "$root_log"; then
                    fail "root-service-install: SysV opt-in command printed without /etc/init.d"
                fi
            fi
            root_uninstall_log="$work/root-service-uninstall.log"
            if run_installer "$tar_installer" /usr/local \
                "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" --uninstall \
                >"$root_uninstall_log" 2>&1; then
                for dst in \
                    /usr/local/lib/systemd/system/v2ray-rsd.service \
                    /usr/local/lib/systemd/user/v2ray-rsd.service \
                    /usr/local/lib/sysusers.d/v2ray-rs.conf \
                    /usr/local/lib/tmpfiles.d/v2ray-rs.conf; do
                    [ ! -e "$dst" ] ||
                        fail "root-service-uninstall: $dst was left behind"
                done
                [ ! -e /etc/init.d/v2ray-rsd ] ||
                    fail "root-service-uninstall: /etc/init.d/v2ray-rsd was left behind"
                [ ! -e /usr/local/share/v2ray-rs/services ] ||
                    fail "root-service-uninstall: share/v2ray-rs/services was left behind"
                grep -Fq 'sudo systemctl disable --now v2ray-rsd.service' "$root_uninstall_log" ||
                    fail "root-service-uninstall: system disable reminder missing"
                grep -Fq 'systemctl --user disable --now v2ray-rsd.service' "$root_uninstall_log" ||
                    fail "root-service-uninstall: user disable reminder missing"
            else
                fail "root-service-uninstall: uninstaller failed: $(tail -n 3 "$root_uninstall_log" | tr '\n' ' ')"
            fi
        else
            fail "root-service-install: installer failed: $(tail -n 3 "$root_log" | tr '\n' ' ')"
        fi
        [ "$failures" -eq "$root_failures" ] && pass "root-service-integration"
        restore_root_paths
    else
        fail "root-service-integration: could not back up existing system files"
    fi
fi

# --- AppImage installer ----------------------------------------------------

note "AppImage installer"
appimage_installer="$repo/scripts/install-appimage.sh"

expect_failure "appimage-missing-sidecar" "no checksum available" \
    "$appimage_installer" "$work/p-app-missing" "file://$no_sidecar/v2ray-rs-x86_64.AppImage"
expect_failure "appimage-malformed-digest" "no checksum available" \
    "$appimage_installer" "$work/p-app-malformed" "file://$malformed/v2ray-rs-x86_64.AppImage"
expect_failure "appimage-digest-mismatch" "checksum mismatch" \
    "$appimage_installer" "$work/p-app-mismatch" "file://$mismatch/v2ray-rs-x86_64.AppImage"
expect_failure "appimage-digest-mismatch-quiet" "checksum mismatch" \
    "$appimage_installer" "$work/p-app-quiet" "file://$mismatch/v2ray-rs-x86_64.AppImage" -q

seed_prefix "$work/p-app-nosha"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-app-nosha" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64.AppImage" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$minbin" \
    sh "$appimage_installer" >"$work/app-nosha.log" 2>&1; then
    fail "appimage-missing-verifier: installer exited successfully"
else
    grep -q "sha256sum not found" "$work/app-nosha.log" ||
        fail "appimage-missing-verifier: missing verifier was not reported"
    assert_untouched "$work/p-app-nosha" "appimage-missing-verifier"
    pass "appimage-missing-verifier"
fi

# The verifier itself fails while printing the expected digest: the installer
# must refuse the download before executing, extracting, or writing anything.
seed_prefix "$work/p-app-vfail"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-app-vfail" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64.AppImage" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$failbin:$PATH" \
    sh "$appimage_installer" >"$work/app-vfail.log" 2>&1; then
    fail "appimage-verifier-fails: installer exited successfully"
else
    grep -q "could not hash" "$work/app-vfail.log" ||
        fail "appimage-verifier-fails: the failing verifier was not reported"
    assert_untouched "$work/p-app-vfail" "appimage-verifier-fails"
    pass "appimage-verifier-fails"
fi

# A payload whose --help fails must be rejected before the first prefix write,
# even though staging executes the image.
selfcheck_fail="$work/appimage-selfcheck-fail"
mkdir -p "$selfcheck_fail"
sed '/^  --appimage-extract)/i\  --help) exit 1 ;;' "$appimage" \
    >"$selfcheck_fail/v2ray-rs-x86_64.AppImage"
chmod 0755 "$selfcheck_fail/v2ray-rs-x86_64.AppImage"
printf '%s  v2ray-rs-x86_64.AppImage\n' \
    "$(sha256sum -b "$selfcheck_fail/v2ray-rs-x86_64.AppImage" | awk '{print $1}')" \
    >"$selfcheck_fail/v2ray-rs-x86_64.AppImage.sha256"

seed_prefix "$work/p-app-selfcheck"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-app-selfcheck" \
    V2RAY_RS_DOWNLOAD_URL="file://$selfcheck_fail/v2ray-rs-x86_64.AppImage" \
    V2RAY_RS_NO_MODIFY_PATH=1 \
    sh "$appimage_installer" >"$work/app-selfcheck.log" 2>&1; then
    fail "appimage-selfcheck-fails-before-install: installer exited successfully"
else
    grep -q "self check failed" "$work/app-selfcheck.log" ||
        fail "appimage-selfcheck-fails-before-install: failure reason missing"
    assert_prefix_untouched "$work/p-app-selfcheck" "appimage-selfcheck-fails-before-install"
    pass "appimage-selfcheck-fails-before-install"
fi

# An image whose desktop extraction fails must be rejected before installation.
extract_fail="$work/appimage-extract-fail"
mkdir -p "$extract_fail"
cat >"$extract_fail/v2ray-rs-x86_64.AppImage" <<EOF
#!/bin/sh
printf '%s\n' "\$*" >>"$marker"
case "\$1" in
  --appimage-extract) exit 1 ;;
esac
exit 0
EOF
chmod 0755 "$extract_fail/v2ray-rs-x86_64.AppImage"
printf '%s  v2ray-rs-x86_64.AppImage\n' \
    "$(sha256sum -b "$extract_fail/v2ray-rs-x86_64.AppImage" | awk '{print $1}')" \
    >"$extract_fail/v2ray-rs-x86_64.AppImage.sha256"

seed_prefix "$work/p-app-extract"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-app-extract" \
    V2RAY_RS_DOWNLOAD_URL="file://$extract_fail/v2ray-rs-x86_64.AppImage" \
    V2RAY_RS_NO_MODIFY_PATH=1 \
    sh "$appimage_installer" >"$work/app-extract.log" 2>&1; then
    fail "appimage-extract-fails-before-install: installer exited successfully"
else
    grep -q "could not extract the desktop entry from the AppImage" "$work/app-extract.log" ||
        fail "appimage-extract-fails-before-install: failure reason missing"
    assert_prefix_untouched "$work/p-app-extract" "appimage-extract-fails-before-install"
    pass "appimage-extract-fails-before-install"
fi

expect_success "appimage-sidecar-install" "$appimage_installer" "$work/p-app-sidecar" \
    "file://$fixtures/v2ray-rs-x86_64.AppImage"
[ -x "$work/p-app-sidecar/bin/v2ray-rs.AppImage" ] ||
    fail "appimage-sidecar-install: AppImage missing"
grep -Fxq "Exec=\"$work/p-app-sidecar/bin/v2ray-rs.AppImage\"" \
    "$work/p-app-sidecar/share/applications/com.github.v2ray-rs.desktop" ||
    fail "appimage-sidecar-install: desktop Exec was not rewritten"
desktop_launch_check "$work/p-app-sidecar/share/applications/com.github.v2ray-rs.desktop" \
    "$work/p-app-sidecar" "appimage-desktop-direct"

# A prefix with spaces and sed metacharacters must survive launcher encoding.
if run_installer "$appimage_installer" "$work/pre fix&|co" \
    "file://$fixtures/v2ray-rs-x86_64.AppImage" >"$work/app-special-prefix.log" 2>&1; then
    grep -Fxq "Exec=\"$work/pre fix&|co/bin/v2ray-rs.AppImage\"" \
        "$work/pre fix&|co/share/applications/com.github.v2ray-rs.desktop" ||
        fail "appimage-launcher-special-prefix: desktop Exec was not quoted"
    pass "appimage-launcher-special-prefix"
else
    fail "appimage-launcher-special-prefix: installer failed: $(tail -n 3 "$work/app-special-prefix.log" | tr '\n' ' ')"
fi

# Both the desktop string layer and the Exec quoting layer must escape a path
# with every reserved character, and a spec parser must resolve it back exactly
# without launching the desktop entry. The prefix also combines % and = so the
# launcher path cannot be read as an env assignment.
special_prefix="$work/"'pre fix&|$dollar `tick` "quote" \back %pct%=eq'
if run_installer "$appimage_installer" "$special_prefix" \
    "file://$fixtures/v2ray-rs-x86_64.AppImage" >"$work/app-escaped-prefix.log" 2>&1; then
    desktop="$special_prefix/share/applications/com.github.v2ray-rs.desktop"
    resolved=$(desktop_exec_program "$desktop") ||
        fail "appimage-launcher-escapes: the desktop entry does not parse"
    if [ "$resolved" = "$special_prefix/bin/v2ray-rs.AppImage" ]; then
        pass "appimage-launcher-escapes"
    else
        fail "appimage-launcher-escapes: Exec resolved to '$resolved', expected '$special_prefix/bin/v2ray-rs.AppImage'"
    fi
    desktop_launch_check "$desktop" "$special_prefix" "appimage-launcher-glib"
else
    fail "appimage-launcher-escapes: installer failed: $(tail -n 3 "$work/app-escaped-prefix.log" | tr '\n' ' ')"
fi

note "AppImage uninstaller"
p_app_uninstall="$work/p-app-uninstall"
seed_prefix "$p_app_uninstall"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$p_app_uninstall" \
    V2RAY_RS_NO_MODIFY_PATH=1 \
    sh "$appimage_installer" --uninstall >"$work/app-uninstall.log" 2>&1; then
    grep -q '/usr/local/lib/v2ray-rs/v2ray-rs-netctl' "$work/app-uninstall.log" ||
        fail "app-uninstall: netctl helper path missing from the output"
    grep -q '/usr/local/lib/v2ray-rs/v2ray-rs-antidpi' "$work/app-uninstall.log" ||
        fail "app-uninstall: antidpi helper path missing from the output"
    grep -q 'setcap -r' "$work/app-uninstall.log" &&
        fail "app-uninstall: output still hints at setcap -r"
    grep -q 'not revoked automatically' "$work/app-uninstall.log" ||
        fail "app-uninstall: the backend-grant note is missing from the output"
    grep -q 'with its administrator' "$work/app-uninstall.log" ||
        fail "app-uninstall: the administrator advice is missing from the output"
    [ ! -e "$p_app_uninstall/bin/v2ray-rs.AppImage" ] ||
        fail "app-uninstall: the seeded AppImage was left behind"
    pass "app-uninstall"
else
    fail "app-uninstall: uninstaller failed: $(tail -n 3 "$work/app-uninstall.log" | tr '\n' ' ')"
fi

pinned_app="$work/install-appimage-pinned.sh"
bash "$repo/scripts/gen-installer-appimage.sh" 1.2.3 "$appimage" "$pinned_app" >/dev/null ||
    fail "gen-installer-appimage failed"

: >"$work/curl-log"
if env -u V2RAY_RS_VERSION -u V2RAY_RS_DOWNLOAD_URL \
    HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-app-pinned" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_APPIMAGE="$appimage" \
    FIXTURE_APPIMAGE_SHA="$appimage.sha256" \
    sh "$pinned_app" -v >"$work/app-pinned.log" 2>&1; then
    [ -x "$work/p-app-pinned/bin/v2ray-rs.AppImage" ] ||
        fail "appimage-pinned-install: AppImage missing"
    grep -q "pinned in this installer" "$work/app-pinned.log" ||
        fail "appimage-pinned-install: baked digest was not used"
    grep -q "v1.2.3" "$work/curl-log" || fail "appimage-pinned-install: wrong release URL"
    pass "appimage-pinned-install"
else
    fail "appimage-pinned-install: installer failed: $(tail -n 3 "$work/app-pinned.log" | tr '\n' ' ')"
fi

: >"$work/curl-log"
if env V2RAY_RS_VERSION=2.0.0 HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-app-alt" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_APPIMAGE="$appimage" \
    FIXTURE_APPIMAGE_SHA="$appimage.sha256" \
    sh "$pinned_app" >"$work/app-alt.log" 2>&1; then
    [ -x "$work/p-app-alt/bin/v2ray-rs.AppImage" ] ||
        fail "appimage-alternate-version: AppImage missing"
    grep -q "v2.0.0" "$work/curl-log" || fail "appimage-alternate-version: wrong release URL"
    grep -q '\.sha256' "$work/curl-log" ||
        fail "appimage-alternate-version: sidecar was not fetched"
    pass "appimage-alternate-version"
else
    fail "appimage-alternate-version: installer failed: $(tail -n 3 "$work/app-alt.log" | tr '\n' ' ')"
fi

# A tagged version keeps the baked digest and one v in the release URL.
: >"$work/curl-log"
if env V2RAY_RS_VERSION=v1.2.3 HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-app-vprefix" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$fakebin:$PATH" \
    CURL_LOG="$work/curl-log" FIXTURE_APPIMAGE="$appimage" \
    FIXTURE_APPIMAGE_SHA="$appimage.sha256" \
    sh "$pinned_app" -v >"$work/app-vprefix.log" 2>&1; then
    [ -x "$work/p-app-vprefix/bin/v2ray-rs.AppImage" ] ||
        fail "appimage-version-v-prefix-uses-baked-digest: AppImage missing"
    grep -q "download/v1.2.3/" "$work/curl-log" ||
        fail "appimage-version-v-prefix-uses-baked-digest: wrong release URL"
    grep -q "vv1.2.3" "$work/curl-log" &&
        fail "appimage-version-v-prefix-uses-baked-digest: release URL doubled the v"
    grep -q "pinned in this installer" "$work/app-vprefix.log" ||
        fail "appimage-version-v-prefix-uses-baked-digest: baked digest was not used"
    pass "appimage-version-v-prefix-uses-baked-digest"
else
    fail "appimage-version-v-prefix-uses-baked-digest: installer failed: $(tail -n 3 "$work/app-vprefix.log" | tr '\n' ' ')"
fi

# A stub getent fails the group probe, so the TUN instructions branch runs
# deterministically even on hosts where the v2ray-rs group already exists.
tunbin="$work/tunbin"
mkdir -p "$tunbin"
printf '#!/bin/sh\nexit 1\n' >"$tunbin/getent"
chmod 0755 "$tunbin/getent"

seed_prefix "$work/p-app-tun"
: >"$marker"
if env -u USER HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-app-tun" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64.AppImage" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$tunbin:$PATH" \
    sh "$appimage_installer" >"$work/app-tun.log" 2>&1; then
    [ -x "$work/p-app-tun/bin/v2ray-rs.AppImage" ] ||
        fail "appimage-tun-unset-user: AppImage missing"
    grep -q 'install.sh | sudo' "$work/app-tun.log" ||
        fail "appimage-tun-unset-user: the tarball hint does not name install.sh"
    if grep -q 'install-appimage.sh | sudo' "$work/app-tun.log"; then
        fail "appimage-tun-unset-user: the tarball hint pipes install-appimage.sh into sudo"
    fi
    grep -q 'usermod -aG' "$work/app-tun.log" ||
        fail "appimage-tun-unset-user: usermod guidance missing"
    grep -q 'sudo sh -s -- --deb' "$work/app-tun.log" ||
        fail "appimage-tun-unset-user: Debian/Ubuntu --deb guidance missing"
    grep -q 'yay -S v2ray-rs-bin' "$work/app-tun.log" ||
        fail "appimage-tun-unset-user: Arch guidance missing"
    pass "appimage-tun-unset-user"
else
    fail "appimage-tun-unset-user: installer failed: $(tail -n 3 "$work/app-tun.log" | tr '\n' ' ')"
fi

# --- PKGBUILD parity and release stamping -----------------------------------

note "PKGBUILD version parity"
if sh "$repo/scripts/check-pkgbuild-version.sh" "$repo"; then
    pass "pkgbuild-version-parity"
else
    fail "pkgbuild-version-parity: workspace and PKGBUILD versions disagree"
fi

parity="$work/parity"
mkdir -p "$parity/pkg/archlinux/bin"
cp "$repo/Cargo.toml" "$parity/Cargo.toml"
cp "$repo/pkg/archlinux/PKGBUILD" "$parity/pkg/archlinux/PKGBUILD"
sed 's/^pkgver=.*/pkgver=9.9.9/' "$repo/pkg/archlinux/bin/PKGBUILD" \
    >"$parity/pkg/archlinux/bin/PKGBUILD"
if sh "$repo/scripts/check-pkgbuild-version.sh" "$parity" \
    >"$work/parity-drift.log" 2>&1; then
    fail "pkgbuild-version-drift: a mismatched pkgver was accepted"
else
    grep -q "bin/PKGBUILD" "$work/parity-drift.log" ||
        fail "pkgbuild-version-drift: the error does not name the mismatching file"
    pass "pkgbuild-version-drift"
fi

# A single-quoted pkgver and a CRLF pkgver must still pass parity.
ws_version=$(awk '
    /^\[.*\]/ { in_ws = ($0 == "[workspace.package]"); next }
    in_ws && /^[ \t]*version[ \t]*=[ \t]*"/ {
        sub(/^[ \t]*version[ \t]*=[ \t]*"/, "")
        sub(/".*/, "")
        print
        exit
    }
' "$repo/Cargo.toml")
parity_quoted="$work/parity-quoted"
mkdir -p "$parity_quoted/pkg/archlinux/bin"
cp "$repo/Cargo.toml" "$parity_quoted/Cargo.toml"
sed "s/^pkgver=.*/pkgver='$ws_version'/" "$repo/pkg/archlinux/PKGBUILD" \
    >"$parity_quoted/pkg/archlinux/PKGBUILD"
sed "s/^pkgver=.*/pkgver=$ws_version/" "$repo/pkg/archlinux/bin/PKGBUILD" |
    while IFS= read -r line; do printf '%s\r\n' "$line"; done \
    >"$parity_quoted/pkg/archlinux/bin/PKGBUILD"
if sh "$repo/scripts/check-pkgbuild-version.sh" "$parity_quoted"; then
    pass "pkgbuild-version-quoted-crlf"
else
    fail "pkgbuild-version-quoted-crlf: a single-quoted or CRLF pkgver was rejected"
fi

printed=$(sh "$repo/scripts/check-pkgbuild-version.sh" --print-version "$repo")
if [ "$printed" = "$ws_version" ]; then
    pass "pkgbuild-print-version"
else
    fail "pkgbuild-print-version: --print-version emitted '${printed:-<nothing>}', expected '$ws_version'"
fi

parity_padded="$work/parity-padded"
mkdir -p "$parity_padded/pkg/archlinux/bin"
sed 's/^\[workspace\.package\]/  [ workspace.package ]  /' "$repo/Cargo.toml" \
    >"$parity_padded/Cargo.toml"
cp "$repo/pkg/archlinux/PKGBUILD" "$parity_padded/pkg/archlinux/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$parity_padded/pkg/archlinux/bin/PKGBUILD"
if sh "$repo/scripts/check-pkgbuild-version.sh" "$parity_padded"; then
    pass "pkgbuild-version-padded-header"
else
    fail "pkgbuild-version-padded-header: a whitespace-padded table header was rejected"
fi

parity_space="$work/parity space"
mkdir -p "$parity_space/pkg/archlinux/bin"
cp "$repo/Cargo.toml" "$parity_space/Cargo.toml"
cp "$repo/pkg/archlinux/PKGBUILD" "$parity_space/pkg/archlinux/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$parity_space/pkg/archlinux/bin/PKGBUILD"
if sh "$repo/scripts/check-pkgbuild-version.sh" "$parity_space"; then
    pass "parity-space-in-root"
else
    fail "parity-space-in-root: a repository root containing a space was rejected"
fi

note "Debian packaging metadata and build-deb.sh"
deb_ok=1
if grep -q 'package\.metadata\.deb' "$repo/crates/ui/Cargo.toml"; then
    fail "deb metadata: [package.metadata.deb] still present in crates/ui/Cargo.toml"
    deb_ok=0
fi
for deb_file in control.in conffiles postinst prerm postrm; do
    if [ ! -f "$repo/pkg/debian/$deb_file" ]; then
        fail "deb metadata: missing pkg/debian/$deb_file"
        deb_ok=0
    fi
done
control_in="$repo/pkg/debian/control.in"
if [ -f "$control_in" ]; then
    for needle in \
        'Package: v2ray-rs' \
        'Version: @VERSION@' \
        'Architecture: amd64' \
        'Maintainer: Victor Zhuk <zhuk@pm.me>' \
        'Installed-Size: @INSTALLED_SIZE@' \
        'libc6 (>= 2.36)' \
        'libgcc-s1' \
        'libxcb1' \
        'libxkbcommon0' \
        'libxkbcommon-x11-0' \
        'libwayland-client0' \
        'libwayland-cursor0' \
        'libfontconfig1' \
        'fonts-dejavu-core' \
        'libdbus-1-3' \
        'libcap2' \
        'libcap2-bin' \
        'passwd' \
        'libvulkan1 | libegl1' \
        'mesa-vulkan-drivers | libgl1-mesa-dri' \
        'pkexec | policykit-1' \
        'Description:'; do
        grep -Fq "$needle" "$control_in" || {
            fail "deb metadata: control.in missing '$needle'"
            deb_ok=0
        }
    done
fi
if ! grep -Fxq '/etc/init.d/v2ray-rsd' "$repo/pkg/debian/conffiles"; then
    fail "deb metadata: conffiles missing /etc/init.d/v2ray-rsd"
    deb_ok=0
fi
if [ ! -x "$repo/scripts/build-deb.sh" ]; then
    fail "deb metadata: scripts/build-deb.sh missing or not executable"
    deb_ok=0
fi

# Exercise scripts/build-deb.sh with real dynamic and static ELFs under umask 0077.
build_deb_work="$work/build-deb-fixture"
mkdir -p "$build_deb_work"
deb_stub_bin="$build_deb_work/stubbin"
mkdir -p "$deb_stub_bin"
if ! command -v dpkg-deb >/dev/null 2>&1; then
    cat >"$deb_stub_bin/dpkg-deb" <<'EOF'
#!/usr/bin/env bash
set -euo pipefail
[ "$1" = "-Zxz" ] && [ "$2" = "--root-owner-group" ] && [ "$3" = "--build" ] || exit 2
stage=$4
dst=$5
[ "$(stat -c %a "$stage/DEBIAN")" = "755" ] || { echo "DEBIAN mode not 755" >&2; exit 3; }
[ "$(stat -c %a "$stage/usr/bin")" = "755" ] || { echo "usr/bin mode not 755" >&2; exit 3; }
grep -q '^Description:' "$stage/DEBIAN/control" || { echo "missing Description" >&2; exit 3; }
grep -q '^Version: 0.24.0~rc.1$' "$stage/DEBIAN/control" || { echo "bad Version" >&2; exit 3; }
[ -s "$stage/DEBIAN/md5sums" ] || { echo "empty md5sums" >&2; exit 3; }
! grep -q 'etc/init.d/v2ray-rsd$' "$stage/DEBIAN/md5sums" || { echo "conffile in md5sums" >&2; exit 3; }
printf 'stub-deb-ok\n' >"$dst"
EOF
    chmod 0755 "$deb_stub_bin/dpkg-deb"
fi

if command -v cc >/dev/null 2>&1 && command -v readelf >/dev/null 2>&1; then
    printf 'int main(void) { return 0; }\n' >"$build_deb_work/dyn.c"
    printf 'void _start(void) { __asm__ volatile("mov $60, %%eax; xor %%edi, %%edi; syscall"); }\n' >"$build_deb_work/stat.c"
    cc "$build_deb_work/dyn.c" -o "$build_deb_work/dyn"
    cc -nostdlib -static "$build_deb_work/stat.c" -o "$build_deb_work/stat"
    deb_src_root="$build_deb_work/v2ray-rs-0.24.0-rc.1-x86_64-linux"
    cp -R "$tar_root" "$deb_src_root"
    for bin in v2ray-rs v2ray-rsd v2ray-rsctl; do
        install -m 0755 "$build_deb_work/dyn" "$deb_src_root/bin/$bin"
    done
    for bin in v2ray-rs-netctl v2ray-rs-run v2ray-rs-antidpi; do
        install -m 0755 "$build_deb_work/stat" "$deb_src_root/bin/$bin"
    done
    tar -C "$build_deb_work" -czf "$build_deb_work/valid.tar.gz" "v2ray-rs-0.24.0-rc.1-x86_64-linux"
    if (umask 0077 && PATH="$deb_stub_bin:$PATH" bash "$repo/scripts/build-deb.sh" \
        --tarball "$build_deb_work/valid.tar.gz" --version 0.24.0-rc.1 --out "$build_deb_work/out" \
        >"$build_deb_work/build.log" 2>&1); then
        (cd "$build_deb_work/out" && sha256sum -c v2ray-rs-amd64.deb.sha256 >/dev/null) || {
            fail "build-deb: sidecar checksum check failed"
            deb_ok=0
        }
        grep -q ' \*v2ray-rs-amd64\.deb$' "$build_deb_work/out/v2ray-rs-amd64.deb.sha256" || {
            fail "build-deb: sidecar does not use bare filename"
            deb_ok=0
        }
    else
        fail "build-deb: valid fixture build failed: $(cat "$build_deb_work/build.log")"
        deb_ok=0
    fi

    # Negative payload checks: missing file, empty file, symlink, dynamic helper.
    for neg in missing empty symlink dynhelper; do
        neg_root="$build_deb_work/neg-$neg/v2ray-rs-0.24.0-rc.1-x86_64-linux"
        mkdir -p "$build_deb_work/neg-$neg"
        cp -R "$deb_src_root" "$neg_root"
        case "$neg" in
            missing) rm -f "$neg_root/bin/v2ray-rsctl" ;;
            empty) : >"$neg_root/bin/v2ray-rs-netctl" ;;
            symlink) rm -f "$neg_root/bin/v2ray-rs"; ln -s /etc/passwd "$neg_root/bin/v2ray-rs" ;;
            dynhelper) install -m 0755 "$build_deb_work/dyn" "$neg_root/bin/v2ray-rs-netctl" ;;
        esac
        tar -C "$build_deb_work/neg-$neg" -czf "$build_deb_work/neg-$neg.tar.gz" "v2ray-rs-0.24.0-rc.1-x86_64-linux"
        if PATH="$deb_stub_bin:$PATH" bash "$repo/scripts/build-deb.sh" \
            --tarball "$build_deb_work/neg-$neg.tar.gz" --version 0.24.0-rc.1 --out "$build_deb_work/out-$neg" \
            >"$build_deb_work/neg-$neg.log" 2>&1; then
            fail "build-deb-$neg: unexpectedly succeeded"
            deb_ok=0
        fi
    done
else
    fail "build-deb: cc or readelf unavailable for ELF fixture checks"
    deb_ok=0
fi
if [ "$deb_ok" -eq 1 ]; then
    pass "deb metadata and build-deb.sh"
fi

note "release PKGBUILD checksum stamping"
src_archive="$work/src-archive-1.2.3.tar.gz"
printf 'fixture source archive\n' >"$src_archive"
src_sha=$(sha256sum -b "$src_archive" | awk '{print $1}')

stamp_assets="$work/stamp-assets"
mkdir -p "$stamp_assets"
cp "$repo/pkg/archlinux/PKGBUILD" "$stamp_assets/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_assets/PKGBUILD-bin"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$tarball_sha" \
    >"$stamp_assets/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_assets/v2ray-rs-x86_64-linux.tar.gz"

stamp_bad="$work/stamp-bad"
mkdir -p "$stamp_bad"
cp "$repo/pkg/archlinux/PKGBUILD" "$stamp_bad/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_bad/PKGBUILD-bin"
printf 'not-a-digest\n' >"$stamp_bad/v2ray-rs-x86_64-linux.tar.gz.sha256"

stampbin="$work/stampbin"
mkdir -p "$stampbin"
cat >"$stampbin/curl" <<EOF
#!/bin/sh
url=""
out=""
while [ \$# -gt 0 ]; do
    case "\$1" in
        -o) out=\$2; shift 2 ;;
        -*) shift ;;
        *) url=\$1; shift ;;
    esac
done
[ -n "\$url" ] && [ -n "\$out" ] || exit 2
case "\$url" in
    *archive/v1.2.3.tar.gz) cp "$src_archive" "\$out" ;;
    *) exit 22 ;;
esac
EOF
chmod 0755 "$stampbin/curl"

if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_assets" \
    >"$work/stamp.log" 2>&1; then
    grep -q "sha256sums=('$src_sha')" "$stamp_assets/PKGBUILD" ||
        fail "pkgbuild-stamp: the source digest is missing"
    grep -q "sha256sums=('$tarball_sha')" "$stamp_assets/PKGBUILD-bin" ||
        fail "pkgbuild-stamp: the tarball digest is missing"
    if grep -q 'SKIP' "$stamp_assets/PKGBUILD" "$stamp_assets/PKGBUILD-bin"; then
        fail "pkgbuild-stamp: SKIP remains in a stamped PKGBUILD"
    fi
    pass "pkgbuild-stamp"
else
    fail "pkgbuild-stamp: stamping failed: $(tail -n 3 "$work/stamp.log" | tr '\n' ' ')"
fi

if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_bad" \
    >"$work/stamp-bad.log" 2>&1; then
    fail "pkgbuild-stamp-malformed: a malformed sidecar was accepted"
else
    grep -q "not 64 lowercase hex characters" "$work/stamp-bad.log" ||
        fail "pkgbuild-stamp-malformed: the failure reason is missing"
    grep -q 'SKIP' "$stamp_bad/PKGBUILD" "$stamp_bad/PKGBUILD-bin" ||
        fail "pkgbuild-stamp-malformed: files were modified before validation"
    pass "pkgbuild-stamp-malformed"
fi

stamp_stale="$work/stamp-stale"
mkdir -p "$stamp_stale"
cp "$repo/pkg/archlinux/PKGBUILD" "$stamp_stale/PKGBUILD"
sed "s/^sha256sums=('SKIP')/sha256sums=('$zeroes')/" \
    "$repo/pkg/archlinux/bin/PKGBUILD" >"$stamp_stale/PKGBUILD-bin"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$tarball_sha" \
    >"$stamp_stale/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_stale/v2ray-rs-x86_64-linux.tar.gz"
if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_stale" \
    >"$work/stamp-stale.log" 2>&1; then
    fail "pkgbuild-stamp-stale: a recipe without the SKIP placeholder was accepted"
else
    grep -q "PKGBUILD-bin" "$work/stamp-stale.log" ||
        fail "pkgbuild-stamp-stale: the failure does not name the stale file"
    grep -q 'SKIP' "$stamp_stale/PKGBUILD" ||
        fail "pkgbuild-stamp-stale: files were modified before validation"
    pass "pkgbuild-stamp-stale"
fi

stamp_bad_src="$work/stamp-bad-src"
mkdir -p "$stamp_bad_src"
sed "/^sha256sums=('SKIP')/d" "$repo/pkg/archlinux/PKGBUILD" \
    >"$stamp_bad_src/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_bad_src/PKGBUILD-bin"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$tarball_sha" \
    >"$stamp_bad_src/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_bad_src/v2ray-rs-x86_64-linux.tar.gz"
if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_bad_src" \
    >"$work/stamp-bad-src.log" 2>&1; then
    fail "stamp-bad-source-recipe-leaves-bin-untouched: a source recipe without SKIP was accepted"
else
    cmp -s "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_bad_src/PKGBUILD-bin" ||
        fail "stamp-bad-source-recipe-leaves-bin-untouched: PKGBUILD-bin was stamped before PKGBUILD validation"
    pass "stamp-bad-source-recipe-leaves-bin-untouched"
fi

stamp_tar_mismatch="$work/stamp-tar-mismatch"
mkdir -p "$stamp_tar_mismatch"
cp "$repo/pkg/archlinux/PKGBUILD" "$stamp_tar_mismatch/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_tar_mismatch/PKGBUILD-bin"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$zeroes" \
    >"$stamp_tar_mismatch/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_tar_mismatch/v2ray-rs-x86_64-linux.tar.gz"
if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_tar_mismatch" \
    >"$work/stamp-tar-mismatch.log" 2>&1; then
    fail "pkgbuild-stamp-tarball-mismatch: a mismatched staged tarball was accepted"
else
    grep -q "does not match" "$work/stamp-tar-mismatch.log" ||
        fail "pkgbuild-stamp-tarball-mismatch: the mismatch was not reported"
    grep -q 'SKIP' "$stamp_tar_mismatch/PKGBUILD" ||
        fail "pkgbuild-stamp-tarball-mismatch: PKGBUILD was modified before validation"
    grep -q 'SKIP' "$stamp_tar_mismatch/PKGBUILD-bin" ||
        fail "pkgbuild-stamp-tarball-mismatch: PKGBUILD-bin was modified before validation"
    pass "pkgbuild-stamp-tarball-mismatch"
fi

# A recipe carrying a second sha256sums= assignment must be rejected: the later
# assignment wins in makepkg, so one stamped line proves nothing.
stamp_dup="$work/stamp-dup"
mkdir -p "$stamp_dup"
cp "$repo/pkg/archlinux/PKGBUILD" "$stamp_dup/PKGBUILD"
{
    cat "$repo/pkg/archlinux/bin/PKGBUILD"
    printf "\nsha256sums=('%s')\n" "$tarball_sha"
} >"$stamp_dup/PKGBUILD-bin"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$tarball_sha" \
    >"$stamp_dup/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_dup/v2ray-rs-x86_64-linux.tar.gz"
if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_dup" \
    >"$work/stamp-dup.log" 2>&1; then
    fail "pkgbuild-stamp-duplicate-sums: a recipe with two sha256sums= assignments was accepted"
else
    grep -q "exactly one sha256sums=" "$work/stamp-dup.log" ||
        fail "pkgbuild-stamp-duplicate-sums: the duplicate assignment was not reported"
    grep -q 'SKIP' "$stamp_dup/PKGBUILD" ||
        fail "pkgbuild-stamp-duplicate-sums: PKGBUILD was modified before validation"
    grep -q "sha256sums=('SKIP')" "$stamp_dup/PKGBUILD-bin" ||
        fail "pkgbuild-stamp-duplicate-sums: PKGBUILD-bin was modified before validation"
    pass "pkgbuild-stamp-duplicate-sums"
fi

# A sidecar whose filename names another file must not make the staged tarball
# pass: the tarball is hashed directly and compared with the sidecar digest.
stamp_decoy="$work/stamp-decoy"
mkdir -p "$stamp_decoy"
cp "$repo/pkg/archlinux/PKGBUILD" "$stamp_decoy/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_decoy/PKGBUILD-bin"
printf 'decoy payload\n' >"$stamp_decoy/decoy.txt"
decoy_sha=$(sha256sum "$stamp_decoy/decoy.txt" | awk '{print $1}')
printf '%s  decoy.txt\n' "$decoy_sha" \
    >"$stamp_decoy/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_decoy/v2ray-rs-x86_64-linux.tar.gz"
if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_decoy" \
    >"$work/stamp-decoy.log" 2>&1; then
    fail "pkgbuild-stamp-sidecar-decoy: a sidecar naming another file was accepted"
else
    grep -q "does not match" "$work/stamp-decoy.log" ||
        fail "pkgbuild-stamp-sidecar-decoy: the mismatch was not reported"
    grep -q 'SKIP' "$stamp_decoy/PKGBUILD" "$stamp_decoy/PKGBUILD-bin" ||
        fail "pkgbuild-stamp-sidecar-decoy: files were modified before validation"
    if grep -q "sha256sums=('$decoy_sha')" "$stamp_decoy/PKGBUILD-bin"; then
        fail "pkgbuild-stamp-sidecar-decoy: the decoy digest was stamped"
    fi
    pass "pkgbuild-stamp-sidecar-decoy"
fi

# --- version-aware runtime dependency checks -------------------------------

note "version-aware runtime dependency checks"
rt_gpui_ok="$work/rt-gpui-ok"
rt_gpui_miss="$work/rt-gpui-miss"
mkdir -p "$rt_gpui_ok" "$rt_gpui_miss"
for cmd in sh uname mktemp tar gzip install rm awk grep sed tr cat id chmod find dirname sha256sum curl cmp; do
    real=$(type -P "$cmd" 2>/dev/null || true)
    if [ -n "$real" ]; then
        ln -sf "$real" "$rt_gpui_ok/$cmd"
        ln -sf "$real" "$rt_gpui_miss/$cmd"
    fi
done
add_systemctl_stub "$rt_gpui_ok"
add_systemctl_stub "$rt_gpui_miss"

cat >"$rt_gpui_ok/ldconfig" <<'EOF'
#!/bin/sh
cat <<'OUT'
	libxcb.so.1 (libc6,x86-64) => /usr/lib/libxcb.so.1
	libxkbcommon.so.0 (libc6,x86-64) => /usr/lib/libxkbcommon.so.0
	libxkbcommon-x11.so.0 (libc6,x86-64) => /usr/lib/libxkbcommon-x11.so.0
OUT
EOF
chmod 0755 "$rt_gpui_ok/ldconfig"

cat >"$rt_gpui_miss/ldconfig" <<'EOF'
#!/bin/sh
echo ""
EOF
chmod 0755 "$rt_gpui_miss/ldconfig"

# A GTK-era host: ldconfig reports GTK4/libadwaita but no GPUI libraries.
rt_gtk_ok="$work/rt-gtk-ok"
mkdir -p "$rt_gtk_ok"
for cmd in sh uname mktemp tar gzip install rm awk grep sed tr cat id chmod find dirname sha256sum curl cmp; do
    real=$(type -P "$cmd" 2>/dev/null || true)
    if [ -n "$real" ]; then
        ln -sf "$real" "$rt_gtk_ok/$cmd"
    fi
done
add_systemctl_stub "$rt_gtk_ok"

cat >"$rt_gtk_ok/ldconfig" <<'EOF'
#!/bin/sh
cat <<'OUT'
	libgtk-4.so.1 (libc6,x86-64) => /usr/lib/libgtk-4.so.1
	libadwaita-1.so.0 (libc6,x86-64) => /usr/lib/libadwaita-1.so.0
OUT
EOF
chmod 0755 "$rt_gtk_ok/ldconfig"

# GPUI release (> 0.22.1) succeeds on a host with libxcb + libxkbcommon and zero GTK.
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-gpui-ok" \
    V2RAY_RS_VERSION=0.23.0 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gpui_ok" \
    sh "$tar_installer" >"$work/tar-gpui-ok.log" 2>&1; then
    [ -x "$work/p-tar-gpui-ok/bin/v2ray-rs" ] || fail "tar-gpui-runtime-ok: binary missing"
    pass "tar-gpui-runtime-ok"
else
    fail "tar-gpui-runtime-ok: installer failed: $(tail -n 3 "$work/tar-gpui-ok.log" | tr '\n' ' ')"
fi

# GPUI release (> 0.22.1) fails cleanly and leaves prefix untouched when libxcb/xkbcommon missing.
seed_prefix "$work/p-tar-gpui-miss"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-gpui-miss" \
    V2RAY_RS_VERSION=0.23.0 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gpui_miss" \
    sh "$tar_installer" >"$work/tar-gpui-miss.log" 2>&1; then
    fail "tar-gpui-runtime-missing: installer succeeded without GPUI runtime libs"
else
    grep -q "libxcb.so.1" "$work/tar-gpui-miss.log" ||
        fail "tar-gpui-runtime-missing: missing libxcb.so.1 not reported"
    grep -q "libxkbcommon-x11.so.0" "$work/tar-gpui-miss.log" ||
        fail "tar-gpui-runtime-missing: missing libxkbcommon-x11.so.0 not reported"
    assert_untouched "$work/p-tar-gpui-miss" "tar-gpui-runtime-missing"
    pass "tar-gpui-runtime-missing"
fi

# Historical GTK release (<= 0.22.1) still requires GTK4 + libadwaita and leaves prefix untouched.
seed_prefix "$work/p-tar-gtk-miss"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-gtk-miss" \
    V2RAY_RS_VERSION=0.22.1 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gpui_ok" \
    sh "$tar_installer" >"$work/tar-gtk-miss.log" 2>&1; then
    fail "tar-gtk-historical-missing: historical GTK release succeeded without GTK"
else
    grep -q "gtk4" "$work/tar-gtk-miss.log" ||
        fail "tar-gtk-historical-missing: missing gtk4 not reported"
    grep -q "libadwaita" "$work/tar-gtk-miss.log" ||
        fail "tar-gtk-historical-missing: missing libadwaita not reported"
    assert_untouched "$work/p-tar-gtk-miss" "tar-gtk-historical-missing"
    pass "tar-gtk-historical-missing"
fi

# Unpinned installs (latest) select the GPUI runtime without an override: the
# repo installer carries no version pin, so libxcb + libxkbcommon must pass.
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-gpui-unpinned" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gpui_ok" \
    sh "$tar_installer" >"$work/tar-gpui-unpinned.log" 2>&1; then
    [ -x "$work/p-tar-gpui-unpinned/bin/v2ray-rs" ] ||
        fail "tar-gpui-unpinned-ok: binary missing"
    pass "tar-gpui-unpinned-ok"
else
    fail "tar-gpui-unpinned-ok: installer failed: $(tail -n 3 "$work/tar-gpui-unpinned.log" | tr '\n' ' ')"
fi

seed_prefix "$work/p-tar-gpui-unpinned-miss"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-gpui-unpinned-miss" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gpui_miss" \
    sh "$tar_installer" >"$work/tar-gpui-unpinned-miss.log" 2>&1; then
    fail "tar-gpui-unpinned-missing: installer succeeded without GPUI runtime libs"
else
    grep -q "libxcb.so.1" "$work/tar-gpui-unpinned-miss.log" ||
        fail "tar-gpui-unpinned-missing: missing libxcb.so.1 not reported"
    assert_untouched "$work/p-tar-gpui-unpinned-miss" "tar-gpui-unpinned-missing"
    pass "tar-gpui-unpinned-missing"
fi

# A generated rehearsal installer pins 0.22.1 but, with no override, must use
# the GPUI check the post-promotion release actually ships.
promotion_installer="$work/install-promotion.sh"
bash "$repo/scripts/gen-installer.sh" 0.22.1 "$tarball" "$deb_fixture" "$promotion_installer" >/dev/null ||
    fail "gen-installer-promotion failed"

if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-promo-unpinned" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gpui_ok" \
    sh "$promotion_installer" >"$work/tar-promo-unpinned.log" 2>&1; then
    [ -x "$work/p-tar-promo-unpinned/bin/v2ray-rs" ] ||
        fail "tar-promotion-unpinned-gpui: binary missing"
    pass "tar-promotion-unpinned-gpui"
else
    fail "tar-promotion-unpinned-gpui: installer failed: $(tail -n 3 "$work/tar-promo-unpinned.log" | tr '\n' ' ')"
fi

# The same generated installer with a V2RAY_RS_VERSION=0.22.1 override selects
# the GTK-era release: the GTK check must apply even to a baked-pin installer,
# and a prefix with only GPUI libraries must stay untouched.
seed_prefix "$work/p-tar-promo-gtk"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-promo-gtk" \
    V2RAY_RS_VERSION=0.22.1 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gpui_ok" \
    sh "$promotion_installer" >"$work/tar-promo-gtk.log" 2>&1; then
    fail "tar-promotion-override-gtk: 0.22.1 override skipped the GTK check"
else
    grep -q "gtk4" "$work/tar-promo-gtk.log" ||
        fail "tar-promotion-override-gtk: missing gtk4 not reported"
    assert_untouched "$work/p-tar-promo-gtk" "tar-promotion-override-gtk"
    pass "tar-promotion-override-gtk"
fi

# And when the GTK-era libraries are present, the same override installs.
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-promo-gtk-ok" \
    V2RAY_RS_VERSION=0.22.1 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gtk_ok" \
    sh "$promotion_installer" >"$work/tar-promo-gtk-ok.log" 2>&1; then
    [ -x "$work/p-tar-promo-gtk-ok/bin/v2ray-rs" ] ||
        fail "tar-promotion-override-gtk-ok: binary missing"
    pass "tar-promotion-override-gtk-ok"
else
    fail "tar-promotion-override-gtk-ok: installer failed: $(tail -n 3 "$work/tar-promo-gtk-ok.log" | tr '\n' ' ')"
fi

# A tagged version selects the GPUI check instead of falling into GTK.
seed_prefix "$work/p-tar-vprefix-miss"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-vprefix-miss" \
    V2RAY_RS_VERSION=v0.23.0 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gpui_miss" \
    sh "$tar_installer" >"$work/tar-vprefix-miss.log" 2>&1; then
    fail "tar-version-v-prefix-selects-gpui-check: installer succeeded without GPUI runtime libs"
else
    grep -q "libxcb.so.1" "$work/tar-vprefix-miss.log" ||
        fail "tar-version-v-prefix-selects-gpui-check: missing libxcb.so.1 not reported"
    assert_untouched "$work/p-tar-vprefix-miss" "tar-version-v-prefix-selects-gpui-check"
    pass "tar-version-v-prefix-selects-gpui-check"
fi

# A host with pkg-config but no GTK development metadata falls back to ldconfig.
rt_gtk_nopc="$work/rt-gtk-nopc"
cp -R "$rt_gtk_ok" "$rt_gtk_nopc"
cat >"$rt_gtk_nopc/pkg-config" <<'EOF'
#!/bin/sh
exit 1
EOF
chmod 0755 "$rt_gtk_nopc/pkg-config"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-gtk-nopc" \
    V2RAY_RS_VERSION=0.22.1 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gtk_nopc" \
    sh "$tar_installer" >"$work/tar-gtk-nopc.log" 2>&1; then
    [ -x "$work/p-tar-gtk-nopc/bin/v2ray-rs" ] ||
        fail "tar-gtk-runtime-without-dev-metadata: binary missing"
    pass "tar-gtk-runtime-without-dev-metadata"
else
    fail "tar-gtk-runtime-without-dev-metadata: installer failed: $(tail -n 3 "$work/tar-gtk-nopc.log" | tr '\n' ' ')"
fi

# Too-old GTK development metadata must fail even when libadwaita is present
# only as a runtime library reported by ldconfig.
rt_gtk_old="$work/rt-gtk-old-metadata"
cp -R "$rt_gtk_ok" "$rt_gtk_old"
cat >"$rt_gtk_old/pkg-config" <<'EOF'
#!/bin/sh
case "$1" in
    --exists)
        [ "$2" = gtk4 ] && exit 0
        exit 1
        ;;
    --atleast-version=*)
        exit 1
        ;;
esac
exit 1
EOF
chmod 0755 "$rt_gtk_old/pkg-config"
seed_prefix "$work/p-tar-gtk-old"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-gtk-old" \
    V2RAY_RS_VERSION=0.22.1 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gtk_old" \
    sh "$tar_installer" >"$work/tar-gtk-old.log" 2>&1; then
    fail "tar-gtk-old-metadata-runtime-adwaita: installer succeeded with too-old gtk4 metadata"
else
    grep -q "gtk4>=4.18" "$work/tar-gtk-old.log" ||
        fail "tar-gtk-old-metadata-runtime-adwaita: missing gtk4>=4.18 not reported"
    assert_untouched "$work/p-tar-gtk-old" "tar-gtk-old-metadata-runtime-adwaita"
    pass "tar-gtk-old-metadata-runtime-adwaita"
fi

# Too-old libadwaita development metadata must fail even when GTK is present
# only as a runtime library reported by ldconfig.
rt_adw_old="$work/rt-adw-old-metadata"
cp -R "$rt_gtk_ok" "$rt_adw_old"
cat >"$rt_adw_old/pkg-config" <<'EOF'
#!/bin/sh
case "$1" in
    --exists)
        [ "$2" = libadwaita-1 ] && exit 0
        exit 1
        ;;
    --atleast-version=*)
        exit 1
        ;;
esac
exit 1
EOF
chmod 0755 "$rt_adw_old/pkg-config"
seed_prefix "$work/p-tar-adw-old"
: >"$marker"
if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-adw-old" \
    V2RAY_RS_VERSION=0.22.1 \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
    V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_adw_old" \
    sh "$tar_installer" >"$work/tar-adw-old.log" 2>&1; then
    fail "tar-adwaita-old-metadata-runtime-gtk: installer succeeded with too-old libadwaita metadata"
else
    grep -q "libadwaita>=1.7" "$work/tar-adw-old.log" ||
        fail "tar-adwaita-old-metadata-runtime-gtk: missing libadwaita>=1.7 not reported"
    assert_untouched "$work/p-tar-adw-old" "tar-adwaita-old-metadata-runtime-gtk"
    pass "tar-adwaita-old-metadata-runtime-gtk"
fi

# Real pkgconf resolves --exists through Requires, so an old libadwaita .pc
# whose gtk4 dependency is missing must still fail on its own Version.
rt_gtk_pcdep="$work/rt-gtk-pkgdep"
cp -R "$rt_gtk_ok" "$rt_gtk_pcdep"
real_pkg_config=$(type -P pkg-config 2>/dev/null || true)
if [ -n "$real_pkg_config" ]; then
    ln -s "$real_pkg_config" "$rt_gtk_pcdep/pkg-config"
    mkdir -p "$work/rt-gtk-pkgdep-pc"
    cat >"$work/rt-gtk-pkgdep-pc/libadwaita-1.pc" <<'EOF'
prefix=/usr
Name: libadwaita-1
Description: libadwaita
Version: 1.6.0
Requires: gtk4 >= 4.10
Libs: -L${libdir} -ladwaita-1
Cflags: -I${includedir}
EOF
    seed_prefix "$work/p-tar-pcdep"
    : >"$marker"
    if env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$work/p-tar-pcdep" \
        V2RAY_RS_VERSION=0.22.1 \
        V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
        V2RAY_RS_NO_MODIFY_PATH=1 PATH="$rt_gtk_pcdep" \
        PKG_CONFIG_PATH="$work/rt-gtk-pkgdep-pc" \
        PKG_CONFIG_LIBDIR="$work/no-pc-libdir" \
        sh "$tar_installer" >"$work/tar-pcdep.log" 2>&1; then
        fail "tar-gtk-pkgconf-old-metadata: installer succeeded with too-old libadwaita metadata"
    else
        grep -q "libadwaita>=1.7" "$work/tar-pcdep.log" ||
            fail "tar-gtk-pkgconf-old-metadata: missing libadwaita>=1.7 not reported"
        assert_untouched "$work/p-tar-pcdep" "tar-gtk-pkgconf-old-metadata"
        pass "tar-gtk-pkgconf-old-metadata"
    fi
fi

# --- release workflow publication gating -------------------------------------

note "release workflow publication gating"
release_workflow="$repo/.github/workflows/release.yml"
workflow_job_block() {
    awk -v job="$1" '
        $0 ~ "^  " job ":([[:space:]]|$)" { in_job = 1; next }
        in_job && /^  [A-Za-z_-]+:/ { in_job = 0 }
        in_job { print }
    ' "$release_workflow"
}
# Collapse shell line continuations so one multi-line command is one line.
join_continuations() {
    awk '
        /\\$/ { sub(/[ \t]*\\$/, ""); acc = acc $0 " "; next }
        { line = acc $0; acc = ""; gsub(/[ \t]+/, " ", line); print line }
        END { if (acc != "") { gsub(/[ \t]+/, " ", acc); print acc } }
    '
}
if [ -f "$release_workflow" ]; then
    release_block=$(workflow_job_block release)
    needs_line=$(printf '%s\n' "$release_block" | sed -n 's/^ *needs: *//p')
    case "$needs_line" in
        "[quality, qualification, tarball, tarball-smoke, deb-smoke, appimage, appimage-smoke, arch-packages, services]") ;;
        *) fail "release-gating: release needs '$needs_line', expected all nine gates" ;;
    esac
    grep -Fq 'name: deb' <<<"$release_block" ||
        fail "release-gating: release job does not download deb artifact"
    grep -Fq "GLIBC_MAX: '2.36'" "$release_workflow" ||
        fail "release-gating: GLIBC_MAX is not set to '2.36'"
    tarball_block=$(workflow_job_block tarball)
    grep -Fq 'container: debian:bookworm' <<<"$tarball_block" ||
        fail "release-gating: tarball does not build on debian:bookworm"
    grep -Fq 'prefix-key: v1-bookworm' <<<"$tarball_block" ||
        fail "release-gating: tarball rust-cache missing prefix-key: v1-bookworm"
    grep -Fq 'scripts/build-deb.sh' <<<"$tarball_block" ||
        fail "release-gating: tarball does not call scripts/build-deb.sh"
    tarball_smoke_block=$(workflow_job_block tarball-smoke)
    grep -Fq 'container: debian:bookworm' <<<"$tarball_smoke_block" ||
        fail "release-gating: tarball-smoke does not run on debian:bookworm"
    appimage_build_block=$(workflow_job_block appimage)
    grep -Fq 'container: debian:bookworm' <<<"$appimage_build_block" ||
        fail "release-gating: appimage does not build on debian:bookworm"
    grep -Fq 'libfuse2 ' <<<"$appimage_build_block" ||
        fail "release-gating: appimage does not install libfuse2"
    deb_smoke_block=$(workflow_job_block deb-smoke)
    for needle in \
        'needs: tarball' \
        'fail-fast: false' \
        'debian:bookworm' \
        'debian:trixie' \
        'ubuntu:24.04' \
        'ubuntu:26.04' \
        'DEB_SHA256' \
        'sh install.sh --deb' \
        '--backend x11' \
        '--backend wayland' \
        'test-sysv-init.sh' \
        'Privilege cleanup verified' \
        'apt-get purge -y v2ray-rs'; do
        grep -Fq -- "$needle" <<<"$deb_smoke_block" ||
            fail "release-gating: deb-smoke missing '$needle'"
    done
    grep -Fq "if: startsWith(github.ref, 'refs/tags/')" <<<"$release_block" ||
        fail "release-gating: release job is not tag-gated"
    aur_block=$(workflow_job_block aur)
    grep -Fq "needs: release" <<<"$aur_block" ||
        fail "release-gating: aur does not need release"
    grep -Fq "if: startsWith(github.ref, 'refs/tags/')" <<<"$aur_block" ||
        fail "release-gating: aur job is not tag-gated"
    arch_block=$(workflow_job_block arch-packages)
    grep -Fq "needs: tarball" <<<"$arch_block" ||
        fail "release-gating: arch-packages does not need tarball"
    services_block=$(workflow_job_block services)
    grep -Fq 'V2RAY_RS_SERVICE_SMOKE=1' <<<"$services_block" ||
        fail "release-gating: services does not run the systemd service smoke"
    grep -Fq 'scripts/test-services.sh' <<<"$services_block" ||
        fail "release-gating: services does not run scripts/test-services.sh"
    appimage_block=$(workflow_job_block appimage-smoke)
    grep -Fq 'sh install-appimage.sh' <<<"$appimage_block" ||
        fail "release-gating: appimage-smoke does not install through install-appimage.sh"
    # The smoke invocation spans several lines, so match the joined command.
    appimage_wayland=$(printf '%s\n' "$appimage_block" | join_continuations |
        grep -F -- '--backend wayland' || true)
    grep -Fq 'smoke-gpui-package.sh --bin "$prefix/bin/v2ray-rs.AppImage"' <<<"$appimage_wayland" ||
        fail "release-gating: appimage-smoke does not smoke the installed AppImage on wayland"
    grep -Eq -- '--ctl "[^"]+"' <<<"$appimage_wayland" ||
        fail "release-gating: appimage-smoke wayland smoke does not pass --ctl"
    arch_smokes=$(printf '%s\n' "$arch_block" | join_continuations |
        grep -Fc 'smoke-gpui-package.sh --bin /usr/bin/v2ray-rs --ctl /usr/bin/v2ray-rsctl --backend x11' || true)
    if [ "$arch_smokes" -ne 2 ]; then
        fail "release-gating: arch-packages must smoke both installed packages on x11 with --ctl, got $arch_smokes"
    fi
    if grep -q 'gpui-candidate' "$release_workflow"; then
        fail "release-gating: gpui-candidate jobs remain in release.yml"
    fi
    aur_workflow="$repo/.github/workflows/aur-publish.yml"
    if [ -f "$aur_workflow" ]; then
        aur_triggers=$(awk '
            /^on:/ { in_on = 1; next }
            in_on && /^[^ ]/ { exit }
            in_on && /^  [A-Za-z_-]+:/ { sub(/:$/, "", $1); print $1 }
        ' "$aur_workflow" | tr '\n' ' ')
        aur_triggers=${aur_triggers% }
        if [ "$aur_triggers" != "workflow_call" ]; then
            fail "release-gating: the AUR workflow must only be callable, got: $aur_triggers"
        fi
    else
        fail "release-gating: .github/workflows/aur-publish.yml is missing"
    fi
    pass "release-gating"
else
    fail "release-gating: .github/workflows/release.yml is missing"
fi

# --- CI backend geodata ------------------------------------------------------

# xray loads `geoip:` and `geosite:` rules from geoip.dat and geosite.dat beside
# its executable or under the system share directories. ci.yml installs no xray
# package, so each xray it unpacks needs both files beside the binary.
note "CI backend geodata layout"
ci_workflow="$repo/.github/workflows/ci.yml"
if [ -f "$ci_workflow" ]; then
    xray_dirs=$(sed -n 's#^[[:space:]]*unzip -p [^ ]*\.zip xray > \([^ ]*\)/xray[[:space:]]*$#\1#p' "$ci_workflow")
    ci_geodata_ok=1
    if [ -z "$xray_dirs" ]; then
        fail "ci-geodata: ci.yml installs no xray through 'unzip -p <archive>.zip xray > <dir>/xray'"
        ci_geodata_ok=0
    fi
    for xray_dir in $xray_dirs; do
        for dat in geoip.dat geosite.dat; do
            grep -Eq "^[^#]*[[:space:]]$xray_dir/$dat[[:space:]]*$" "$ci_workflow" && continue
            fail "ci-geodata: $xray_dir/xray finds no $dat: nothing installs $xray_dir/$dat"
            ci_geodata_ok=0
        done
    done
    if [ "$ci_geodata_ok" -eq 1 ]; then
        pass "ci-geodata"
    fi
else
    fail "ci-geodata: .github/workflows/ci.yml is missing"
fi

# --- installer escaping, prefix validation, traps, and piped LICENSE -------

note "installer escaping, prefix validation, traps, and piped LICENSE"

check_setup_path_escape() {
    local label=$1 script=$2 url=$3 extra_path=$4 prefix=$5 test_home=$6 pwn=$7
    local log="$work/$label.log"
    mkdir -p "$test_home/.config/fish"
    rm -f "$pwn"
    if ! env HOME="$test_home" ZDOTDIR="$test_home" \
        XDG_CONFIG_HOME="$test_home/.config" XDG_DATA_HOME="$test_home/.local/share" \
        V2RAY_RS_INSTALL_DIR="$prefix" V2RAY_RS_DOWNLOAD_URL="$url" \
        V2RAY_RS_NO_MODIFY_PATH=0 PATH="$extra_path" \
        sh "$script" >"$log" 2>&1; then
        fail "$label: installer failed: $(tail -n 3 "$log" | tr '\n' ' ')"
        return
    fi
    [ ! -e "$pwn" ] || fail "$label: command substitution ran during install"
    local rc_lines
    rc_lines=$(wc -l <"$test_home/.profile")
    # Re-run to verify add_source_line idempotency.
    if ! env HOME="$test_home" ZDOTDIR="$test_home" \
        XDG_CONFIG_HOME="$test_home/.config" XDG_DATA_HOME="$test_home/.local/share" \
        V2RAY_RS_INSTALL_DIR="$prefix" V2RAY_RS_DOWNLOAD_URL="$url" \
        V2RAY_RS_NO_MODIFY_PATH=0 PATH="$extra_path" \
        sh "$script" >>"$log" 2>&1; then
        fail "$label: repeat install failed"
        return
    fi
    [ "$(wc -l <"$test_home/.profile")" -eq "$rc_lines" ] ||
        fail "$label: repeat install duplicated .profile line"
    [ ! -e "$pwn" ] || fail "$label: command substitution ran on repeat install"

    local sh_out
    sh_out=$(env -i HOME="$test_home" PATH=/usr/bin:/bin \
        sh -c '. "$1/.profile"; . "$1/.profile"; printf "%s" "$PATH"' _ "$test_home") || {
        fail "$label: sourcing .profile in sh failed"
        return
    }
    [ ! -e "$pwn" ] || fail "$label: command substitution ran when sourcing .profile in sh"
    [ "$sh_out" = "$prefix/bin:/usr/bin:/bin" ] ||
        fail "$label: sh PATH was '$sh_out', expected '$prefix/bin:/usr/bin:/bin'"

    local bash_out
    bash_out=$(env -i HOME="$test_home" PATH=/usr/bin:/bin \
        bash -c '. "$1/.profile"; printf "%s" "$PATH"' _ "$test_home") || {
        fail "$label: sourcing .profile in bash failed"
        return
    }
    [ ! -e "$pwn" ] || fail "$label: command substitution ran when sourcing .profile in bash"
    [ "$bash_out" = "$prefix/bin:/usr/bin:/bin" ] ||
        fail "$label: bash PATH was '$bash_out', expected '$prefix/bin:/usr/bin:/bin'"

    if type -P fish >/dev/null 2>&1; then
        local fish_out
        fish_out=$(env -i HOME="$test_home" \
            XDG_CONFIG_HOME="$test_home/.config" XDG_DATA_HOME="$test_home/.local/share" \
            PATH=/usr/bin:/bin \
            fish -c 'source "$argv[1]"; source "$argv[1]"; test "$PATH[1]" = "$argv[2]"; and test "$PATH[2]" = "/usr/bin"; and printf ok' \
            -- "$test_home/.config/fish/conf.d/v2ray-rs.fish" "$prefix/bin") || {
            fail "$label: sourcing conf.d/v2ray-rs.fish in fish failed or mismatched PATH"
            return
        }
        [ ! -e "$pwn" ] || fail "$label: command substitution ran when sourcing fish config"
        [ "$fish_out" = "ok" ] || fail "$label: fish PATH check returned '$fish_out'"
    fi
    pass "$label"
}

pwn_marker="$work/pwned"
esc_home_tar="$work/home-esc-tar"
esc_home_app="$work/home-esc-app"
esc_ext_home_tar="$work/home-ext-tar"
esc_ext_home_app="$work/home-ext-app"
esc_suffix="sub \"q\" \$novar \$(touch $pwn_marker) \`touch $pwn_marker\` \\end"
check_setup_path_escape "tar-setup-path-escape-home" "$tar_installer" \
    "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" "$rt_gpui_ok:$PATH" \
    "$esc_home_tar/$esc_suffix" "$esc_home_tar" "$pwn_marker"
check_setup_path_escape "tar-setup-path-escape-abs" "$tar_installer" \
    "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" "$rt_gpui_ok:$PATH" \
    "$work/ext-tar-$esc_suffix" "$esc_ext_home_tar" "$pwn_marker"
check_setup_path_escape "appimage-setup-path-escape-home" "$appimage_installer" \
    "file://$fixtures/v2ray-rs-x86_64.AppImage" "$PATH" \
    "$esc_home_app/$esc_suffix" "$esc_home_app" "$pwn_marker"
check_setup_path_escape "appimage-setup-path-escape-abs" "$appimage_installer" \
    "file://$fixtures/v2ray-rs-x86_64.AppImage" "$PATH" \
    "$work/ext-app-$esc_suffix" "$esc_ext_home_app" "$pwn_marker"

# Relative V2RAY_RS_INSTALL_DIR must be refused by both installers.
for pair in "tar:$tar_installer:file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" \
            "appimage:$appimage_installer:file://$fixtures/v2ray-rs-x86_64.AppImage"; do
    kind=${pair%%:*}
    rest=${pair#*:}
    script=${rest%%:*}
    url=${rest#*:}
    rel_cwd="$work/rel-$kind"
    mkdir -p "$rel_cwd"
    if (cd "$rel_cwd" && env HOME="$work/home" V2RAY_RS_INSTALL_DIR="rel-prefix" \
        V2RAY_RS_DOWNLOAD_URL="$url" V2RAY_RS_NO_MODIFY_PATH=1 \
        sh "$script" >"$work/rel-$kind.log" 2>&1); then
        fail "$kind-relative-prefix: relative prefix was accepted"
    else
        grep -q "absolute path" "$work/rel-$kind.log" ||
            fail "$kind-relative-prefix: error did not require absolute path"
        [ ! -e "$rel_cwd/rel-prefix" ] ||
            fail "$kind-relative-prefix: relative prefix directory was created"
        pass "$kind-relative-prefix"
    fi
done

# Signal traps must clean up temp dir and exit with 130 (INT) / 143 (TERM).
slowbin="$work/slowbin"
mkdir -p "$slowbin"
cat >"$slowbin/curl" <<'EOF'
#!/bin/sh
sleep 30
EOF
chmod 0755 "$slowbin/curl"

check_signal_trap() {
    local label=$1 script=$2 url=$3 extra_path=$4 sig_name=$5 want_rc=$6
    local sigtmp="$work/sigtmp-$label"
    mkdir -p "$sigtmp"
    if python3 - "$script" "$url" "$extra_path" "$work/home" "$work/p-$label" "$sigtmp" "$sig_name" "$want_rc" <<'PY'; then
import os, signal, subprocess, sys, time
script, url, path, home, prefix, sigtmp, sig_name, want_rc = sys.argv[1:]
want_rc = int(want_rc)
sig = getattr(signal, sig_name)
env = dict(os.environ, HOME=home, V2RAY_RS_INSTALL_DIR=prefix,
           V2RAY_RS_DOWNLOAD_URL=url, V2RAY_RS_NO_MODIFY_PATH="1",
           PATH=path, TMPDIR=sigtmp)
proc = subprocess.Popen(["sh", script], env=env,
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                        start_new_session=True)
try:
    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline and not os.listdir(sigtmp):
        if proc.poll() is not None:
            raise SystemExit(f"exited early with {proc.returncode}")
        time.sleep(0.05)
    if not os.listdir(sigtmp):
        raise SystemExit("temp dir never appeared")
    os.killpg(proc.pid, sig)
    rc = proc.wait(timeout=10)
    if rc != want_rc:
        raise SystemExit(f"got exit {rc}, want {want_rc}")
    leftover = os.listdir(sigtmp)
    if leftover:
        raise SystemExit(f"temp dirs leaked: {leftover}")
finally:
    if proc.poll() is None:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()
PY
        pass "$label"
    else
        fail "$label: signal trap check failed"
    fi
}

check_signal_trap "tar-trap-term" "$tar_installer" \
    "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" "$slowbin:$rt_gpui_ok:$PATH" SIGTERM 143
check_signal_trap "tar-trap-int" "$tar_installer" \
    "file://$fixtures/v2ray-rs-x86_64-linux.tar.gz" "$slowbin:$rt_gpui_ok:$PATH" SIGINT 130
check_signal_trap "appimage-trap-term" "$appimage_installer" \
    "file://$fixtures/v2ray-rs-x86_64.AppImage" "$slowbin:$PATH" SIGTERM 143
check_signal_trap "appimage-trap-int" "$appimage_installer" \
    "file://$fixtures/v2ray-rs-x86_64.AppImage" "$slowbin:$PATH" SIGINT 130

# Piped install-appimage.sh must not copy an unrelated CWD LICENSE.
decoy_dir="$work/decoy-cwd/sub"
mkdir -p "$decoy_dir"
printf 'other project license\n' >"$work/decoy-cwd/LICENSE"
printf 'other subdir license\n' >"$decoy_dir/LICENSE"
p_piped="$work/p-app-piped"
if (cd "$decoy_dir" && env HOME="$work/home" V2RAY_RS_INSTALL_DIR="$p_piped" \
    V2RAY_RS_DOWNLOAD_URL="file://$fixtures/v2ray-rs-x86_64.AppImage" \
    V2RAY_RS_NO_MODIFY_PATH=1 sh <"$appimage_installer" >"$work/app-piped.log" 2>&1); then
    if [ -e "$p_piped/share/licenses/v2ray-rs/LICENSE" ]; then
        fail "appimage-piped-license-guard: copied unrelated CWD LICENSE"
    else
        pass "appimage-piped-license-guard"
    fi
else
    fail "appimage-piped-license-guard: piped install failed: $(tail -n 3 "$work/app-piped.log" | tr '\n' ' ')"
fi

# --- stamp-release-pkgbuilds.sh failure, atomicity, and space paths --------

note "stamp-release-pkgbuilds.sh hardening"
stamp_sha_fail="$work/stamp-sha-fail"
mkdir -p "$stamp_sha_fail"
cp "$repo/pkg/archlinux/PKGBUILD" "$stamp_sha_fail/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_sha_fail/PKGBUILD-bin"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$tarball_sha" \
    >"$stamp_sha_fail/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_sha_fail/v2ray-rs-x86_64-linux.tar.gz"
if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$failbin:$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_sha_fail" \
    >"$work/stamp-sha-fail.log" 2>&1; then
    fail "pkgbuild-stamp-sha256sum-fails: failed sha256sum was accepted"
else
    grep -q "sha256sum failed" "$work/stamp-sha-fail.log" ||
        fail "pkgbuild-stamp-sha256sum-fails: missing sha256sum failure diagnostic"
    cmp -s "$repo/pkg/archlinux/PKGBUILD" "$stamp_sha_fail/PKGBUILD" ||
        fail "pkgbuild-stamp-sha256sum-fails: PKGBUILD modified"
    cmp -s "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_sha_fail/PKGBUILD-bin" ||
        fail "pkgbuild-stamp-sha256sum-fails: PKGBUILD-bin modified"
    pass "pkgbuild-stamp-sha256sum-fails"
fi

stamp_second_fail="$work/stamp-second-fail"
mkdir -p "$stamp_second_fail"
{
    cat "$repo/pkg/archlinux/PKGBUILD"
    printf '\n# stray SKIP marker\n'
} >"$stamp_second_fail/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_second_fail/PKGBUILD-bin"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$tarball_sha" \
    >"$stamp_second_fail/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_second_fail/v2ray-rs-x86_64-linux.tar.gz"
if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_second_fail" \
    >"$work/stamp-second-fail.log" 2>&1; then
    fail "pkgbuild-stamp-second-fail: stray SKIP in PKGBUILD was accepted"
else
    cmp -s "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_second_fail/PKGBUILD-bin" ||
        fail "pkgbuild-stamp-second-fail: PKGBUILD-bin was mutated before PKGBUILD passed"
    if find "$stamp_second_fail" -maxdepth 1 -name '.PKGBUILD*' | grep -q .; then
        fail "pkgbuild-stamp-second-fail: staged temp file left behind"
    fi
    pass "pkgbuild-stamp-second-fail"
fi

stamp_spaces="$work/stamp assets"
mkdir -p "$stamp_spaces"
cp "$repo/pkg/archlinux/PKGBUILD" "$stamp_spaces/PKGBUILD"
cp "$repo/pkg/archlinux/bin/PKGBUILD" "$stamp_spaces/PKGBUILD-bin"
printf '%s  v2ray-rs-x86_64-linux.tar.gz\n' "$tarball_sha" \
    >"$stamp_spaces/v2ray-rs-x86_64-linux.tar.gz.sha256"
cp "$tarball" "$stamp_spaces/v2ray-rs-x86_64-linux.tar.gz"
if env GITHUB_REPOSITORY=victorzhuk/v2ray-rs GITHUB_REF_NAME=v1.2.3 \
    PATH="$stampbin:$PATH" TMPDIR="$work" \
    sh "$repo/scripts/stamp-release-pkgbuilds.sh" "$stamp_spaces" \
    >"$work/stamp-spaces.log" 2>&1; then
    [ "$(stat -c %a "$stamp_spaces/PKGBUILD")" = 644 ] ||
        fail "pkgbuild-stamp-spaces: PKGBUILD mode is not 644"
    [ "$(stat -c %a "$stamp_spaces/PKGBUILD-bin")" = 644 ] ||
        fail "pkgbuild-stamp-spaces: PKGBUILD-bin mode is not 644"
    if find "$stamp_spaces" -maxdepth 1 -name '.PKGBUILD*' | grep -q .; then
        fail "pkgbuild-stamp-spaces: staged temp file left behind"
    fi
    pass "pkgbuild-stamp-spaces"
else
    fail "pkgbuild-stamp-spaces: stamping failed: $(tail -n 3 "$work/stamp-spaces.log" | tr '\n' ' ')"
fi

# --- smoke-gpui-package.sh no-display exit codes ---------------------------

note "smoke-gpui-package.sh no-display exit codes"
for code in 0 124 139; do
    stub_app="$work/smoke-stub-$code"
    cat >"$stub_app" <<EOF
#!/bin/sh
[ "\$1" = "--help" ] && exit 0
exit $code
EOF
    chmod 0755 "$stub_app"
    if bash "$repo/scripts/smoke-gpui-package.sh" --bin "$stub_app" --backend x11 \
        >"$work/smoke-stub-$code.log" 2>&1; then
        fail "smoke-no-display-$code: smoke script passed on exit $code"
    else
        case "$code" in
            0) grep -q "unexpectedly succeeded" "$work/smoke-stub-$code.log" ||
                fail "smoke-no-display-0: missing diagnostic" ;;
            124) grep -q "timed out (exit 124)" "$work/smoke-stub-$code.log" ||
                fail "smoke-no-display-124: missing diagnostic" ;;
            139) grep -q "unexpected exit 139" "$work/smoke-stub-$code.log" ||
                fail "smoke-no-display-139: missing diagnostic" ;;
        esac
        pass "smoke-no-display-$code"
    fi
done

# --- workflow permissions and SHA pinning ----------------------------------

note "workflow permissions and SHA pinning"
if python3 - "$repo/.github/workflows" <<'PY'; then
import re, sys
try:
    import yaml
except ImportError as exc:
    raise SystemExit(
        "PyYAML is required for workflow-security-audit "
        "(install python-yaml on Arch or python3-yaml on Debian/Ubuntu)"
    ) from exc
from pathlib import Path

root = Path(sys.argv[1])
sha_re = re.compile(r"^[^@]+@[0-9a-f]{40}$")
for name in ("ci.yml", "release.yml", "aur-publish.yml"):
    data = yaml.safe_load((root / name).read_text())
    if data.get("permissions") != {"contents": "read"}:
        raise SystemExit(f"{name}: top-level permissions={data.get('permissions')!r}")
    for job_name, job in (data.get("jobs") or {}).items():
        perms = job.get("permissions")
        if name == "release.yml" and job_name == "release":
            if perms != {"contents": "write"}:
                raise SystemExit(f"{name}:{job_name}: expected contents: write, got {perms!r}")
        elif perms is not None and any(v == "write" for v in perms.values()):
            raise SystemExit(f"{name}:{job_name}: unexpected write permissions {perms!r}")
        uses = job.get("uses")
        if uses and not uses.startswith("./") and not sha_re.match(uses):
            raise SystemExit(f"{name}:{job_name}: unpinned job uses {uses}")
        for step in job.get("steps") or []:
            s_uses = step.get("uses")
            if s_uses and not s_uses.startswith("./") and not sha_re.match(s_uses):
                raise SystemExit(f"{name}:{job_name}: unpinned step uses {s_uses}")
        if name == "release.yml" and job_name == "tarball-smoke":
            for step in job.get("steps") or []:
                if "gen-installer.sh" in (step.get("run") or ""):
                    raise SystemExit("release.yml: tarball-smoke still runs gen-installer.sh")
PY
    pass "workflow-security-audit"
else
    fail "workflow-security-audit: workflow permissions or SHA-pinning check failed"
fi

# --- Debian installer (--deb) ----------------------------------------------

note "Debian installer (--deb)"
deb_bin="$work/deb-stubbin"
mkdir -p "$deb_bin"
cat >"$deb_bin/id" <<'EOF'
#!/bin/sh
if [ "${1:-}" = "-u" ]; then
    printf '%s\n' "${FAKE_UID:-0}"
    exit 0
fi
exit 1
EOF
cat >"$deb_bin/sudo" <<'EOF'
#!/bin/sh
printf 'sudo %s\n' "$*" >>"${DEB_LOG:-/dev/null}"
printf 'ERROR: install.sh must never invoke sudo\n' >&2
exit 99
EOF
cat >"$deb_bin/apt-get" <<'EOF'
#!/bin/sh
printf 'apt-get env_fe=%s %s\n' "${DEBIAN_FRONTEND:-}" "$*" >>"${DEB_LOG:-/dev/null}"
if [ "${1:-}" = "update" ]; then
    [ "${APT_UPDATE_FAIL:-0}" = 1 ] && exit 1
    printf 'updated\n' >"$APT_STATE/updated"
    exit 0
fi
if [ "${1:-}" = "install" ]; then
    shift
    deb_path=""
    for arg in "$@"; do deb_path="$arg"; done
    printf 'deb_path=%s dir_mode=%s file_mode=%s\n' \
        "$deb_path" "$(stat -c %a "$(dirname "$deb_path")")" "$(stat -c %a "$deb_path")" >>"${DEB_LOG:-/dev/null}"
    if [ "${APT_FAIL_FIRST:-0}" = 1 ] && [ ! -f "$APT_STATE/failed_once" ]; then
        : >"$APT_STATE/failed_once"
        if [ -n "${APT_FAIL_STATE:-}" ]; then
            printf '%s\n' "$APT_FAIL_STATE" >"$APT_STATE/status"
        fi
        exit 100
    fi
    exit 0
fi
exit 2
EOF
cat >"$deb_bin/dpkg" <<'EOF'
#!/bin/sh
[ "${1:-}" = "--compare-versions" ] || exit 2
python3 - "$2" "$3" "$4" <<'PY'
import re, sys
a, op, b = sys.argv[1:]
def key(v):
    return [int(x) if x.isdigit() else x for x in re.split(r'([0-9]+)', v) if x]
ka, kb = key(a), key(b)
res = {"eq": ka == kb, "lt": ka < kb, "gt": ka > kb}[op]
sys.exit(0 if res else 1)
PY
EOF
cat >"$deb_bin/dpkg-deb" <<'EOF'
#!/bin/sh
[ "${1:-}" = "-f" ] && [ "${3:-}" = "Version" ] || exit 2
printf '%s\n' "${DEB_CAND_VERSION:-1.2.3}"
EOF
cat >"$deb_bin/dpkg-query" <<'EOF'
#!/bin/sh
if [ -f "$APT_STATE/status" ]; then
    st=$(cat "$APT_STATE/status")
    printf '%s\n' "$st"
    exit 0
fi
if [ -n "${DEB_INST_STATUS:-}" ]; then
    if [ "${2:-}" = '-f=${db:Status-Status}\n' ]; then
        printf '%s\n' "${DEB_INST_STATUS%% *}"
    else
        printf '%s\n' "$DEB_INST_STATUS"
    fi
    exit 0
fi
exit 1
EOF
chmod 0755 "$deb_bin"/*

run_deb() {
    local case_name=$1
    shift
    local state="$work/deb-state-$case_name"
    mkdir -p "$state"
    : >"$state/log"
    env -u HOME -u V2RAY_RS_INSTALL_DIR -u V2RAY_RS_INSTALL_USER_UNIT \
        -u V2RAY_RS_INSTALL_METHOD -u V2RAY_RS_VERSION -u V2RAY_RS_DOWNLOAD_URL \
        -u V2RAY_RS_NO_MODIFY_PATH \
        PATH="$deb_bin:$PATH" APT_STATE="$state" DEB_LOG="$state/log" \
        FAKE_UID=0 DEB_CAND_VERSION=1.2.3 "$@"
}

# Non-root rejection without sudo or download
if run_deb nonroot FAKE_UID=1000 V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" \
    sh "$tar_installer" --deb >"$work/deb-nonroot.log" 2>&1; then
    fail "deb-nonroot: succeeded as non-root"
elif ! grep -Fq 'sudo sh -s -- --deb' "$work/deb-nonroot.log"; then
    fail "deb-nonroot: missing sudo command guidance"
elif grep -q '^sudo ' "$work/deb-state-nonroot/log"; then
    fail "deb-nonroot: invoked sudo"
elif grep -q '^apt-get ' "$work/deb-state-nonroot/log"; then
    fail "deb-nonroot: invoked apt-get"
else
    pass "deb-nonroot-rejected"
fi

# Non-apt host rejection before download
noapt_bin="$work/noapt-bin"
nodpkgq_bin="$work/nodpkgq-bin"
mkdir -p "$noapt_bin" "$nodpkgq_bin"
for cmd in sh id uname mktemp rm chmod awk dirname curl sha256sum; do
    if [ -x "$deb_bin/$cmd" ]; then
        ln -sf "$deb_bin/$cmd" "$noapt_bin/$cmd"
        ln -sf "$deb_bin/$cmd" "$nodpkgq_bin/$cmd"
    elif real=$(type -P "$cmd" 2>/dev/null) && [ -n "$real" ]; then
        ln -sf "$real" "$noapt_bin/$cmd"
        ln -sf "$real" "$nodpkgq_bin/$cmd"
    fi
done
for cmd in apt-get dpkg dpkg-deb; do
    ln -sf "$deb_bin/$cmd" "$nodpkgq_bin/$cmd"
done
if env -u HOME PATH="$noapt_bin" V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" \
    sh "$tar_installer" --deb >"$work/deb-noapt.log" 2>&1; then
    fail "deb-non-apt: succeeded without apt-get"
elif env -u HOME PATH="$nodpkgq_bin" V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" \
    sh "$tar_installer" --deb >"$work/deb-nodpkgq.log" 2>&1; then
    fail "deb-no-dpkg-query: succeeded without dpkg-query"
else
    grep -q "need 'apt-get'" "$work/deb-noapt.log" || fail "deb-non-apt: missing apt-get error"
    grep -q "need 'dpkg-query'" "$work/deb-nodpkgq.log" || fail "deb-no-dpkg-query: missing dpkg-query error"
    pass "deb-non-apt-rejected"
fi

# Conflicting flags and env overrides
conflict_ok=1
for spec in \
    "uninstall|--deb --uninstall|sudo apt remove v2ray-rs" \
    "install_dir|V2RAY_RS_INSTALL_DIR=/tmp/x --deb|V2RAY_RS_INSTALL_DIR is not supported" \
    "install_dir_empty|V2RAY_RS_INSTALL_DIR= --deb|V2RAY_RS_INSTALL_DIR is not supported" \
    "user_unit|V2RAY_RS_INSTALL_USER_UNIT=1 --deb|V2RAY_RS_INSTALL_USER_UNIT is not supported" \
    "method_conflict|V2RAY_RS_INSTALL_METHOD=tarball --deb|conflicts with V2RAY_RS_INSTALL_METHOD=tarball" \
    "method_unknown|V2RAY_RS_INSTALL_METHOD=rpm|unknown V2RAY_RS_INSTALL_METHOD"; do
    IFS='|' read -r cname cspec want <<<"$spec"
    env_args=()
    cli_args=()
    # shellcheck disable=SC2086
    for tok in $cspec; do
        case "$tok" in
            *=*) env_args+=("$tok") ;;
            *) cli_args+=("$tok") ;;
        esac
    done
    if run_deb "conflict_$cname" "${env_args[@]}" sh "$tar_installer" "${cli_args[@]}" \
        >"$work/deb-conflict-$cname.log" 2>&1; then
        fail "deb-conflict-$cname: unexpectedly succeeded"
        conflict_ok=0
    elif ! grep -Fq "$want" "$work/deb-conflict-$cname.log"; then
        fail "deb-conflict-$cname: missing '$want'"
        conflict_ok=0
    fi
done
[ "$conflict_ok" -eq 1 ] && pass "deb-conflicting-flags"

# Unset HOME, relative TMPDIR canonicalization, _apt modes, --no-modify-path no-op, env method
reltmp_parent="$work/deb-reltmp-parent"
mkdir -p "$reltmp_parent/reltmp"
if (cd "$reltmp_parent" && run_deb reltmp TMPDIR=reltmp \
    V2RAY_RS_INSTALL_METHOD=deb V2RAY_RS_NO_MODIFY_PATH=1 \
    V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" \
    sh "$tar_installer" --no-modify-path >"$work/deb-reltmp.log" 2>&1); then
    grep -Fq "deb_path=$reltmp_parent/reltmp/" "$work/deb-state-reltmp/log" ||
        fail "deb-reltmp: path was not canonicalized"
    grep -Fq "dir_mode=755 file_mode=644" "$work/deb-state-reltmp/log" ||
        fail "deb-reltmp: temp modes not _apt-readable: $(cat "$work/deb-state-reltmp/log")"
    grep -Fq "env_fe=noninteractive" "$work/deb-state-reltmp/log" ||
        fail "deb-reltmp: missing DEBIAN_FRONTEND=noninteractive"
    grep -Fq "checksum ok (from v2ray-rs-amd64.deb.sha256; not pinned by this installer)" "$work/deb-reltmp.log" ||
        fail "deb-reltmp: wrong sidecar log message"
    [ -z "$(ls -A "$reltmp_parent/reltmp")" ] || fail "deb-reltmp: temp dir leaked"
    pass "deb-unset-home-relative-tmpdir-apt-modes"
else
    fail "deb-reltmp: failed: $(cat "$work/deb-reltmp.log")"
fi

# Digest verification failures must stop before apt-get (including -q)
deb_sha_ok=1
for spec in \
    "missing|file://$no_sidecar/v2ray-rs-amd64.deb|no checksum available|" \
    "malformed|file://$malformed/v2ray-rs-amd64.deb|no checksum available|" \
    "mismatch|file://$mismatch/v2ray-rs-amd64.deb|checksum mismatch|" \
    "mismatch_q|file://$mismatch/v2ray-rs-amd64.deb|checksum mismatch|-q"; do
    IFS='|' read -r cname url want flag <<<"$spec"
    extra=()
    [ -n "$flag" ] && extra+=("$flag")
    if run_deb "sha_$cname" V2RAY_RS_DOWNLOAD_URL="$url" sh "$tar_installer" --deb "${extra[@]}" \
        >"$work/deb-sha-$cname.log" 2>&1; then
        fail "deb-sha-$cname: succeeded"
        deb_sha_ok=0
    elif ! grep -Fq "$want" "$work/deb-sha-$cname.log"; then
        fail "deb-sha-$cname: missing '$want'"
        deb_sha_ok=0
    elif grep -q '^apt-get ' "$work/deb-state-sha_$cname/log"; then
        fail "deb-sha-$cname: invoked apt-get"
        deb_sha_ok=0
    fi
done
if run_deb sha_fail PATH="$deb_bin:$failbin:$PATH" V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" \
    sh "$tar_installer" --deb >"$work/deb-sha-fail.log" 2>&1; then
    fail "deb-sha-fail: succeeded with failing sha256sum"
    deb_sha_ok=0
elif grep -q '^apt-get ' "$work/deb-state-sha_fail/log"; then
    fail "deb-sha-fail: invoked apt-get"
    deb_sha_ok=0
fi
deb_nosha_bin="$work/deb-nosha-bin"
mkdir -p "$deb_nosha_bin"
for cmd in sh id uname mktemp rm chmod awk dirname curl apt-get dpkg dpkg-deb dpkg-query; do
    if [ -x "$deb_bin/$cmd" ]; then
        ln -sf "$deb_bin/$cmd" "$deb_nosha_bin/$cmd"
    elif real=$(type -P "$cmd" 2>/dev/null) && [ -n "$real" ]; then
        ln -sf "$real" "$deb_nosha_bin/$cmd"
    fi
done
if env -u HOME PATH="$deb_nosha_bin" V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" \
    sh "$tar_installer" --deb >"$work/deb-nosha.log" 2>&1; then
    fail "deb-missing-sha256sum: succeeded"
    deb_sha_ok=0
elif ! grep -Fq 'sha256sum not found' "$work/deb-nosha.log"; then
    fail "deb-missing-sha256sum: missing error"
    deb_sha_ok=0
fi
[ "$deb_sha_ok" -eq 1 ] && pass "deb-checksum-failures"

# Pinned installer with leading v uses baked DEB_SHA256 without fetching .sha256
deb_curl_log="$work/deb-curl.log"
: >"$deb_curl_log"
if run_deb pinned PATH="$deb_bin:$fakebin:$PATH" \
    CURL_LOG="$deb_curl_log" FIXTURE_DEB="$deb_fixture" FIXTURE_DEB_SHA="$deb_fixture.sha256" \
    V2RAY_RS_VERSION=v1.2.3 sh "$pinned_installer" --deb -v >"$work/deb-pinned.log" 2>&1; then
    grep -Fq 'pinned in this installer' "$work/deb-pinned.log" || fail "deb-pinned: did not use baked DEB_SHA256"
    grep -q 'download/v1.2.3/v2ray-rs-amd64.deb' "$deb_curl_log" || fail "deb-pinned: wrong URL"
    grep -q '\.sha256' "$deb_curl_log" && fail "deb-pinned: unexpectedly fetched sidecar"
    pass "deb-pinned-v-prefix"
else
    fail "deb-pinned: failed: $(cat "$work/deb-pinned.log")"
fi

# Offline success, single update fallback, and no retry on half-configured / unpacked
run_deb offline V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" sh "$tar_installer" --deb >"$work/deb-offline.log" 2>&1 ||
    fail "deb-offline: failed"
[ "$(grep -c 'apt-get env_fe=noninteractive update' "$work/deb-state-offline/log" || true)" -eq 0 ] ||
    fail "deb-offline: ran apt-get update unnecessarily"
pass "deb-offline-install-no-update"

if run_deb fallback APT_FAIL_FIRST=1 V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" \
    sh "$tar_installer" --deb >"$work/deb-fallback.log" 2>&1; then
    [ "$(grep -c 'apt-get env_fe=noninteractive update' "$work/deb-state-fallback/log" || true)" -eq 1 ] ||
        fail "deb-fallback: expected 1 apt-get update"
    [ "$(grep -c 'apt-get env_fe=noninteractive install' "$work/deb-state-fallback/log" || true)" -eq 2 ] ||
        fail "deb-fallback: expected 2 apt-get install calls"
    pass "deb-single-update-fallback"
else
    fail "deb-fallback: failed: $(cat "$work/deb-fallback.log")"
fi

for bad_state in half-configured unpacked; do
    if run_deb "noretry_$bad_state" APT_FAIL_FIRST=1 APT_FAIL_STATE="$bad_state" \
        V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" sh "$tar_installer" --deb \
        >"$work/deb-noretry-$bad_state.log" 2>&1; then
        fail "deb-noretry-$bad_state: unexpectedly succeeded"
    elif [ "$(grep -c 'apt-get env_fe=noninteractive update' "$work/deb-state-noretry_$bad_state/log" || true)" -ne 0 ]; then
        fail "deb-noretry-$bad_state: retried with apt-get update"
    else
        pass "deb-no-retry-$bad_state"
    fi
done

# Version-aware apt flags: reinstall, upgrade, default downgrade refusal, explicit downgrades
run_deb reinstall DEB_INST_STATUS="installed 1.2.3" DEB_CAND_VERSION=1.2.3 \
    V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" sh "$tar_installer" --deb >"$work/deb-reinstall.log" 2>&1 ||
    fail "deb-reinstall: failed"
grep -Fq 'install -y --reinstall ' "$work/deb-state-reinstall/log" ||
    fail "deb-reinstall: missing --reinstall"
pass "deb-reinstall-flag"

run_deb upgrade DEB_INST_STATUS="installed 1.2.0" DEB_CAND_VERSION=1.2.3 \
    V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" sh "$tar_installer" --deb >"$work/deb-upgrade.log" 2>&1 ||
    fail "deb-upgrade: failed"
if grep -Eq -- '--reinstall|--allow-downgrades' "$work/deb-state-upgrade/log"; then
    fail "deb-upgrade: unexpected extra apt flag"
fi
pass "deb-upgrade-plain-install"

: >"$deb_curl_log"
if run_deb downgrade_refused PATH="$deb_bin:$fakebin:$PATH" \
    CURL_LOG="$deb_curl_log" FIXTURE_DEB="$deb_fixture" FIXTURE_DEB_SHA="$deb_fixture.sha256" \
    DEB_INST_STATUS="installed 2.0.0" DEB_CAND_VERSION=1.2.3 \
    sh "$pinned_installer" --deb >"$work/deb-down-refused.log" 2>&1; then
    fail "deb-downgrade-default-refused: allowed implicit downgrade"
elif grep -q '^apt-get ' "$work/deb-state-downgrade_refused/log"; then
    fail "deb-downgrade-default-refused: invoked apt-get"
else
    grep -Fq 'refusing to downgrade' "$work/deb-down-refused.log" || fail "deb-downgrade-default-refused: missing message"
    pass "deb-downgrade-default-refused"
fi

run_deb downgrade_url DEB_INST_STATUS="installed 2.0.0" DEB_CAND_VERSION=1.2.3 \
    V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" sh "$tar_installer" --deb >"$work/deb-down-url.log" 2>&1 ||
    fail "deb-downgrade-url: failed"
grep -Fq 'install -y --allow-downgrades ' "$work/deb-state-downgrade_url/log" ||
    fail "deb-downgrade-url: missing --allow-downgrades"
pass "deb-downgrade-explicit-url"

run_deb downgrade_ver PATH="$deb_bin:$fakebin:$PATH" \
    CURL_LOG="$deb_curl_log" FIXTURE_DEB="$deb_fixture" FIXTURE_DEB_SHA="$deb_fixture.sha256" \
    DEB_INST_STATUS="installed 2.0.0" DEB_CAND_VERSION=1.2.3 \
    V2RAY_RS_VERSION=1.2.3 sh "$pinned_installer" --deb >"$work/deb-down-ver.log" 2>&1 ||
    fail "deb-downgrade-ver: failed"
grep -Fq 'install -y --allow-downgrades ' "$work/deb-state-downgrade_ver/log" ||
    fail "deb-downgrade-ver: missing --allow-downgrades"
pass "deb-downgrade-explicit-version"

# PATH-shadow warnings for v2ray-rs, v2ray-rsd, and v2ray-rsctl
shadow_bin="$work/deb-shadow-bin"
mkdir -p "$shadow_bin"
for name in v2ray-rs v2ray-rsd v2ray-rsctl; do
    printf '#!/bin/sh\nexit 0\n' >"$shadow_bin/$name"
    chmod 0755 "$shadow_bin/$name"
done
run_deb shadow PATH="$shadow_bin:$deb_bin:$PATH" V2RAY_RS_DOWNLOAD_URL="file://$deb_fixture" \
    sh "$tar_installer" --deb >"$work/deb-shadow.log" 2>&1 || fail "deb-shadow: failed"
for name in v2ray-rs v2ray-rsd v2ray-rsctl; do
    grep -Fq "$shadow_bin/$name shadows /usr/bin/$name on PATH" "$work/deb-shadow.log" ||
        fail "deb-shadow: missing warning for $name"
done
pass "deb-path-shadow-warning"

# Signal traps in --deb mode
for sig_spec in "SIGTERM:143" "SIGINT:130"; do
    sig_name=${sig_spec%%:*}
    want_rc=${sig_spec#*:}
    sigtmp="$work/sigtmp-deb-$sig_name"
    mkdir -p "$sigtmp"
    if python3 - "$tar_installer" "file://$deb_fixture" "$deb_bin:$slowbin:$PATH" "$sigtmp" "$sig_name" "$want_rc" <<'PY'; then
import os, signal, subprocess, sys, time
script, url, path, sigtmp, sig_name, want_rc = sys.argv[1:]
want_rc = int(want_rc)
sig = getattr(signal, sig_name)
env = {
    "PATH": path,
    "TMPDIR": sigtmp,
    "V2RAY_RS_DOWNLOAD_URL": url,
    "FAKE_UID": "0",
}
proc = subprocess.Popen(["sh", script, "--deb"], env=env,
                        stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                        start_new_session=True)
try:
    deadline = time.monotonic() + 10.0
    while time.monotonic() < deadline and not os.listdir(sigtmp):
        if proc.poll() is not None:
            raise SystemExit(f"exited early with {proc.returncode}")
        time.sleep(0.05)
    if not os.listdir(sigtmp):
        raise SystemExit("temp dir never appeared")
    os.killpg(proc.pid, sig)
    rc = proc.wait(timeout=10)
    if rc != want_rc:
        raise SystemExit(f"got exit {rc}, want {want_rc}")
    leftover = os.listdir(sigtmp)
    if leftover:
        raise SystemExit(f"temp dirs leaked: {leftover}")
finally:
    if proc.poll() is None:
        os.killpg(proc.pid, signal.SIGKILL)
        proc.wait()
PY
        pass "deb-trap-$sig_name"
    else
        fail "deb-trap-$sig_name: failed"
    fi
done

# Non-root tarball guidance mentions both Debian/Ubuntu --deb and Arch
if [ "$(id -u)" -ne 0 ] && ! grep -q 'mounted nosuid' "$work/tar-sidecar-install.log"; then
    grep -q 'sudo sh -s -- --deb' "$work/tar-sidecar-install.log" ||
        fail "tar-nonroot-guidance: missing Debian/Ubuntu --deb hint"
    grep -q 'yay -S v2ray-rs-bin' "$work/tar-sidecar-install.log" ||
        fail "tar-nonroot-guidance: missing Arch hint"
    pass "tar-nonroot-guidance"
fi

# --- result ----------------------------------------------------------------

if [ -s "$work/systemctl.log" ]; then
    fail "systemctl-was-called: $(tr '\n' ' ' <"$work/systemctl.log")"
fi

if [ "$failures" -ne 0 ]; then
    printf '\n%d installer check(s) failed\n' "$failures" >&2
    exit 1
fi
printf '\nall installer checks passed\n'
