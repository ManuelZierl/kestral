#!/usr/bin/env bash
set -euo pipefail
shopt -s nullglob

version="${1:-$(node -p 'require("./host/package.json").version')}"
public="target/release/public"

rm -rf "$public"
bash "$(dirname "$0")/package-linux-server.sh" "$version"

appimages=(target/release/bundle/appimage/*"${version}"*.AppImage)
debs=(target/release/bundle/deb/*"${version}"*.deb)
if [[ "${#appimages[@]}" -ne 1 || "${#debs[@]}" -ne 1 ]]; then
  echo "Expected one AppImage and one deb artifact" >&2
  exit 1
fi
cp "${appimages[0]}" "$public/kestral-${version}-linux-x86_64.AppImage"
cp "${debs[0]}" "$public/kestral-${version}-linux-x86_64.deb"
