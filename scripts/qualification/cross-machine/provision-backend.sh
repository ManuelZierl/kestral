#!/usr/bin/env bash
# Sets up machine A by following docs/lan-access.md. Runs on machine A.
#
# Usage: provision-backend.sh <directory>, which contains
#   server.tar.gz, client.zip   the exact release archives
#   Caddyfile, kestral.service  taken literally from docs/lan-access.md
#   app/, fake-model.mjs        the custom app and the scripted model
#   secret-service              optional: also run an unlocked Secret Service
set -euo pipefail

cd "$1"
sudo apt-get update -q
sudo DEBIAN_FRONTEND=noninteractive apt-get install -yq --no-install-recommends caddy unzip

sudo adduser --disabled-password --gecos "" kestral
sudo mkdir -p /opt/kestral /srv/kestral/browser-client
sudo tar -xzf server.tar.gz -C /opt/kestral --strip-components=1 --no-same-owner
sudo unzip -q client.zip -d /srv/kestral/browser-client
sudo cp Caddyfile /etc/caddy/Caddyfile
sudo cp kestral.service /etc/systemd/system/kestral.service
sudo cp -r app /srv/qualification-app
sudo cp fake-model.mjs /srv/fake-model.mjs

if [ -e secret-service ]; then
  # Provider credentials need an unlocked Secret Service. An owner's login
  # session provides one; this headless service starts its own.
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -yq --no-install-recommends dbus-daemon gnome-keyring
  sudo mkdir -p /etc/systemd/system/kestral.service.d
  sudo tee /etc/systemd/system/kestral.service.d/secret-service.conf >/dev/null <<'EOF'
[Service]
ExecStart=
ExecStart=/usr/bin/dbus-run-session -- /bin/bash -c "printf qualification | gnome-keyring-daemon --unlock --components=secrets && exec /opt/kestral/host-server"
EOF
fi

sudo tee /etc/systemd/system/qualification-model.service >/dev/null <<'EOF'
[Service]
DynamicUser=yes
ExecStart=/opt/kestral/provider-worker/runtime/node /srv/fake-model.mjs
EOF
sudo caddy validate --config /etc/caddy/Caddyfile
sudo systemctl daemon-reload
sudo systemctl start qualification-model
sudo systemctl enable --now kestral
sudo systemctl reload caddy
