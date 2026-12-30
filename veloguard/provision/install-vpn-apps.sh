#!/usr/bin/env bash
#
# install-vpn-apps.sh — Proton VPN's official app, the one provider app the guard
# menu and auto-protect connect through (veloguard-vpn connect proton).
# Run by the installer (Calamares, in the target chroot) for the new account:
#
#   sudo install-vpn-apps.sh [--user NAME] [--headless | --desktop NAME] [proton]
#
#   proton     Arch [extra]: proton-vpn-gtk-app + proton-vpn-cli (CLI only headless)
#
# Proton is the only VPN provider VeloGuard supports (NordVPN and Surfshark were
# dropped in 0.2). Any WireGuard server still works through
# `veloguard-vpn import <file>`. Signing in to the app is yours, once —
# VPN… ▸ Connect: Proton VPN walks you through it.
set -uo pipefail
say()  { printf '\033[1;36m[veloguard]\033[0m %s\n' "$*"; }
warn() { printf '\033[1;33m[veloguard]\033[0m %s\n' "$*" >&2; }
[ "$(id -u)" -eq 0 ] || { warn "run as root"; exit 1; }

STEP_TIMEOUT=900

U=""; headless=0; want=()
while [ $# -gt 0 ]; do
  case "$1" in
    --user)     U="${2:-}"; shift 2 ;;
    --headless) headless=1; shift ;;
    --desktop)  [ "${2:-}" = headless ] && headless=1; shift 2 ;;   # the installer's Desktop page
    -h|--help)  sed -n '3,14p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    -*)         warn "unknown option $1"; exit 2 ;;
    *)          want+=("$1"); shift ;;
  esac
done
[ -n "$U" ] || U="${SUDO_USER:-}"
[ -n "$U" ] || U="$(getent passwd | awk -F: '$3 >= 1000 && $3 < 60000 {print $1; exit}')"
getent passwd "$U" >/dev/null 2>&1 && [ "$U" != root ] || { warn "pass --user NAME (the desktop account)"; exit 1; }
[ ${#want[@]} -gt 0 ] || want=(proton)

pkgs() { timeout -s INT -k 30 "$STEP_TIMEOUT" pacman -S --noconfirm --needed "$@"; }

install_proton() {
  if [ "$headless" -eq 1 ]; then pkgs proton-vpn-cli; else pkgs proton-vpn-gtk-app proton-vpn-cli; fi
}

failed=()
for a in "${want[@]}"; do
  case "$a" in
    proton) ;;
    nord|surfshark) say "$a: no longer supported — Proton is VeloGuard's VPN (skipped)"; continue ;;
    *) warn "unknown VPN app '$a'"; failed+=("$a"); continue ;;
  esac
  say "installing the $a VPN app…"
  if "install_$a"; then say "$a: ready"; else warn "$a: not installed"; failed+=("$a"); fi
done
if [ ${#failed[@]} -eq 0 ]; then say "Proton VPN ready — sign in once from VPN… ▸ Connect"; exit 0; fi
warn "not installed: ${failed[*]} — later: veloguard-vpn app proton install"
exit 1
