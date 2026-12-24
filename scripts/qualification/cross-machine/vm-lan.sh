#!/usr/bin/env bash
# Creates a private LAN with two KVM virtual machines on one Linux runner.
#
#   machine A "backend"  192.168.1.20   the Kestral host and its HTTPS proxy
#   machine B "browser"  192.168.1.50   the owner's other device
#   router (this runner) 192.168.1.1    DHCP reservations, local DNS, NAT
#                        10.99.0.1      a guest device outside the owner's subnet
#                        192.168.1.66   an impostor with its own certificate
#
# The machines share no filesystem, kernel, network namespace or machine
# identity. The bridge has no physical port, so nothing is reachable from
# outside this runner.
#
# Usage: vm-lan.sh <work directory>
# Writes <work directory>/ssh_config with the hosts `backend` and `browser`.
set -euo pipefail

work="$(mkdir -p "$1" && cd "$1" && pwd)"
image_url="https://cloud-images.ubuntu.com/noble/current"
image="noble-server-cloudimg-amd64.img"

test -e /dev/kvm || { echo "KVM is not available on this machine" >&2; exit 1; }
sudo apt-get update -q
sudo apt-get install -yq --no-install-recommends cloud-image-utils dnsmasq-base qemu-system-x86 qemu-utils

cd "$work"
curl --fail --silent --show-error --location --retry 3 --remote-name-all "$image_url/$image" "$image_url/SHA256SUMS"
grep -F "*$image" SHA256SUMS | sha256sum --strict --check -
ssh-keygen -q -t ed25519 -N "" -f id_ed25519

sudo ip link add kestral-lan type bridge
sudo ip address add 192.168.1.1/24 dev kestral-lan
sudo ip address add 10.99.0.1/24 dev kestral-lan
sudo ip address add 192.168.1.66/24 dev kestral-lan
sudo ip link set kestral-lan up

# Machines may reach the Internet for packages; nothing can reach them.
uplink="$(ip -4 route show default | awk '{print $5; exit}')"
sudo sysctl -qw net.ipv4.ip_forward=1
sudo iptables -I FORWARD -i kestral-lan -j ACCEPT
sudo iptables -I FORWARD -o kestral-lan -m conntrack --ctstate RELATED,ESTABLISHED -j ACCEPT
sudo iptables -I FORWARD -i kestral-lan -o kestral-lan -j ACCEPT
sudo iptables -t nat -A POSTROUTING -s 192.168.1.0/24 -o "$uplink" -j MASQUERADE

sudo dnsmasq --conf-file=/dev/null --pid-file="$work/dnsmasq.pid" --log-facility="$work/dnsmasq.log" \
  --user=root --interface=kestral-lan --except-interface=lo --bind-interfaces --no-hosts \
  --dhcp-range=192.168.1.100,192.168.1.150,1h --dhcp-leasefile="$work/dnsmasq.leases" \
  --dhcp-host=52:54:00:4b:53:20,192.168.1.20 --dhcp-host=52:54:00:4b:53:50,192.168.1.50 \
  --local=/home.arpa/ --hostsdir="$(mkdir -p "$work/hosts" && echo "$work/hosts")"
echo "192.168.1.20 kestral.home.arpa" | sudo tee "$work/hosts/kestral" >/dev/null

openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 \
  -subj /CN=kestral.home.arpa -addext subjectAltName=DNS:kestral.home.arpa \
  -keyout impostor.key -out impostor.crt 2>/dev/null
sudo setsid openssl s_server -accept 192.168.1.66:443 -cert impostor.crt -key impostor.key -www \
  >impostor.log 2>&1 </dev/null &

boot() { # <name> <last address octet>
  local name="$1" octet="$2"
  printf '#cloud-config\nhostname: %s\nssh_authorized_keys: ["%s"]\n' "$name" "$(cat id_ed25519.pub)" > "$name-user-data"
  cloud-localds "$name-seed.img" "$name-user-data"
  qemu-img create -q -f qcow2 -b "$image" -F qcow2 "$name.qcow2" 16G
  sudo ip tuntap add "kestral-$octet" mode tap
  sudo ip link set "kestral-$octet" master kestral-lan up
  sudo qemu-system-x86_64 -name "$name" -enable-kvm -cpu host -smp 2 -m 4096 -display none -daemonize \
    -serial "file:$work/$name-console.log" -pidfile "$work/$name.pid" \
    -drive "file=$name.qcow2,if=virtio" -drive "file=$name-seed.img,if=virtio,format=raw" \
    -netdev "tap,id=lan,ifname=kestral-$octet,script=no,downscript=no" \
    -device "virtio-net-pci,netdev=lan,mac=52:54:00:4b:53:$octet"
  cat >> ssh_config <<EOF
Host $name
  HostName 192.168.1.$octet
  User ubuntu
  IdentityFile $work/id_ed25519
  IdentitiesOnly yes
  UserKnownHostsFile $work/known_hosts
  StrictHostKeyChecking accept-new
  ConnectTimeout 5
  LogLevel ERROR
EOF
}
: > ssh_config
boot backend 20
boot browser 50

for name in backend browser; do
  for _ in $(seq 60); do
    if ssh -F ssh_config "$name" true 2>/dev/null; then break; fi
    sleep 2
  done
  ssh -F ssh_config "$name" 'cloud-init status --wait'
done
