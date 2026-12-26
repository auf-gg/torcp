#!/usr/bin/env bash
# Builds target/win/dist/TorControlPanel-win64.zip: the panel, the latest stable tor (Tor
# Expert Bundle, signature checked) and the country database of ip-location-db.
#
#   tools/package_windows.sh
#
# Needs the Windows toolchain described in README.md, curl, gpg and 7z.
set -euo pipefail
cd "$(dirname "$0")/.."

key=EF6E286DDA85EA2A4BA7DE684E2C6E8793298290 # Tor Browser Developers
target=x86_64-pc-windows-gnu
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

CARGO_TARGET_DIR=target/win cargo build --release --target $target -p tcp-gui

release=https://aus1.torproject.org/torbrowser/update_3/release/download-windows-x86_64.json
version=$(curl -sSfL --max-time 60 "$release" | grep -oP '"version"\s*:\s*"\K[0-9.]+')
bundle=tor-expert-bundle-windows-x86_64-$version.tar.gz
for file in "$bundle" "$bundle.asc"; do
    curl -sSfL --max-time 600 -o "$tmp/$file" "https://dist.torproject.org/torbrowser/$version/$file"
done
curl -sSfL --max-time 60 -o "$tmp/key.asc" "https://keys.openpgp.org/vks/v1/by-fingerprint/$key"
mkdir -m 700 "$tmp/gpg"
gpg --homedir "$tmp/gpg" --quiet --import "$tmp/key.asc"
gpg --homedir "$tmp/gpg" --status-fd 1 --verify "$tmp/$bundle.asc" "$tmp/$bundle" 2>/dev/null |
    grep -q "^\[GNUPG:\] VALIDSIG .* $key\$"

app=$tmp/TorControlPanel-win64
mkdir "$app"
tar -xzf "$tmp/$bundle" -C "$app" --no-same-owner
tools/fetch_geoip.sh "$app/data"
cp LICENSE "target/win/$target/release/tor-control-panel.exe" "$app/"
chmod -R u+rwX,go+rX "$app"

mkdir -p target/win/dist
(cd "$tmp" && 7z a -tzip -bso0 -bsp0 app.zip TorControlPanel-win64)
mv "$tmp/app.zip" target/win/dist/TorControlPanel-win64.zip
echo "target/win/dist/TorControlPanel-win64.zip: Tor Expert Bundle $version"
