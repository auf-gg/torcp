#!/usr/bin/env bash
# Builds torcp-<version>-<arch>-linux.{tar.gz,deb,rpm} from a compiled binary.
#
#   tools/package_linux.sh <x86_64|aarch64> <binary> <output directory>
#
# Needs nfpm (https://nfpm.goreleaser.com).
set -euo pipefail
usage="usage: package_linux.sh <x86_64|aarch64> <binary> <output directory>"
arch=${1:?$usage}
binary=$(realpath "${2:?$usage}")
mkdir -p "${3:?$usage}"
out=$(realpath "$3")
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n1)
case $arch in
    x86_64) ARCH=amd64 ;;
    aarch64) ARCH=arm64 ;;
    *) echo "$usage" >&2 && exit 2 ;;
esac
name=torcp-$VERSION-$arch-linux
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
STAGE=$tmp/$name
icons=crates/tcp-gui/assets/icons
install -Dm755 "$binary" "$STAGE/torcp"
install -Dm644 -t "$STAGE" LICENSE dist/torcp.desktop
install -Dm644 $icons/shield.svg "$STAGE/torcp.svg"
install -Dm644 $icons/shield-running.png "$STAGE/torcp.png"

tar -C "$tmp" --owner=0 --group=0 -czf "$out/$name.tar.gz" "$name"
export VERSION ARCH
config=$PWD/dist/nfpm.yaml
cd "$STAGE" # the files in nfpm.yaml are relative to it
for format in deb rpm; do
    nfpm package --config "$config" --packager $format --target "$out/$name.$format"
done
