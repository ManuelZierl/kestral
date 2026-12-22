#!/usr/bin/env bash
# Provisions both machines from one exact candidate and runs both scenarios.
#
# Usage: qualify.sh <work directory> <candidate directory> <evidence directory>
#
# The work directory comes from vm-lan.sh. The candidate directory contains the
# server archive, the browser-client archive, `app/` and `candidate.json`.
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
repository="$(cd "$here/../../.." && pwd)"
work="$(cd "$1" && pwd)"
candidate="$(cd "$2" && pwd)"
evidence="$(mkdir -p "$3" && cd "$3" && pwd)"
playwright_version="1.63.0"
guide="$repository/docs/lan-access.md"
ssh_config="$work/ssh_config"

server_archive="$(echo "$candidate"/kestral-*-linux-x86_64-server.tar.gz)"
client_archive="$(echo "$candidate"/kestral-browser-client-*.zip)"
release="$(jq -r '.release // ""' "$candidate/candidate.json")"

backend="$work/backend-files"
browser="$work/browser-files"
mkdir -p "$backend" "$browser"

cp "$server_archive" "$backend/server.tar.gz"
cp "$client_archive" "$backend/client.zip"
cp -r "$candidate/app" "$backend/app"
cp "$here/fake-model.mjs" "$here/provision-backend.sh" "$backend/"
node "$here/runbook.mjs" "$guide" caddyfile > "$backend/Caddyfile"
node "$here/runbook.mjs" "$guide" ini > "$backend/kestral.service"
if [ "$release" = "v0.1.0-alpha.1" ]; then
  # The guide names one exception for the published client's inline script.
  hash="$(grep -o "'sha256-[A-Za-z0-9+/]*='" "$guide" | sort -u)"
  sed -i "s#script-src 'self'#script-src 'self' $hash#" "$backend/Caddyfile"
  touch "$backend/secret-service"
fi

cp "$here/browser-server.mjs" "$here/provision-browser.sh" "$browser/"
echo "$playwright_version" > "$browser/playwright-version"
cp -r "$(dirname "$(dirname "$(readlink -f "$(command -v node)")")")" "$browser/node"

copy() { tar -C "$2" -cf - . | ssh -F "$ssh_config" "$1" 'mkdir -p qualification && tar -C qualification -xf -'; }
copy backend "$backend"
copy browser "$browser"
ssh -F "$ssh_config" backend 'bash qualification/provision-backend.sh qualification' > "$evidence/provision-backend.log" 2>&1 &
backend_job=$!
ssh -F "$ssh_config" browser 'bash qualification/provision-browser.sh qualification' > "$evidence/provision-browser.log" 2>&1 \
  || { tail -50 "$evidence/provision-browser.log" >&2; exit 1; }
wait "$backend_job" || { tail -50 "$evidence/provision-backend.log" >&2; exit 1; }

npm install --silent --no-save --no-fund --no-audit --prefix "$here" "playwright@$playwright_version"

mkdir -p "$work/client" "$work/server"
unzip -qo "$client_archive" -d "$work/client"
tar -xzf "$server_archive" -C "$work/server" --strip-components=1
node "$here/configure.mjs" "$work" "$candidate" > "$work/config.json"

ssh -F "$ssh_config" -N -L 9333:127.0.0.1:9333 browser &
forward=$!
trap 'kill "$forward" 2>/dev/null || true' EXIT
status=0
for scenario in split-deployment lan-access; do
  node "$here/$scenario.mjs" "$work/config.json" "$evidence/$scenario.json" || { status=$?; break; }
done
if [ "$status" -ne 0 ]; then
  ssh -F "$ssh_config" backend 'sudo journalctl --no-pager -u kestral -u caddy -u qualification-model' > "$evidence/backend.log" || true
  ssh -F "$ssh_config" browser 'sudo journalctl --no-pager -u qualification-browser' > "$evidence/browser.log" || true
fi
exit "$status"
