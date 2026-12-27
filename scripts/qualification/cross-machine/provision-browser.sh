#!/usr/bin/env bash
# Prepares machine B as the owner's other device. Runs on machine B.
#
# Usage: provision-browser.sh <directory with browser-server.mjs, node/ and playwright-version>
set -euo pipefail

cd "$1"
export PATH="$PWD/node/bin:$PATH"
npm install --silent --no-fund --no-audit "playwright@$(cat playwright-version)"
npx playwright install --with-deps --no-shell chromium
sudo apt-get install -yq --no-install-recommends bind9-dnsutils libnss3-tools
sudo tee /etc/systemd/system/qualification-browser.service >/dev/null <<EOF
[Service]
User=$USER
WorkingDirectory=$PWD
ExecStart=$PWD/node/bin/node browser-server.mjs
EOF
sudo systemctl start qualification-browser
