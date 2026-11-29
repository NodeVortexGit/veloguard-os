#!/usr/bin/env bash
#
# install-tree.sh — where VeloGuardOS's own files go, for the ISO and for
# updates: ONE layout, so an updated system matches a fresh install.
#
#   install-tree.sh --src REPO --root DIR --mode live        # iso/build.sh: the live image
#   install-tree.sh --src REPO --root DIR --mode installed   # veloguard-upgrade: an installed system
#
# DIR must not have /opt/veloguard yet (a fresh profile or staging tree).
#
# 'installed' leaves out what only the live session has, i.e. what the
# installer strips from the target (calamares-target-cleanup.sh): the
# installer itself, its launcher and polkit rule, the live hostname, and the
# hardware probe that feeds the installer's Desktop page. Everything else the
# live session's own setup creates (the live user, autologin, passwordless
# sudo, which display manager, which services are on) stays in build.sh:
# that is the ISO's business, never an update's.
#
#   --lenient   sources that don't exist are skipped (an older release's tree,
#               staged as the merge base for a first update)
set -euo pipefail
SRC="" ROOT="" MODE="" LENIENT=0
while [ $# -gt 0 ]; do
  case "$1" in
    --src)     SRC="${2:-}"; shift 2 ;;
    --root)    ROOT="${2:-}"; shift 2 ;;
    --mode)    MODE="${2:-}"; shift 2 ;;
    --lenient) LENIENT=1; shift ;;
    *) echo "install-tree.sh: unknown argument $1" >&2; exit 2 ;;
  esac
done
case "$MODE" in live|installed) ;; *) echo "install-tree.sh: --mode live|installed" >&2; exit 2 ;; esac
[ -d "$SRC/veloguard" ] && [ -n "$ROOT" ] || { echo "install-tree.sh: --src REPO --root DIR" >&2; exit 2; }
[ ! -e "$ROOT/opt/veloguard" ] || { echo "install-tree.sh: $ROOT/opt/veloguard exists — want a fresh root" >&2; exit 2; }
R="$ROOT"

# (lenient: an older tree may lack a source — skip it instead of failing)
src() { [ -e "$1" ] || [ -L "$1" ] || { [ "$LENIENT" -eq 1 ] && return 1; }; return 0; }

# 3.6 our self-built packages (the Hyprland fork, Albert) — kept on the system:
#     an installed system has no [veloguard] repo, and the installer's "add a
#     desktop later" path reinstalls them from /usr/share/veloguard/repo.
install -d "$R/usr/share/veloguard/repo"
if compgen -G "$SRC/iso/pkgs/hyprland-multicursor-[0-9]*.pkg.tar.zst" >/dev/null; then
  cp "$SRC/iso/pkgs/"hyprland-multicursor-[0-9]*.pkg.tar.zst "$R/usr/share/veloguard/repo/"
elif [ "$LENIENT" -eq 0 ]; then
  echo "install-tree.sh: iso/pkgs has no hyprland-multicursor package" >&2; exit 1
fi
cp "$SRC/iso/pkgs/"albert-[0-9]*.pkg.tar.zst "$R/usr/share/veloguard/repo/" 2>/dev/null || true

# 4. the guard
mkdir -p "$R/opt"
cp -r "$SRC/veloguard"      "$R/opt/veloguard"
if src "$SRC/Bulgarian_Mode"; then cp -r "$SRC/Bulgarian_Mode" "$R/opt/Bulgarian_Mode"; fi
rm -rf "$R/opt/veloguard/.venv"
find "$R/opt/veloguard" -name __pycache__ -type d -exec rm -rf {} + 2>/dev/null || true

# 5. the static overlay
[ -d "$SRC/iso/airootfs" ] && cp -r "$SRC/iso/airootfs/." "$R/"
if [ "$MODE" = installed ]; then
  rm -rf "$R/etc/calamares"
  rm -f  "$R/etc/hostname" \
         "$R/usr/share/applications/install-to-disk.desktop" \
         "$R/usr/share/applications/install-to-disk-advanced.desktop" \
         "$R/etc/polkit-1/rules.d/49-veloguard-live-calamares.rules"
fi

# 5a. the desktop layer (see desktop/README.md):
#     shipped defaults -> /usr/share/veloguard/desktop, themes, hardware, agents;
#     per-user skel -> /etc/skel (seeds NEW accounts only); helpers -> /usr/local/bin
mkdir -p "$R/usr/share/veloguard" "$R/etc/skel/.config" "$R/usr/local/bin"
cp -r "$SRC/desktop/defaults" "$R/usr/share/veloguard/desktop"
cp -r "$SRC/desktop/themes"   "$R/usr/share/veloguard/themes"
if src "$SRC/desktop/hardware"; then cp -r "$SRC/desktop/hardware" "$R/usr/share/veloguard/hardware"; fi
if src "$SRC/desktop/agents";   then cp -r "$SRC/desktop/agents"   "$R/usr/share/veloguard/agents"; fi
# VeloGuard's GNOME Shell extension (inert until a GNOME install enables it)
if src "$SRC/desktop/defaults/gnome/veloguard@veloguardos"; then
  install -d "$R/usr/share/gnome-shell/extensions"
  cp -r "$SRC/desktop/defaults/gnome/veloguard@veloguardos" "$R/usr/share/gnome-shell/extensions/"
fi
# the desktop package set, so a headless install knows what to remove; both
# lists, so an upgrade can tell which packages a release newly adds
install -Dm644 "$SRC/desktop/packages.desktop" "$R/usr/share/veloguard/packages.desktop"
if src "$SRC/iso/packages.extra"; then install -Dm644 "$SRC/iso/packages.extra" "$R/usr/share/veloguard/packages.extra"; fi
cp -r "$SRC/desktop/skel/.config/." "$R/etc/skel/.config/"
[ -d "$SRC/desktop/skel/.local" ] && cp -a "$SRC/desktop/skel/.local" "$R/etc/skel/"
for b in "$SRC/desktop/bin/"*; do
  [ -f "$b" ] || continue                          # (a stray __pycache__ is no helper)
  install -Dm755 "$b" "$R/usr/local/bin/$(basename "$b")"
done
# the active theme on the very first login (useradd copies /etc/skel, links too)
mkdir -p "$R/etc/skel/.config/veloguard"
ln -sfn /usr/share/veloguard/themes/frost "$R/etc/skel/.config/veloguard/current"

# 6. the guard's tools on PATH (the launcher cd's into /opt/veloguard)
for b in veloguard veloguard-install veloguard-install-gui veloguard-vpn veloguard-vpn-ui \
         veloguard-wifi-doctor veloguard-wifi-autodetect veloguard-wifi-trust \
         veloguard-update veloguard-upgrade veloguard-netwatch veloguard-netid \
         veloguard-bulgarian-mode veloguard-mcp; do
  [ -e "$SRC/veloguard/bin/$b" ] || continue
  ln -sf "/opt/veloguard/bin/$b" "$R/usr/local/bin/$b"
done
install -Dm644 "$SRC/veloguard/ui/bulgarian-mode.desktop" \
  "$R/usr/share/applications/bulgarian-mode.desktop"

# 6b. the offline kernel updater (apply-on-reboot; the restart prompt opts in)
ln -sf /opt/veloguard/provision/veloguard-apply-staged-kernel "$R/usr/local/bin/veloguard-apply-staged-kernel"
ln -sf /opt/veloguard/provision/veloguard-restart-check       "$R/usr/local/bin/veloguard-restart-check"
ln -sf /opt/veloguard/provision/veloguard-arm-offline-update  "$R/usr/local/bin/veloguard-arm-offline-update"
install -Dm644 "$SRC/veloguard/provision/veloguard-offline-update.service" \
  "$R/etc/systemd/system/veloguard-offline-update.service"
mkdir -p "$R/etc/systemd/system/system-update.target.wants"
ln -sf /etc/systemd/system/veloguard-offline-update.service \
  "$R/etc/systemd/system/system-update.target.wants/veloguard-offline-update.service"

# 7. the guard's units (which of the SYSTEM's services are on — NetworkManager,
#    the display manager, the masks — is build.sh's, not this layout's)
mkdir -p "$R/etc/systemd/system/multi-user.target.wants" "$R/etc/systemd/system/timers.target.wants"
# Wi-Fi auto-protect: NM runs the dispatcher hook on every Wi-Fi "up" (root-owned, 0755)
install -Dm755 "$SRC/veloguard/provision/veloguard-nm-dispatcher" \
  "$R/etc/NetworkManager/dispatcher.d/90-veloguard"
install -Dm644 "$SRC/veloguard/provision/veloguard-update.service" "$R/etc/systemd/system/veloguard-update.service"
install -Dm644 "$SRC/veloguard/provision/veloguard-update.timer"   "$R/etc/systemd/system/veloguard-update.timer"
ln -sf /etc/systemd/system/veloguard-update.timer "$R/etc/systemd/system/timers.target.wants/veloguard-update.timer"
# privacy: the data-broker opt-out timer (no-ops until the user sets an identity)
chmod +x "$R/opt/veloguard/provision/veloguard-privacy-optout.sh" 2>/dev/null || true
if src "$SRC/veloguard/provision/veloguard-privacy.service"; then
  install -Dm644 "$SRC/veloguard/provision/veloguard-privacy.service" "$R/etc/systemd/system/veloguard-privacy.service"
  install -Dm644 "$SRC/veloguard/provision/veloguard-privacy.timer"   "$R/etc/systemd/system/veloguard-privacy.timer"
  ln -sf /etc/systemd/system/veloguard-privacy.timer "$R/etc/systemd/system/timers.target.wants/veloguard-privacy.timer"
fi
# the live session's hardware probe (hw.js for the installer's Desktop page);
# the tool itself stays on PATH for humans
if [ "$MODE" = live ]; then
  install -Dm644 "$SRC/veloguard/provision/veloguard-hwprobe.service" "$R/etc/systemd/system/veloguard-hwprobe.service"
  ln -sf /etc/systemd/system/veloguard-hwprobe.service \
    "$R/etc/systemd/system/multi-user.target.wants/veloguard-hwprobe.service"
fi
ln -sf /opt/veloguard/provision/veloguard-hwprobe "$R/usr/local/bin/veloguard-hwprobe"
# the headless SSH link (inert without /etc/veloguard/ssh-link.conf)
for u in veloguard-ssh-link.service veloguard-ssh-link-issue.path veloguard-ssh-link-issue.service; do
  if src "$SRC/veloguard/provision/$u"; then install -Dm644 "$SRC/veloguard/provision/$u" "$R/etc/systemd/system/$u"; fi
done
ln -sf /opt/veloguard/provision/veloguard-ssh-link "$R/usr/local/bin/veloguard-ssh-link"
# hardware/driver setup — the first-boot retry when the install was offline
install -Dm644 "$SRC/veloguard/provision/veloguard-hardware.service" "$R/etc/systemd/system/veloguard-hardware.service"
ln -sf /etc/systemd/system/veloguard-hardware.service \
  "$R/etc/systemd/system/multi-user.target.wants/veloguard-hardware.service"

# 7.4 identity: Arch's filesystem package ships its own os-release, so an
#     overlay file would be clobbered — a boot-time service puts ours back
cat > "$R/etc/systemd/system/veloguard-branding.service" <<'UNIT'
[Unit]
Description=VeloGuardOS identity branding
Before=sddm.service display-manager.service
ConditionPathExists=!/var/lib/veloguard/.branded
[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/bin/bash -c 'cp -f /opt/veloguard/branding/os-release /usr/lib/os-release; mkdir -p /var/lib/veloguard; touch /var/lib/veloguard/.branded'
[Install]
WantedBy=multi-user.target
UNIT
ln -sf /etc/systemd/system/veloguard-branding.service \
  "$R/etc/systemd/system/multi-user.target.wants/veloguard-branding.service"

# Wi-Fi on any hardware: the boot-time autodetect service
install -Dm644 "$SRC/veloguard/provision/veloguard-wifi-autodetect.service" \
  "$R/etc/systemd/system/veloguard-wifi-autodetect.service"
ln -sf /etc/systemd/system/veloguard-wifi-autodetect.service \
  "$R/etc/systemd/system/multi-user.target.wants/veloguard-wifi-autodetect.service"
