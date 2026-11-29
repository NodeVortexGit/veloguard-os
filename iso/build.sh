#!/usr/bin/env bash
# Build the VeloGuardOS live ISO = archiso's official 'releng' profile (which
# carries the correct BIOS+UEFI boot configs) + our overlay (packages, the guard
# at /opt/veloguard, enabled services, Bulgarian Mode). Run on Arch / an Arch
# container, as root. Same script used by CI and for local builds.
#
#   pacman -Sy --needed archiso
#   OUT=./out WORK=./work bash iso/build.sh     # → ./out/veloguardos-*.iso
#
set -eux
REPO="$(cd "$(dirname "$0")/.." && pwd)"
PROFILE="${PROFILE:-/tmp/vgos-profile}"
WORK="${WORK:-$REPO/work}"
OUT="${OUT:-$REPO/out}"

# 1. start from the official profile (correct syslinux/ + efiboot/ configs)
rm -rf "$PROFILE"
cp -r /usr/share/archiso/configs/releng "$PROFILE"

# 2. our identity
sed -i 's/^iso_name=.*/iso_name="veloguardos"/'  "$PROFILE/profiledef.sh"
sed -i 's/^iso_label=.*/iso_label="VELOGUARDOS"/' "$PROFILE/profiledef.sh"
sed -i 's#^iso_publisher=.*#iso_publisher="VeloGuardOS <https://github.com/NodeVortexGit/veloguard-os>"#' "$PROFILE/profiledef.sh"
sed -i 's/^iso_application=.*/iso_application="VeloGuardOS Live"/' "$PROFILE/profiledef.sh"
# boot-menu titles: "Arch Linux" -> "VeloGuardOS"
sed -i 's/Arch Linux/VeloGuardOS/g' "$PROFILE"/syslinux/*.cfg 2>/dev/null || true
sed -i 's/Arch Linux/VeloGuardOS/g' "$PROFILE"/efiboot/loader/entries/*.conf 2>/dev/null || true

# 2.5 AUR: git + base-devel ship in the image (packages.extra), so the user has
#     full MANUAL AUR out of the box: git clone <aur-url> && (cd pkg && makepkg -si)
#     The auto-built 'yay' helper kept breaking the ISO build (local-repo/pacstrap
#     fragility), so it's deferred. Post-boot one-liner to add it:
#       git clone https://aur.archlinux.org/yay.git && (cd yay && makepkg -si)

# 3. extra packages (appended to releng's base list). Calamares is the ONE
#    installer: releng's archinstall goes (the "advanced, terminal" launcher
#    that ran it is gone too).
sed -i '/^archinstall$/d' "$PROFILE/packages.x86_64"
cat "$REPO/iso/packages.extra" >> "$PROFILE/packages.x86_64"

# 3a. the Omarchy-style Hyprland desktop stack (single source of truth). Strip
#     comments/blank lines so only package names land in the archiso list.
grep -vE '^\s*(#|$)' "$REPO/desktop/packages.desktop" >> "$PROFILE/packages.x86_64"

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
#      veloguard-upgrade uses on installed systems, so an updated system is a
#      fresh install's twin. (The self-built packages go to
#      /usr/share/veloguard/repo there too.) What follows here is the live
#      ISO's own business: which services are on, the live user, the art.
bash "$REPO/iso/install-tree.sh" --src "$REPO" --root "$PROFILE/airootfs" --mode live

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
# Explicitly enable wpa_supplicant. NM is meant to D-Bus-activate it, but on the
# live ISO that activation wasn't firing — so NM got no WPA/RSN scan flags and
# every secured network showed as "open" (connects with no password prompt,
# then no traffic). Enabling the service guarantees the backend is up.
ln -sf /usr/lib/systemd/system/wpa_supplicant.service \
  "$PROFILE/airootfs/etc/systemd/system/multi-user.target.wants/wpa_supplicant.service"
ln -sf /usr/lib/systemd/system/sddm.service \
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
ln -sf /usr/lib/systemd/system/bluetooth.service \
  "$PROFILE/airootfs/etc/systemd/system/bluetooth.target.wants/bluetooth.service"
ln -sf /usr/lib/systemd/system/bluetooth.service \
  "$PROFILE/airootfs/etc/systemd/system/dbus-org.bluez.service"
# 7.5 desktop wallpaper is now handled by the Hyprland session (swaybg, launched
#     from /usr/share/veloguard/desktop/hypr/autostart.conf) pointing at the
#     active theme's background, which falls back to the PNG already in airootfs:
#       /usr/share/backgrounds/veloguard/default.png
#     No dconf database to compile (that was the GNOME path). The SDDM Wayland
#     session `hyprland-uwsm.desktop` is shipped by the `hyprland` package itself
#     (uwsm-managed), and SDDM autologin (step 7.6) selects it by that name — so
#     we must NOT write our own copy here or pacstrap fails with a file conflict.

# 7.6 graphical autologin — boot straight into Hyprland as a passwordless live
#     user. (SDDM refuses root logins, and releng defaults to a console; fix both.)
ln -sf /usr/lib/systemd/system/graphical.target \
  "$PROFILE/airootfs/etc/systemd/system/default.target"
# Create the live user AT BOOT so useradd gets home/perms right in the live system.
cat > "$PROFILE/airootfs/etc/systemd/system/veloguard-live-user.service" <<'UNIT'
[Unit]
Description=VeloGuardOS live user setup
Before=sddm.service display-manager.service
ConditionPathExists=!/home/veloguard
[Service]
Type=oneshot
RemainAfterExit=yes
# No idle lock / screen-off for the live account: it has no password to type,
# and an install (Clean Config builds for ~15 min) runs unattended — a lock
# then just hides the installer. Installed systems keep the normal hypridle.
ExecStart=/usr/bin/bash -c 'useradd -m -G wheel -s /usr/bin/bash veloguard && passwd -d veloguard && printf "general {\\n    after_sleep_cmd = veloguard-hypr dpms on\\n}\\n" > /home/veloguard/.config/hypr/hypridle.conf && chown veloguard:veloguard /home/veloguard/.config/hypr/hypridle.conf'
[Install]
WantedBy=multi-user.target
UNIT
ln -sf /etc/systemd/system/veloguard-live-user.service \
  "$PROFILE/airootfs/etc/systemd/system/multi-user.target.wants/veloguard-live-user.service"
# Passwordless sudo for the live user.
mkdir -p "$PROFILE/airootfs/etc/sudoers.d"
printf '%%wheel ALL=(ALL:ALL) NOPASSWD: ALL\n' \
  > "$PROFILE/airootfs/etc/sudoers.d/10-wheel-nopasswd"
chmod 440 "$PROFILE/airootfs/etc/sudoers.d/10-wheel-nopasswd"
# SDDM auto-login that user → straight into the plain Hyprland session.
# (Plain `hyprland.desktop` from the hyprland package, Exec=Hyprland — NOT the
# uwsm session, which didn't come up reliably under autologin. Minimal block:
# the greeter is skipped for autologin, so no DisplayServer/CompositorCommand.)
mkdir -p "$PROFILE/airootfs/etc/sddm.conf.d"
cat > "$PROFILE/airootfs/etc/sddm.conf.d/10-veloguard-autologin.conf" <<'SDDM'
[Autologin]
User=veloguard
Session=hyprland
SDDM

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
# draws those square — the wide picture came out squashed). `-extent` keeps
# it square even if the wallpaper's shape ever changes.
install -d "$PROFILE/airootfs/etc/calamares/branding/veloguardos"
"$IM" "$WALLSRC" -resize 640x \
  "$PROFILE/airootfs/etc/calamares/branding/veloguardos/veloguard-logo.png" || true
"$IM" "$WALLSRC" -gravity north -crop 38%x68%+0+2% +repage -resize 256x256^ -gravity center -extent 256x256 \
  "$PROFILE/airootfs/etc/calamares/branding/veloguardos/veloguard-icon.png" || true

# wifi-on-any-hardware: stock the offline driver depot (the autodetect service
# itself is in install-tree.sh) — broadcom-wl can't be preinstalled (its
# blacklists would break b43/brcmfmac users), so autodetect installs it only
# when a wl-only Broadcom chip is actually present.
mkdir -p "$PROFILE/airootfs/opt/veloguard/drivers"
if pacman -Sw --noconfirm --cachedir "$PROFILE/airootfs/opt/veloguard/drivers" broadcom-wl >/dev/null 2>&1; then
  # -Sw downloads DEPENDENCIES too (incl. the 154MB 'linux' pkg) — keep only
  # the wl driver itself; everything it depends on is already in the image.
  find "$PROFILE/airootfs/opt/veloguard/drivers" -type f \
       ! -name 'broadcom-wl-*.pkg.tar.zst' -delete
  echo "  driver depot: $(ls "$PROFILE/airootfs/opt/veloguard/drivers")"
else
  echo "  (broadcom-wl depot skipped — package unavailable)"
fi

# build stamp — lets veloguard-wifi-doctor (and humans) tell stale ISOs apart
{ date -u +'%Y-%m-%dT%H:%MZ'
  git -C "$REPO" rev-parse --short HEAD 2>/dev/null || true
} > "$PROFILE/airootfs/etc/veloguard-build"

# 8. build the ISO
mkdir -p "$WORK" "$OUT"
mkarchiso -v -w "$WORK" -o "$OUT" "$PROFILE"
echo "✅ ISO written to: $OUT"
ls -lh "$OUT"/*.iso
