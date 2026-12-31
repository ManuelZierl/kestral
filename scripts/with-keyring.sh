#!/bin/sh
# Runs a command with an empty, unlocked Secret Service of its own, for tests on
# a Linux computer without a desktop session. Needs dbus and gnome-keyring.
#   scripts/with-keyring.sh npm run test:e2e
set -eu
if [ -z "${KESTRAL_TEST_KEYRING:-}" ]; then
  KESTRAL_TEST_KEYRING=$(mktemp -d)
  export KESTRAL_TEST_KEYRING
  trap 'rm -rf "$KESTRAL_TEST_KEYRING"' EXIT
  # Without the usual service folders, nothing else of a desktop starts.
  cat >"$KESTRAL_TEST_KEYRING/bus.conf" <<BUS
<!DOCTYPE busconfig PUBLIC "-//freedesktop//DTD D-Bus Bus Configuration 1.0//EN"
 "http://www.freedesktop.org/standards/dbus/1.0/busconfig.dtd">
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=$KESTRAL_TEST_KEYRING</listen>
  <policy context="default">
    <allow send_destination="*" eavesdrop="true"/>
    <allow eavesdrop="true"/>
    <allow own="*"/>
  </policy>
</busconfig>
BUS
  dbus-run-session --config-file="$KESTRAL_TEST_KEYRING/bus.conf" -- "$0" "$@"
  exit
fi
# The daemon keeps its keys below this folder and nowhere else.
printf 'test' | XDG_DATA_HOME="$KESTRAL_TEST_KEYRING" XDG_RUNTIME_DIR="$KESTRAL_TEST_KEYRING" \
  gnome-keyring-daemon --unlock --components=secrets >/dev/null
"$@"
