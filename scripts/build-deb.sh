#!/usr/bin/env bash
set -euo pipefail
umask 022

usage() {
    cat <<'EOF'
usage: build-deb.sh --tarball PATH --version VER --out DIR
EOF
}

tarball=""
version=""
out=""

while [[ $# -gt 0 ]]; do
    case "$1" in
        --tarball)
            [[ $# -ge 2 ]] || { echo "missing value for --tarball" >&2; usage >&2; exit 2; }
            tarball=$2
            shift 2
            ;;
        --version)
            [[ $# -ge 2 ]] || { echo "missing value for --version" >&2; usage >&2; exit 2; }
            version=$2
            shift 2
            ;;
        --out)
            [[ $# -ge 2 ]] || { echo "missing value for --out" >&2; usage >&2; exit 2; }
            out=$2
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "unknown argument: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

for var in tarball version out; do
    if [[ -z ${!var} ]]; then
        echo "missing --${var}" >&2
        usage >&2
        exit 2
    fi
done

for tool in dpkg-deb tar readelf md5sum sha256sum du install find sort awk sed; do
    command -v "$tool" >/dev/null 2>&1 || {
        echo "missing required tool: $tool" >&2
        exit 1
    }
done

[[ -f $tarball ]] || { echo "tarball not found: $tarball" >&2; exit 1; }

raw_version=${version#v}
case "$raw_version" in
    ""|*/*|*..*|*[[:space:]]*)
        echo "invalid version: $version" >&2
        exit 1
        ;;
esac

# Debian orders '~' below the final release, matching SemVer pre-release '-'.
deb_version=${raw_version/-/\~}
if [[ ! $deb_version =~ ^[0-9][A-Za-z0-9.+~-]*$ ]]; then
    echo "invalid Debian version derived from '$version': '$deb_version'" >&2
    exit 1
fi

repo=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
deb_src="$repo/pkg/debian"
for f in control.in conffiles postinst prerm postrm; do
    [[ -f "$deb_src/$f" ]] || { echo "missing Debian packaging file: $deb_src/$f" >&2; exit 1; }
done

work=$(mktemp -d "${TMPDIR:-/tmp}/v2ray-rs-deb.XXXXXX")
cleanup() {
    rm -rf "$work"
}
trap cleanup EXIT
trap 'trap - INT TERM; cleanup; exit 130' INT
trap 'trap - INT TERM; cleanup; exit 143' TERM

extract="$work/extract"
stage="$work/stage"
mkdir -p "$extract" "$stage"

tar -xzf "$tarball" -C "$extract"

src="$extract/v2ray-rs-${raw_version}-x86_64-linux"
[[ ! -L $src && -d $src ]] || {
    echo "tarball is missing expected root directory v2ray-rs-${raw_version}-x86_64-linux" >&2
    exit 1
}

reject_payload_symlinks() {
    local root=$1 rel=$2 dir
    dir=$(dirname "$rel")
    while [[ $dir != "." ]]; do
        if [[ -L "$root/$dir" ]]; then
            echo "payload path $rel crosses symlinked directory $dir" >&2
            exit 1
        fi
        dir=$(dirname "$dir")
    done
}

require_payload_file() {
    local root=$1 rel=$2 path="$1/$2"
    [[ -e $path || -L $path ]] || { echo "tarball is missing $rel" >&2; exit 1; }
    [[ ! -L $path ]] || { echo "tarball $rel is a symlink" >&2; exit 1; }
    [[ -f $path ]] || { echo "tarball $rel is not a regular file" >&2; exit 1; }
    [[ -r $path ]] || { echo "tarball $rel is unreadable" >&2; exit 1; }
    [[ -s $path ]] || { echo "tarball $rel is empty" >&2; exit 1; }
    reject_payload_symlinks "$root" "$rel"
}

stage_entry() {
    local rel=$1 dst=$2 mode=$3
    require_payload_file "$src" "$rel"
    install -D -m "$mode" "$src/$rel" "$stage/$dst"
}

stage_entry "bin/v2ray-rs" "usr/bin/v2ray-rs" 0755
stage_entry "bin/v2ray-rsd" "usr/bin/v2ray-rsd" 0755
stage_entry "bin/v2ray-rsctl" "usr/bin/v2ray-rsctl" 0755
stage_entry "bin/v2ray-rs-netctl" "usr/bin/v2ray-rs-netctl" 0755
stage_entry "bin/v2ray-rs-run" "usr/bin/v2ray-rs-run" 0755
stage_entry "bin/v2ray-rs-antidpi" "usr/bin/v2ray-rs-antidpi" 0755

stage_entry "share/v2ray-rs/services/systemd/v2ray-rsd.service" "usr/lib/systemd/system/v2ray-rsd.service" 0644
stage_entry "share/v2ray-rs/services/systemd/v2ray-rsd.user.service" "usr/lib/systemd/user/v2ray-rsd.service" 0644
stage_entry "share/v2ray-rs/services/sysusers/v2ray-rs.conf" "usr/lib/sysusers.d/v2ray-rs.conf" 0644
stage_entry "share/v2ray-rs/services/tmpfiles/v2ray-rs.conf" "usr/lib/tmpfiles.d/v2ray-rs.conf" 0644
stage_entry "share/v2ray-rs/services/sysv/v2ray-rsd" "etc/init.d/v2ray-rsd" 0755

stage_entry "share/applications/com.github.v2ray-rs.desktop" "usr/share/applications/com.github.v2ray-rs.desktop" 0644
stage_entry "share/icons/hicolor/scalable/apps/com.github.v2ray-rs.svg" "usr/share/icons/hicolor/scalable/apps/com.github.v2ray-rs.svg" 0644
stage_entry "share/icons/hicolor/symbolic/apps/com.github.v2ray-rs-symbolic.svg" "usr/share/icons/hicolor/symbolic/apps/com.github.v2ray-rs-symbolic.svg" 0644
stage_entry "share/icons/hicolor/256x256/apps/com.github.v2ray-rs.png" "usr/share/icons/hicolor/256x256/apps/com.github.v2ray-rs.png" 0644
stage_entry "share/locale/en_US/LC_MESSAGES/v2ray-rs.mo" "usr/share/locale/en_US/LC_MESSAGES/v2ray-rs.mo" 0644
stage_entry "share/locale/ru_RU/LC_MESSAGES/v2ray-rs.mo" "usr/share/locale/ru_RU/LC_MESSAGES/v2ray-rs.mo" 0644
stage_entry "LICENSE" "usr/share/doc/v2ray-rs/copyright" 0644

for bin in v2ray-rs v2ray-rsd v2ray-rsctl; do
    path="$stage/usr/bin/$bin"
    if ! readelf_out=$(readelf -d "$path"); then
        echo "readelf -d failed for $bin; ELF is broken or unreadable" >&2
        exit 1
    fi
    if printf '%s\n' "$readelf_out" | grep -qiE 'NEEDED.*(libgtk-4|libadwaita)'; then
        echo "$bin unexpectedly links GTK or libadwaita" >&2
        printf '%s\n' "$readelf_out" >&2
        exit 1
    fi
done

for bin in v2ray-rs-netctl v2ray-rs-run v2ray-rs-antidpi; do
    path="$stage/usr/bin/$bin"
    if ! readelf_out=$(readelf -d "$path"); then
        echo "readelf -d failed for $bin; ELF is broken or unreadable" >&2
        exit 1
    fi
    if printf '%s\n' "$readelf_out" | grep -q 'NEEDED'; then
        echo "$bin is not static (found NEEDED entries)" >&2
        printf '%s\n' "$readelf_out" >&2
        exit 1
    fi
done

find "$stage" -type d -exec chmod 0755 {} +
installed_size=$(du -sk "$stage" | awk '{print $1}')
[[ $installed_size =~ ^[0-9]+$ ]] || { echo "invalid Installed-Size: $installed_size" >&2; exit 1; }

mkdir -m 0755 "$stage/DEBIAN"
sed -e "s|@VERSION@|${deb_version}|g" \
    -e "s|@INSTALLED_SIZE@|${installed_size}|g" \
    "$deb_src/control.in" >"$stage/DEBIAN/control"
chmod 0644 "$stage/DEBIAN/control"

if grep -qE '@[A-Z0-9_]+@' "$stage/DEBIAN/control"; then
    echo "unsubstituted placeholder in DEBIAN/control" >&2
    exit 1
fi
grep -q '^Description:' "$stage/DEBIAN/control" || {
    echo "DEBIAN/control is missing Description:" >&2
    exit 1
}

install -m 0644 "$deb_src/conffiles" "$stage/DEBIAN/conffiles"
install -m 0755 "$deb_src/postinst" "$stage/DEBIAN/postinst"
install -m 0755 "$deb_src/prerm" "$stage/DEBIAN/prerm"
install -m 0755 "$deb_src/postrm" "$stage/DEBIAN/postrm"

declare -A conffile_set=()
while IFS= read -r line || [[ -n $line ]]; do
    [[ -n $line ]] || continue
    conffile_set["${line#/}"]=1
done <"$deb_src/conffiles"

md5_tmp="$work/md5sums"
: >"$md5_tmp"
while IFS= read -r rel; do
    rel=${rel#./}
    if [[ -n ${conffile_set[$rel]+x} ]]; then
        continue
    fi
    (cd "$stage" && md5sum -- "$rel") >>"$md5_tmp"
done < <(cd "$stage" && find . -path ./DEBIAN -prune -o -type f -print | LC_ALL=C sort)

[[ -s $md5_tmp ]] || { echo "generated DEBIAN/md5sums is empty" >&2; exit 1; }
if grep -q 'etc/init.d/v2ray-rsd$' "$md5_tmp"; then
    echo "DEBIAN/md5sums must exclude conffile etc/init.d/v2ray-rsd" >&2
    exit 1
fi
install -m 0644 "$md5_tmp" "$stage/DEBIAN/md5sums"

mkdir -p "$out"
deb_path="$out/v2ray-rs-amd64.deb"
dpkg-deb -Zxz --root-owner-group --build "$stage" "$deb_path"
(cd "$out" && sha256sum -b v2ray-rs-amd64.deb > v2ray-rs-amd64.deb.sha256)
echo "$deb_path"
