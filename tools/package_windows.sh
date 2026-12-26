#!/usr/bin/env bash
# Builds torcp-<version>-<arch>-setup.exe and torcp-<version>-<arch>-windows-portable.zip:
# the panel, the latest stable tor (Tor Expert Bundle, signature checked) and the country
# database of ip-location-db.
#
#   tools/package_windows.sh <x86_64|aarch64> <torcp.exe> <output directory>
#
# There is no Expert Bundle for Windows on ARM: that package holds the x86_64 tor, which
# Windows 11 emulates. Needs curl, gpg, 7z and makensis (NSIS 3).
set -euo pipefail
usage="usage: package_windows.sh <x86_64|aarch64> <torcp.exe> <output directory>"
arch=${1:?$usage}
binary=$(realpath "${2:?$usage}")
mkdir -p "${3:?$usage}"
out=$(realpath "$3")
cd "$(dirname "$0")/.."

key=EF6E286DDA85EA2A4BA7DE684E2C6E8793298290 # Tor Browser Developers
version=$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n1)
name=torcp-$version-$arch
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

release=https://aus1.torproject.org/torbrowser/update_3/release/download-windows-x86_64.json
tor=$(curl -sSfL --retry 3 --max-time 60 "$release" | grep -oP '"version"\s*:\s*"\K[0-9.]+')
bundle=tor-expert-bundle-windows-x86_64-$tor.tar.gz
for file in "$bundle" "$bundle.asc"; do
    curl -sSfL --retry 3 --max-time 600 -o "$tmp/$file" "https://dist.torproject.org/torbrowser/$tor/$file"
done
curl -sSfL --retry 3 --max-time 60 -o "$tmp/key.asc" "https://keys.openpgp.org/vks/v1/by-fingerprint/$key"
mkdir -m 700 "$tmp/gpg"
gpg --homedir "$tmp/gpg" --quiet --import "$tmp/key.asc"
gpg --homedir "$tmp/gpg" --status-fd 1 --verify "$tmp/$bundle.asc" "$tmp/$bundle" 2>/dev/null |
    grep -q "^\[GNUPG:\] VALIDSIG .* $key\$"

app=$tmp/torcp
mkdir "$app"
tar -xzf "$tmp/$bundle" -C "$app" --no-same-owner
tools/fetch_geoip.sh "$app/data"
cp "$binary" "$app/torcp.exe"
cp LICENSE "$app/LICENSE.txt"
chmod -R u+rwX,go+rX "$app"

(cd "$tmp" && 7z a -tzip -bso0 -bsp0 "$out/$name-windows-portable.zip" torcp)
makensis -V2 -DVERSION="$version" -DAPP="$app" -DICON="$PWD/crates/tcp-gui/assets/icons/shield.ico" \
    -DOUT="$out/$name-setup.exe" dist/windows/installer.nsi
echo "$name: Tor Expert Bundle $tor"
