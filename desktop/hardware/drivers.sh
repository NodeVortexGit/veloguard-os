#!/usr/bin/env bash
#
# drivers.sh — install what this machine's hardware plan adds (veloguard-hwplan
# --add): driver packages a rule in plan.toml wants (NVIDIA's for a GSP GPU,
# broadcom-wl for a wl-only chip, prime-run on hybrid graphics…) and firmware
# a device here needs that no installed package holds (a family the installer
# dropped, for hardware plugged in since).
#
# From the disc's driver depot (/opt/veloguard/drivers, a signed local repo)
# when it has them — offline — else from the network.
#
#   drivers.sh            depot, then network
#   drivers.sh --offline  the depot only (the installer: no network, no waiting)
#
# Run by all.sh (as root, with lib.sh's helpers); exits 0 when nothing is left
# to add, 1 when something couldn't be.
# (c) VeloGuardOS — IVELINYTBG1
set -uo pipefail
OFFLINE=0; [ "${1:-}" = --offline ] && OFFLINE=1
HWPLAN="$(command -v veloguard-hwplan || echo /opt/veloguard/bin/veloguard-hwplan)"
DEPOT="${VELOGUARD_DRIVER_DEPOT:-/opt/veloguard/drivers}"
[ -x "$HWPLAN" ] || { echo "drivers: no veloguard-hwplan — skipping"; exit 0; }

mapfile -t want < <("$HWPLAN" --add 2>/dev/null)
((${#want[@]})) || { echo "drivers: nothing to add"; exit 0; }
echo "drivers: the plan adds: ${want[*]}"

# 1. the depot: a pacman repo of its own, signatures required (Arch's keys)
left=("${want[@]}")
if [ -f "$DEPOT/veloguard-drivers.db" ]; then
  conf="$(mktemp)"
  trap 'rm -f "$conf"' EXIT
  {
    sed -n '/^\[options\]/,/^\[/p' /etc/pacman.conf | sed '$d'
    printf '\n[veloguard-drivers]\nSigLevel = Required DatabaseOptional\nServer = file://%s\n' "$DEPOT"
  } > "$conf"
  have=()
  mapfile -t inrepo < <(pacman --config "$conf" -Sl veloguard-drivers 2>/dev/null | awk '{print $2}')
  for p in "${want[@]}"; do
    printf '%s\n' "${inrepo[@]}" | grep -qxF "$p" && have+=("$p")
  done
  if ((${#have[@]})); then
    echo "drivers: from the depot: ${have[*]}"
    # -Sy on this config refreshes only the depot's own database
    if pacman --config "$conf" -Sy --noconfirm --needed "${have[@]}"; then
      left=()
      for p in "${want[@]}"; do printf '%s\n' "${have[@]}" | grep -qxF "$p" || left+=("$p"); done
    else
      echo "drivers: the depot install failed" >&2
    fi
  fi
fi
((${#left[@]})) || exit 0
if [ "$OFFLINE" = 1 ]; then
  echo "drivers: left for the first online boot: ${left[*]}"
  exit 0
fi
echo "drivers: from the network: ${left[*]}"
if declare -F vg_pkg_add >/dev/null; then vg_pkg_add "${left[@]}"; else pacman -S --noconfirm --needed "${left[@]}"; fi
