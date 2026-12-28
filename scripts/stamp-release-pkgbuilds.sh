#!/bin/sh
# Stamps verified SHA-256 digests into the staged release-asset PKGBUILDs.
#
# Usage: stamp-release-pkgbuilds.sh <assets-dir>
#
# <assets-dir> holds the staged release assets: PKGBUILD, PKGBUILD-bin, the
# v2ray-rs-x86_64-linux.tar.gz tarball, and its .sha256 sidecar. The tarball is
# verified against the sidecar before any digest is stamped. GITHUB_REPOSITORY and
# GITHUB_REF_NAME identify the tagged source archive whose digest replaces SKIP
# in PKGBUILD; the PKGBUILD-bin digest comes from the sidecar the tarball job
# wrote. The tracked repository PKGBUILDs keep their updpkgsums flow untouched.
set -eu

die() {
    printf 'stamp-release-pkgbuilds: %s\n' "$*" >&2
    exit 1
}

archive=""
staged_bin=""
staged_src=""
cleanup() {
    rm -f -- "$archive" "$staged_bin" "$staged_src"
}
trap cleanup EXIT
trap 'trap - INT TERM HUP; cleanup; exit 130' INT
trap 'trap - INT TERM HUP; cleanup; exit 143' TERM
trap 'trap - INT TERM HUP; cleanup; exit 129' HUP

assert_digest() {
    printf '%s\n' "$1" | grep -Eq '^[0-9a-f]{64}$' ||
        die "$2 digest is not 64 lowercase hex characters"
}

hash_file() {
    _path=$1
    _label=$2
    _out=$(sha256sum -b "$_path") || die "sha256sum failed for $_label"
    _digest=$(printf '%s\n' "$_out" | awk 'NR==1 {print $1}')
    assert_digest "$_digest" "$_label"
    printf '%s\n' "$_digest"
}

validate_recipe() {
    _file=$1
    [ -f "$_file" ] || die "missing recipe: $_file"
    [ "$(grep -c '^[[:space:]]*sha256sums=' "$_file")" -eq 1 ] ||
        die "$_file must contain exactly one sha256sums= assignment"
    grep -Fxq "sha256sums=('SKIP')" "$_file" ||
        die "$_file has no sha256sums=('SKIP') placeholder"
}

stage_recipe() {
    _src=$1
    _dst=$2
    _digest=$3
    sed "s/^sha256sums=('SKIP')\$/sha256sums=('$_digest')/" "$_src" >"$_dst" ||
        die "failed to rewrite $_src"
    chmod 0644 "$_dst" || die "failed to set mode 0644 on $_dst"
    [ "$(grep -c "^sha256sums=('$_digest')\$" "$_dst")" -eq 1 ] ||
        die "$_src must contain exactly one sha256sums=('$_digest') line"
    if grep -q 'SKIP' "$_dst"; then
        die "$_src still contains SKIP after rewrite"
    fi
}

[ "$#" -eq 1 ] || die "usage: stamp-release-pkgbuilds.sh <assets-dir>"
assets=$1
[ -d "$assets" ] || die "not a directory: $assets"
: "${GITHUB_REPOSITORY:?GITHUB_REPOSITORY must be set}"
: "${GITHUB_REF_NAME:?GITHUB_REF_NAME must be set}"

sidecar="$assets/v2ray-rs-x86_64-linux.tar.gz.sha256"
[ -f "$sidecar" ] || die "missing tarball digest sidecar: $sidecar"
[ -s "$sidecar" ] || die "empty tarball digest sidecar: $sidecar"
read -r bin_digest _ <"$sidecar"
assert_digest "$bin_digest" "$sidecar"

tarball="$assets/v2ray-rs-x86_64-linux.tar.gz"
[ -f "$tarball" ] ||
    die "missing staged tarball: $tarball; refusing to stamp an unverified digest"
tar_digest=$(hash_file "$tarball" "$tarball")
[ "$tar_digest" = "$bin_digest" ] ||
    die "$(basename "$tarball") does not match $sidecar"

validate_recipe "$assets/PKGBUILD-bin"
validate_recipe "$assets/PKGBUILD"

archive_url="https://github.com/${GITHUB_REPOSITORY}/archive/${GITHUB_REF_NAME}.tar.gz"
archive=$(mktemp "${TMPDIR:-/tmp}/v2ray-rs-source.XXXXXX.tar.gz")
curl --fail --location --retry 3 --max-time 120 "$archive_url" -o "$archive" ||
    die "failed to fetch $archive_url"
src_digest=$(hash_file "$archive" "$archive_url")

staged_bin=$(mktemp "$assets/.PKGBUILD-bin.XXXXXX") ||
    die "failed to create staged PKGBUILD-bin in $assets"
staged_src=$(mktemp "$assets/.PKGBUILD.XXXXXX") ||
    die "failed to create staged PKGBUILD in $assets"
stage_recipe "$assets/PKGBUILD-bin" "$staged_bin" "$bin_digest"
stage_recipe "$assets/PKGBUILD" "$staged_src" "$src_digest"

mv -f -- "$staged_bin" "$assets/PKGBUILD-bin" ||
    die "failed to replace $assets/PKGBUILD-bin"
staged_bin=""
mv -f -- "$staged_src" "$assets/PKGBUILD" ||
    die "failed to replace $assets/PKGBUILD"
staged_src=""
