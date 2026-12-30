#!/usr/bin/env bash
#
# calamares-hardware — this machine's drivers, DURING installation, offline
# (in the target chroot; nothing downloaded, nothing waited for):
#
#   1. the hardware plan (veloguard-hwplan, desktop/hardware/plan.toml): the
#      disc carries every driver and firmware family so it boots anything; the
#      new system keeps only what THIS machine's devices need — the rest of
#      the firmware, the other GPU vendors' drivers, the other CPU's
#      microcode, guest tools on bare metal… are removed (~150–400 MiB)
#   2. what the plan adds, from the disc's driver depot (NVIDIA's driver on a
#      disc that carries it, broadcom-wl for a wl-only chip)
#   3. the hardware layer's settings (desktop/hardware/*.sh) with
#      VELOGUARD_HW_OFFLINE=1: no system upgrade, no downloads
#
#   calamares-hardware.sh <user>
#
# The first boot with a network finishes the rest (veloguard-hardware.service:
# the upgrade, drivers the depot didn't have) — so .hardware-done is NOT
# stamped here. Never fails the installation.
set -u
U="${1:-}"
HW=/usr/share/veloguard/hardware/all.sh
HWPLAN=/opt/veloguard/bin/veloguard-hwplan
LOG=/var/log/veloguard-hardware.log
[ -f "$HW" ] || { echo "no hardware layer at $HW — first boot will handle drivers"; exit 0; }
echo "machine: $(/opt/veloguard/provision/veloguard-hwprobe --human | tr '\n' ';')"

if [ -x "$HWPLAN" ]; then
  mkdir -p /var/lib/veloguard
  "$HWPLAN" --json > /var/lib/veloguard/hardware-plan.json 2>/dev/null || true
  "$HWPLAN" | sed 's/^/  /'
  mapfile -t drop < <("$HWPLAN" --drop 2>/dev/null)
  if ((${#drop[@]})); then
    # -dd: the plan already checked that nothing kept needs them
    if pacman -Rdd --noconfirm "${drop[@]}" >>"$LOG" 2>&1; then
      echo "removed (not needed here): ${drop[*]}"
    else
      echo "couldn't remove the unneeded drivers — they stay (see $LOG)"
    fi
  fi
else
  echo "no veloguard-hwplan on this disc — every driver stays"
fi

# Finish inside Calamares' deadline on our own terms: at the deadline Calamares
# kills only this script, and pacman would keep running in the target while
# the next steps — and the final unmount — go ahead. timeout(1) signals the
# whole process group; SIGINT lets pacman abort and unlock.
if VELOGUARD_HW_USER="$U" VELOGUARD_HW_SKIP_INITRAMFS=1 VELOGUARD_HW_OFFLINE=1 \
     timeout -s INT -k 60 600 bash "$HW"; then
  echo "drivers set up from the disc; the first online boot finishes the rest"
else
  echo "hardware step incomplete (rc=$?) — veloguard-hardware.service retries on first boot"
fi
exit 0
