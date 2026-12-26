#!/usr/bin/env bash
# Downloads the country database of https://github.com/sapics/ip-location-db (user-country,
# public domain, updated daily) as the files `geoip` and `geoip6` that both tor and the panel
# read.
#
#   tools/fetch_geoip.sh <directory>
#
# The directory is the profile directory or `<program dir>/Data`.
set -euo pipefail

dest=${1:?usage: fetch_geoip.sh <directory>}
base=https://github.com/sapics/ip-location-db/releases/download
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# The CSV files have tor's format already: IPv4 as numbers, IPv6 as addresses.
for pair in user-country-ipv4-num.csv:geoip user-country-ipv6.csv:geoip6; do
    csv=${pair%%:*}
    out=${pair##*:}
    curl -sSfL --max-time 300 -o "$tmp/$csv" "$base/latest/$csv"
    curl -sSfL --max-time 60 -o "$tmp/$csv.sha256" "$base/checksum/$csv.sha256"
    (cd "$tmp" && sha256sum --check --quiet "$csv.sha256")
    { echo "# $csv of github.com/sapics/ip-location-db, $(date -u +%F), PDDL 1.0"; cat "$tmp/$csv"; } >"$tmp/$out"
done
mkdir -p "$dest"
install -m 644 "$tmp/geoip" "$tmp/geoip6" "$dest/"
echo "$dest: $(wc -l <"$tmp/geoip") IPv4 and $(wc -l <"$tmp/geoip6") IPv6 ranges"
