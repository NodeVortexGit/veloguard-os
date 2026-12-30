#!/bin/bash
# iso/test/fake-wifi.sh up SSID PASSWORD | down — a simulated Wi-Fi router for a
# VM without a Wi-Fi card. Run it IN the guest, as root (qga.py sh …).
#
# mac80211_hwsim gives the guest two radios. One stays with the system under
# test (its NetworkManager sees an ordinary Wi-Fi card); the other goes into a
# network namespace of its own with an access point and a DHCP server, so it
# is a separate box to everything else — with both radios in one place,
# NetworkManager happily uses the router's own radio to connect to it.
# (c) VeloGuardOS — IVELINYTBG1
set -eu
NS=fakeap D=/run/fake-wifi
down() {
  for f in "$D"/*.pid; do [ -f "$f" ] && kill "$(cat "$f")" 2>/dev/null || true; done
  ip netns del "$NS" 2>/dev/null || true
  modprobe -r mac80211_hwsim 2>/dev/null || true
  rm -rf "$D"
}
case "${1:-}" in
  down) down; exit 0 ;;
  up) [ $# -eq 3 ] && [ "${#3}" -ge 8 ] || { echo "fake-wifi.sh up SSID PASSWORD (8+ characters)" >&2; exit 2; } ;;
  *) echo "usage: fake-wifi.sh up SSID PASSWORD | down" >&2; exit 2 ;;
esac
down; mkdir -p "$D"
modprobe mac80211_hwsim radios=2
for _ in $(seq 20); do [ "$(ls /sys/class/ieee80211 | wc -l)" -ge 2 ] && break; sleep 0.5; done
phy="$(ls /sys/class/ieee80211 | sort -V | tail -1)"
ip netns add "$NS"
iw phy "$phy" set netns name "$NS"
in_ns() { ip netns exec "$NS" "$@"; }
dev="$(in_ns iw dev | awk '/Interface/ {print $2; exit}')"
wpa_passphrase "$2" "$3" | sed -n 's/^\s*psk=\([0-9a-f]\{64\}\)$/\1/p' > "$D/psk"
cat > "$D/ap.conf" <<CONF
network={
  ssid="$2"
  mode=2
  frequency=2437
  proto=RSN
  key_mgmt=WPA-PSK
  pairwise=CCMP
  psk=$(cat "$D/psk")
}
CONF
in_ns ip link set lo up
in_ns ip addr add 10.77.0.1/24 dev "$dev"
in_ns ip link set "$dev" up
in_ns wpa_supplicant -B -P "$D/ap.pid" -i "$dev" -D nl80211 -c "$D/ap.conf" >/dev/null
in_ns dnsmasq --no-resolv --port=0 --interface="$dev" --bind-interfaces \
  --dhcp-range=10.77.0.10,10.77.0.90,1h --pid-file="$D/dhcp.pid" --dhcp-leasefile="$D/leases"
echo "router \"$2\" is up on $dev (in the namespace $NS)"
