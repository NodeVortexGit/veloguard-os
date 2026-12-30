#!/usr/bin/env bash
# Build a VeloGuardOS live ISO = archiso's official 'releng' profile (which
# carries the correct BIOS+UEFI boot configs) + our overlay (packages, the guard
# at /opt/veloguard, enabled services, Bulgarian Mode). Run on Arch / an Arch
# container, as root. Same script used by CI and for local builds.
#
#   pacman -Sy --needed archiso
#   bash iso/build.sh            # the regular ISO  → ./out/veloguardos-*.iso
#   bash iso/build.sh vm         # for virtual machines → ./out/veloguardos-vm-*.iso
#   bash iso/build.sh all        # both, one after the other
#   (FLAVOUR=vm, OUT=…, WORK=…, PROFILE=… work too)
#
# A flavour is iso/flavours/<name>/: flavour.conf (which desktop is on the disc,
# its display manager, the ISO's name), packages.add / packages.drop, and an
# airootfs/ overlay. The regular one is VeloGuard Hyprland on real hardware;
# vm is GNOME with guest tools for every common hypervisor.
set -eu
REPO="$(cd "$(dirname "$0")/.." && pwd)"
FLAVOUR="${1:-${FLAVOUR:-regular}}"
if [ "$FLAVOUR" = all ]; then
  for f in regular vm; do FLAVOUR="$f" WORK="${WORK:-$REPO/work}/$f" bash "$0" "$f"; done
  exit 0
fi
[[ "$FLAVOUR" =~ ^[a-z0-9][a-z0-9-]*$ ]] && [ -f "$REPO/iso/flavours/$FLAVOUR/flavour.conf" ] \
  || { echo "ERROR: no flavour '$FLAVOUR' (iso/flavours/*/flavour.conf: $(ls "$REPO/iso/flavours" | tr '\n' ' '))" >&2; exit 2; }
FDIR="$REPO/iso/flavours/$FLAVOUR"
fconf() {   # fconf KEY DEFAULT — flavour.conf is KEY=value lines, read, never sourced
  local v
  v="$(sed -n "s/^$1=\"\{0,1\}\([^\"]*\)\"\{0,1\}[[:space:]]*\$/\1/p" "$FDIR/flavour.conf" | head -n1)"
  printf '%s' "${v:-$2}"
}
DESKTOP="$(fconf DESKTOP hyprland)" DESKTOP_LIST="$(fconf DESKTOP_LIST packages.desktop)"
DM="$(fconf DISPLAY_MANAGER sddm)" SESSION="$(fconf SESSION hyprland)" HARDWARE="$(fconf HARDWARE yes)"
PROFILE="${PROFILE:-/tmp/vgos-profile-$FLAVOUR}"
WORK="${WORK:-$REPO/work/$FLAVOUR}"
OUT="${OUT:-$REPO/out}"
# mkarchiso skips every step whose marker it finds in WORK: a work directory
# left by another build would quietly put THAT build's system in this ISO.
if [ -d "$WORK" ] && [ -n "$(ls -A "$WORK" 2>/dev/null)" ]; then
  echo "ERROR: WORK=$WORK isn't empty — mkarchiso would reuse what's in it. Remove it or pick another." >&2
  exit 1
fi
set -x

# 1. start from the official profile (correct syslinux/ + efiboot/ configs)
rm -rf "$PROFILE"
cp -r /usr/share/archiso/configs/releng "$PROFILE"

# 2. our identity (the flavour's)
sed -i "s/^iso_name=.*/iso_name=\"$(fconf ISO_NAME veloguardos)\"/"  "$PROFILE/profiledef.sh"
sed -i "s/^iso_label=.*/iso_label=\"$(fconf ISO_LABEL VELOGUARDOS)\"/" "$PROFILE/profiledef.sh"
sed -i 's#^iso_publisher=.*#iso_publisher="VeloGuardOS <https://github.com/NodeVortexGit/veloguard-os>"#' "$PROFILE/profiledef.sh"
sed -i "s/^iso_application=.*/iso_application=\"$(fconf ISO_APPLICATION "VeloGuardOS Live")\"/" "$PROFILE/profiledef.sh"
# boot-menu titles: "Arch Linux" -> "VeloGuardOS" (the VM disc: "VeloGuardOS (VM)")
TITLE="$(fconf BOOT_TITLE VeloGuardOS)"
sed -i "s/Arch Linux/$TITLE/g" "$PROFILE"/syslinux/*.cfg 2>/dev/null || true
sed -i "s/Arch Linux/$TITLE/g" "$PROFILE"/efiboot/loader/entries/*.conf 2>/dev/null || true

# 2.5 AUR: git + base-devel ship in the image (packages.extra), so the user has
#     full MANUAL AUR out of the box: git clone <aur-url> && (cd pkg && makepkg -si)
#     The auto-built 'yay' helper kept breaking the ISO build (local-repo/pacstrap
#     fragility), so it's deferred. Post-boot one-liner to add it:
#       git clone https://aur.archlinux.org/yay.git && (cd yay && makepkg -si)

# 3. extra packages (appended to releng's base list), then the disc's desktop
#    stack (single source of truth: desktop/packages.desktop — the Omarchy-style
#    Hyprland stack — or desktop/packages.gnome), then the flavour's own
#    packages.add; what its packages.drop names comes out of the whole list.
#    Calamares is the ONE installer: releng's archinstall goes (the "advanced,
#    terminal" launcher that ran it is gone too). Comments and blank lines are
#    stripped so only package names land in the archiso list.
{
  grep -vxF archinstall "$PROFILE/packages.x86_64" || true
  cat "$REPO/iso/packages.extra"
  cat "$REPO/desktop/$DESKTOP_LIST"
  if [ -f "$FDIR/packages.add" ]; then cat "$FDIR/packages.add"; fi
} | sed 's/#.*//; s/[[:space:]]//g; /^$/d' \
  | { if [ -f "$FDIR/packages.drop" ]; then grep -vxF -f <(sed 's/#.*//; s/[[:space:]]//g; /^$/d' "$FDIR/packages.drop"); else cat; fi; } \
  | awk '!seen[$0]++' > "$PROFILE/packages.x86_64.new"
mv "$PROFILE/packages.x86_64.new" "$PROFILE/packages.x86_64"
echo "  $FLAVOUR: $(wc -l < "$PROFILE/packages.x86_64") packages, desktop $DESKTOP ($DESKTOP_LIST)"

# 3.5 local package repo: calamares (+ ckbcomp) — the GUI installer is not in
#     Arch's official repos and Chaotic-AUR dropped it, so we build it from AUR
#     once (container) and pin the package here. Hermetic: no AUR at ISO time.
if ls "$REPO/iso/pkgs/"*.pkg.tar.zst >/dev/null 2>&1; then
  printf '\n[veloguard]\nSigLevel = Optional TrustAll\nServer = file://%s\n' \
    "$REPO/iso/pkgs" >> "$PROFILE/pacman.conf"
  printf 'calamares\nckbcomp\n' >> "$PROFILE/packages.x86_64"
  echo "  local repo: $(ls "$REPO/iso/pkgs/"*.pkg.tar.zst | xargs -n1 basename | tr '\n' ' ')"
else
  # With archinstall gone, an image without Calamares can't install at all —
  # fail the build instead of shipping one.
  echo "ERROR: no iso/pkgs/*.pkg.tar.zst — the installer (calamares) would be missing" >&2
  exit 1
fi

# 3.6 our compositor (hyprland-multicursor, packages.desktop) comes from that
#     local repo too. Keep its package ON the image as well: an installed
#     system has no [veloguard] repo, and the installer's "add a desktop
#     later" path (and a headless install changing its mind) reinstalls it
#     from /usr/share/veloguard/repo.
if ! ls "$REPO/iso/pkgs/"hyprland-multicursor-[0-9]*.pkg.tar.zst >/dev/null 2>&1; then
  echo "ERROR: iso/pkgs has no hyprland-multicursor package — build it from iso/pkgs-src/hyprland-multicursor (see its PKGBUILD)" >&2
  exit 1
fi

# 4–7. VeloGuard's own files — the guard (/opt/veloguard), the overlay, the
#      desktop layer, its tools on PATH, its units — laid out by the SAME script
#      veloguard-update uses on installed systems, so an updated system is a
#      fresh install's twin. (The self-built packages go to
#      /usr/share/veloguard/repo there too.) What follows here is the live
#      ISO's own business: which services are on, the live user, the art.
bash "$REPO/iso/install-tree.sh" --src "$REPO" --root "$PROFILE/airootfs" --mode live --flavour "$FLAVOUR"

# 4b/5b. KEEP SCRIPTS EXECUTABLE: mkarchiso copies airootfs with
# --no-preserve=mode and restores ONLY the paths listed in profiledef.sh's
# file_permissions — anything else lands 0644. Without these entries every
# /opt/veloguard script (the veloguard CLI, veloguard-vpn, the netwatch
# dispatcher hook…) ships non-executable and silently no-ops on the live ISO.
{
  printf 'file_permissions+=(\n'
  for p in "$PROFILE/airootfs/opt/veloguard/bin/"* \
           "$PROFILE/airootfs/opt/veloguard/provision/"* \
           "$PROFILE/airootfs/opt/veloguard/"*.sh \
           "$PROFILE/airootfs/usr/share/veloguard/agents/bin/"* \
           "$PROFILE/airootfs/usr/local/bin/"veloguard-*; do
    [ -f "$p" ] && [ ! -L "$p" ] || continue
    case "$p" in *.service|*.timer|*.md) continue ;; esac
    printf '  ["%s"]="0:0:755"\n' "${p#"$PROFILE/airootfs"}"
  done
  printf ')\n'
} >> "$PROFILE/profiledef.sh"

# 7. enable services: NetworkManager + SDDM, and BAKE IN the updater timer
mkdir -p "$PROFILE/airootfs/etc/systemd/system/multi-user.target.wants" \
         "$PROFILE/airootfs/etc/systemd/system/timers.target.wants"
ln -sf /usr/lib/systemd/system/NetworkManager.service \
  "$PROFILE/airootfs/etc/systemd/system/multi-user.target.wants/NetworkManager.service"
# Printing: CUPS starts when something prints or asks for printers (its
# socket); a printer plugged in also starts it (udev's printer.target).
mkdir -p "$PROFILE/airootfs/etc/systemd/system/sockets.target.wants"
ln -sf /usr/lib/systemd/system/cups.socket \
  "$PROFILE/airootfs/etc/systemd/system/sockets.target.wants/cups.socket"
# Explicitly enable wpa_supplicant. NM is meant to D-Bus-activate it, but on the
# live ISO that activation wasn't firing — so NM got no WPA/RSN scan flags and
# every secured network showed as "open" (connects with no password prompt,
# then no traffic). Enabling the service guarantees the backend is up.
# (Not on a disc for VMs: they have no Wi-Fi.)
if [ "$HARDWARE" = yes ]; then
  ln -sf /usr/lib/systemd/system/wpa_supplicant.service \
    "$PROFILE/airootfs/etc/systemd/system/multi-user.target.wants/wpa_supplicant.service"
fi
ln -sf "/usr/lib/systemd/system/$DM.service" \
  "$PROFILE/airootfs/etc/systemd/system/display-manager.service"
# Wi-Fi: make NetworkManager the SOLE manager. archiso's base enables
# systemd-networkd + iwd; running them alongside NM leaves Wi-Fi 'unmanaged'/
# dead on the desktop. Mask them and let NM (via wpa_supplicant) own networking.
mkdir -p "$PROFILE/airootfs/etc/systemd/system/network-online.target.wants" \
         "$PROFILE/airootfs/etc/systemd/system/bluetooth.target.wants"
for svc in systemd-networkd.service systemd-networkd.socket iwd.service \
           systemd-networkd-wait-online.service ModemManager.service; do
  ln -sf /dev/null "$PROFILE/airootfs/etc/systemd/system/$svc"     # mask
done
# ModemManager mis-probes the Realtek USB Wi-Fi adapter and flaps its radio;
# there's no real WWAN here, so masking it is pure win for Wi-Fi stability.
ln -sf /usr/lib/systemd/system/NetworkManager-wait-online.service \
  "$PROFILE/airootfs/etc/systemd/system/network-online.target.wants/NetworkManager-wait-online.service"
# Wi-Fi auto-protect: the NM dispatcher hook runs veloguard-netwatch on every
# Wi-Fi "up" (open/untrusted → VPN). It was never installed, so the feature
# never ran. NM only runs root-owned, non-world-writable hooks (mode set in
# file_permissions below), and its dispatcher is D-Bus-activated through the
# dbus-org alias that exists only once the unit is enabled.
ln -sf /usr/lib/systemd/system/NetworkManager-dispatcher.service \
  "$PROFILE/airootfs/etc/systemd/system/dbus-org.freedesktop.nm-dispatcher.service"
printf 'file_permissions+=(["/etc/NetworkManager/dispatcher.d/90-veloguard"]="0:0:755")\n' \
  >> "$PROFILE/profiledef.sh"
# Bluetooth: enable the service (and dbus-activated for GNOME's BT panel).
# (A VM has no Bluetooth adapter; that disc doesn't carry bluez.)
if [ "$HARDWARE" = yes ]; then
  ln -sf /usr/lib/systemd/system/bluetooth.service \
    "$PROFILE/airootfs/etc/systemd/system/bluetooth.target.wants/bluetooth.service"
  ln -sf /usr/lib/systemd/system/bluetooth.service \
    "$PROFILE/airootfs/etc/systemd/system/dbus-org.bluez.service"
fi
# 7.5 desktop wallpaper is now handled by the Hyprland session (swaybg, launched
#     from /usr/share/veloguard/desktop/hypr/autostart.conf) pointing at the
#     active theme's background, which falls back to the PNG already in airootfs:
#       /usr/share/backgrounds/veloguard/default.png
#     No dconf database to compile (that was the GNOME path). The SDDM Wayland
#     session `hyprland-uwsm.desktop` is shipped by the `hyprland` package itself
#     (uwsm-managed), and SDDM autologin (step 7.6) selects it by that name — so
#     we must NOT write our own copy here or pacstrap fails with a file conflict.

# 7.6 graphical autologin — boot straight into the disc's desktop as a
#     passwordless live user. (SDDM and GDM refuse root logins, and releng
#     defaults to a console; fix both.)
ln -sf /usr/lib/systemd/system/graphical.target \
  "$PROFILE/airootfs/etc/systemd/system/default.target"
# Create the live user AT BOOT so useradd gets home/perms right in the live system.
# No idle lock / screen-off for the live account: it has no password to type,
# and an install (Clean Config builds for ~15 min) runs unattended — a lock
# then just hides the installer. Installed systems keep the normal idle rules.
# (Hyprland: the live account's own hypridle.conf. GNOME: a live-only dconf
# file, below, and GDM's record of its session.)
if [ "$DESKTOP" = gnome ]; then
  LIVE_SETUP='install -d -m 0700 /var/lib/AccountsService/users && printf "[User]\\nSession=gnome\\nSessionType=wayland\\nSystemAccount=false\\n" > /var/lib/AccountsService/users/veloguard'
else
  LIVE_SETUP='printf "general {\\n    after_sleep_cmd = veloguard-hypr dpms on\\n}\\n" > /home/veloguard/.config/hypr/hypridle.conf && chown veloguard:veloguard /home/veloguard/.config/hypr/hypridle.conf'
fi
{
  cat <<'UNIT'
[Unit]
Description=VeloGuardOS live user setup
Before=sddm.service gdm.service display-manager.service
ConditionPathExists=!/home/veloguard
[Service]
Type=oneshot
RemainAfterExit=yes
UNIT
  printf "ExecStart=/usr/bin/bash -c 'useradd -m -G wheel -s /usr/bin/bash veloguard && passwd -d veloguard && %s'\n" "$LIVE_SETUP"
  printf '[Install]\nWantedBy=multi-user.target\n'
} > "$PROFILE/airootfs/etc/systemd/system/veloguard-live-user.service"
ln -sf /etc/systemd/system/veloguard-live-user.service \
  "$PROFILE/airootfs/etc/systemd/system/multi-user.target.wants/veloguard-live-user.service"
# Passwordless sudo for the live user.
mkdir -p "$PROFILE/airootfs/etc/sudoers.d"
printf '%%wheel ALL=(ALL:ALL) NOPASSWD: ALL\n' \
  > "$PROFILE/airootfs/etc/sudoers.d/10-wheel-nopasswd"
chmod 440 "$PROFILE/airootfs/etc/sudoers.d/10-wheel-nopasswd"
if [ "$DM" = gdm ]; then
  # GDM auto-login that user → GNOME (its session from AccountsService, above).
  # The installer drops custom.conf from the installed system.
  mkdir -p "$PROFILE/airootfs/etc/gdm"
  printf '[daemon]\nAutomaticLoginEnable=True\nAutomaticLogin=veloguard\n' > "$PROFILE/airootfs/etc/gdm/custom.conf"
  # The live session only: no lock, no blanking, the installer first in the
  # dash (calamares-target-cleanup.sh removes this file from installs).
  mkdir -p "$PROFILE/airootfs/etc/dconf/db/local.d"
  cat > "$PROFILE/airootfs/etc/dconf/db/local.d/90-veloguard-live" <<'DCONF'
# the live session only — removed from installed systems
[org/gnome/desktop/screensaver]
lock-enabled=false

[org/gnome/desktop/session]
idle-delay=uint32 0

[org/gnome/shell]
favorite-apps=['install-to-disk.desktop', 'org.gnome.Nautilus.desktop', 'org.gnome.Console.desktop', 'org.gnome.Settings.desktop']
welcome-dialog-last-shown-version='999'
DCONF
else
  # SDDM auto-login that user → straight into the plain Hyprland session.
  # (Plain `hyprland.desktop` from the hyprland package, Exec=Hyprland — NOT the
  # uwsm session, which didn't come up reliably under autologin. Minimal block:
  # the greeter is skipped for autologin, so no DisplayServer/CompositorCommand.)
  mkdir -p "$PROFILE/airootfs/etc/sddm.conf.d"
  printf '[Autologin]\nUser=veloguard\nSession=%s\n' "$SESSION" > "$PROFILE/airootfs/etc/sddm.conf.d/10-veloguard-autologin.conf"
fi

# 7.7 boot + login ART generated from the wallpaper — replaces Arch's logo/splash.
IM="$(command -v magick || command -v convert || true)"
[ -n "$IM" ] || { pacman -S --noconfirm --needed imagemagick; \
                  IM="$(command -v magick || command -v convert)"; }
WALLSRC="$PROFILE/airootfs/usr/share/backgrounds/veloguard/default.png"
install -d "$PROFILE/airootfs/usr/share/pixmaps"
# BIOS (syslinux) boot-menu background — overwrite the Arch splash.
"$IM" "$WALLSRC" -resize 640x480^ -gravity center -extent 640x480 \
  "$PROFILE/syslinux/splash.png" || echo "  (splash gen skipped)"
# GDM login-screen / About logo.
"$IM" "$WALLSRC" -resize 480x \
  "$PROFILE/airootfs/usr/share/pixmaps/veloguardos.png" || echo "  (logo gen skipped)"
# Calamares installer branding: the wide artwork for the welcome page, and a
# SQUARE crop of the shield for the sidebar logo / window icon (Calamares
# draws those square — the wide picture came out squashed). Fitted to the
# 2026-12-06 wallpaper: the shield alone (29% wide, 62% tall, from 4.8% down —
# any wider takes in the TERMINAL / TASKS cards beside it), scaled whole into
# 256x256 and padded transparent, so none of it is cut off. Proportional, so a
# higher-resolution export of the same picture needs no change. `-extent`
# keeps it square even if the wallpaper's shape ever changes.
install -d "$PROFILE/airootfs/etc/calamares/branding/veloguardos"
"$IM" "$WALLSRC" -resize 640x \
  "$PROFILE/airootfs/etc/calamares/branding/veloguardos/veloguard-logo.png" || true
WALLH="$("$IM" "$WALLSRC" -format %h info: 2>/dev/null || echo 941)"
"$IM" "$WALLSRC" -gravity north -crop "29%x62%+0+$((WALLH * 48 / 1000))" +repage -resize 256x256 \
  -background none -gravity center -extent 256x256 \
  "$PROFILE/airootfs/etc/calamares/branding/veloguardos/veloguard-icon.png" || true

# wifi-on-any-hardware: stock the offline driver depot (the autodetect service
# itself is in install-tree.sh) — broadcom-wl can't be preinstalled (its
# blacklists would break b43/brcmfmac users), so autodetect installs it only
# when a wl-only Broadcom chip is actually present.
mkdir -p "$PROFILE/airootfs/opt/veloguard/drivers"
if [ "$HARDWARE" != yes ]; then
  echo "  (no Broadcom driver depot on the $FLAVOUR disc)"
elif pacman -Sw --noconfirm --cachedir "$PROFILE/airootfs/opt/veloguard/drivers" broadcom-wl >/dev/null 2>&1; then
  # -Sw downloads DEPENDENCIES too (incl. the 154MB 'linux' pkg) — keep only
  # the wl driver itself; everything it depends on is already in the image.
  find "$PROFILE/airootfs/opt/veloguard/drivers" -type f \
       ! -name 'broadcom-wl-*.pkg.tar.zst' -delete
  echo "  driver depot: $(ls "$PROFILE/airootfs/opt/veloguard/drivers")"
else
  echo "  (broadcom-wl depot skipped — package unavailable)"
fi

# build stamp — lets veloguard-wifi-doctor (and humans) tell stale ISOs apart:
# the date, the commit (veloguard-update's floor on a fresh install), the flavour
{ date -u +'%Y-%m-%dT%H:%MZ'
  git -C "$REPO" rev-parse --short HEAD 2>/dev/null || echo unknown
  echo "$FLAVOUR"
} > "$PROFILE/airootfs/etc/veloguard-build"

# 8. build the ISO (-r: the work directory goes once it's written — it's the
#    size of the whole system, and a stale one would be reused next time).
#    mkarchiso removes only a work directory it created itself: let it.
mkdir -p "$OUT"
if [ -d "$WORK" ]; then rmdir -- "$WORK"; fi          # (empty: checked above)
# …but its parent has to be there: mkarchiso's realpath fails on a path whose
# parent is missing — the default $REPO/work/<flavour> on a fresh clone
mkdir -p "$(dirname "$WORK")"
mkarchiso -v -r -w "$WORK" -o "$OUT" "$PROFILE"
echo "✅ $FLAVOUR ISO written to: $OUT"
ls -lh "$OUT"/"$(fconf ISO_NAME veloguardos)"-*.iso
