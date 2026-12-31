#!/usr/bin/env bash
# Build a VeloGuardOS live ISO = archiso's official 'releng' profile (which
# carries the correct BIOS+UEFI boot configs) + our overlay (packages, the guard
# at /opt/veloguard, enabled services, Bulgarian Mode). Run on Arch / an Arch
# container, as root. Same script used by CI and for local builds.
#
#   pacman -Sy --needed archiso
#   bash iso/build.sh            # the regular ISO  → ./out/veloguardos-*.iso
#   bash iso/build.sh vm         # for virtual machines → ./out/veloguardos-vm-*.iso
#   bash iso/build.sh gaming     # boots into Steam  → ./out/veloguardos-gaming-*.iso
#   bash iso/build.sh all        # every flavour, one after the other
#   (FLAVOUR=vm, OUT=…, WORK=…, PROFILE=… work too)
#
# ARM: the same script on an aarch64 Arch Linux ARM machine (or CI's ARM
# runner) builds the aarch64 disc of a flavour — UEFI only, Arch Linux ARM's
# kernel, stock Hyprland (the multi-cursor fork has no ARM build yet), and
# whatever x86-only packages the flavour names left out (named in the log).
# A flavour says which architectures it's for (flavour.conf ARCHES; gaming is
# x86_64 only: Steam is).
#
# The server flavour isn't a disc: a card image for the Raspberry Pi
# (IMAGE=raspberrypi; `bash iso/build.sh server` hands over to iso/build-pi.sh).
#
# A flavour is iso/flavours/<name>/: flavour.conf (which desktop is on the disc,
# its display manager, the ISO's name), packages.add / packages.drop, and an
# airootfs/ overlay. The regular one is VeloGuard Hyprland on real hardware;
# vm is GNOME with guest tools for every common hypervisor.
set -eu
REPO="$(cd "$(dirname "$0")/.." && pwd)"
FLAVOUR="${1:-${FLAVOUR:-regular}}"
if [ "$FLAVOUR" = all ]; then
  for f in regular vm gaming theater; do FLAVOUR="$f" WORK="${WORK:-$REPO/work}/$f" bash "$0" "$f"; done
  exit 0
fi
[[ "$FLAVOUR" =~ ^[a-z0-9][a-z0-9-]*$ ]] && [ -f "$REPO/iso/flavours/$FLAVOUR/flavour.conf" ] \
  || { echo "ERROR: no flavour '$FLAVOUR' (iso/flavours/*/flavour.conf: $(ls "$REPO/iso/flavours" | tr '\n' ' '))" >&2; exit 2; }
FDIR="$REPO/iso/flavours/$FLAVOUR"
! grep -qx IMAGE=raspberrypi "$FDIR/flavour.conf" || exec bash "$REPO/iso/build-pi.sh" "$FLAVOUR"   # a card image, not a disc
ARCH="${ARCH:-$(uname -m)}"
case "$ARCH" in
  x86_64|aarch64) ;;
  *) echo "ERROR: VeloGuardOS discs are x86_64 or aarch64, not $ARCH" >&2; exit 2 ;;
esac
[ "$ARCH" = "$(uname -m)" ] \
  || { echo "ERROR: build the $ARCH disc on an $ARCH machine (mkarchiso builds for the machine it runs on)" >&2; exit 2; }
fconf() {   # fconf KEY DEFAULT — flavour.conf is KEY=value lines, read, never sourced
  local v
  v="$(sed -n "s/^$1=\"\{0,1\}\([^\"]*\)\"\{0,1\}[[:space:]]*\$/\1/p" "$FDIR/flavour.conf" | head -n1)"
  printf '%s' "${v:-$2}"
}
ARCHES="$(fconf ARCHES "x86_64 aarch64")"
[[ " $ARCHES " == *" $ARCH "* ]] \
  || { echo "ERROR: the $FLAVOUR disc is for $ARCHES only (not $ARCH)" >&2; exit 2; }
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
PKGS="$PROFILE/packages.$ARCH"          # archiso reads packages.<arch>
[ -f "$PKGS" ] || { echo "ERROR: archiso's releng has no packages.$ARCH (archiso too old?)" >&2; exit 1; }
rm -f "$PROFILE/airootfs/etc/motd"      # how to install Arch: GDM would show it at every login, too

# 2. our identity (the flavour's)
sed -i "s/^iso_name=.*/iso_name=\"$(fconf ISO_NAME veloguardos)\"/"  "$PROFILE/profiledef.sh"
sed -i "s/^iso_label=.*/iso_label=\"$(fconf ISO_LABEL VELOGUARDOS)\"/" "$PROFILE/profiledef.sh"
sed -i 's#^iso_publisher=.*#iso_publisher="VeloGuardOS <https://github.com/NodeVortexGit/veloguard-os>"#' "$PROFILE/profiledef.sh"
sed -i "s/^iso_application=.*/iso_application=\"$(fconf ISO_APPLICATION "VeloGuardOS Live")\"/" "$PROFILE/profiledef.sh"
# the live system image: zstd, not xz — it unpacks several times faster, which
# is most of how long an installation takes (veloguard-installer copies it
# with unsquashfs on every core) and makes the live session start faster too;
# level 19 keeps the disc within a few percent of xz's size. Arch Linux ARM's
# kernel is built without zstd for squashfs (such a disc stops in the
# initramfs): gzip there, the fastest of what it reads that stays small
case "$ARCH" in
  aarch64) SQUASH="'-comp' 'gzip' '-b' '1M'" ;;
  *)       SQUASH="'-comp' 'zstd' '-Xcompression-level' '19' '-b' '1M'" ;;
esac
sed -i "s/^airootfs_image_tool_options=.*/airootfs_image_tool_options=($SQUASH)/" "$PROFILE/profiledef.sh"
# boot-menu titles: "Arch Linux" -> "VeloGuardOS" (the VM disc: "VeloGuardOS (VM)")
TITLE="$(fconf BOOT_TITLE VeloGuardOS)"
sed -i "s/Arch Linux/$TITLE/g" "$PROFILE"/syslinux/*.cfg 2>/dev/null || true
sed -i "s/Arch Linux/$TITLE/g" "$PROFILE"/efiboot/loader/entries/*.conf 2>/dev/null || true
# A second entry, "Install …": the desktop with the installer open and nothing
# before it — the gaming disc starts Steam otherwise, the theater disc the TV
# (the sessions read veloguard.install: rust/tools/src/session). Both made from
# archiso's first entry, which stays the default.
L="$PROFILE/efiboot/loader/entries"
sed -e "s/^title .*/title    Install $TITLE/" -e 's/^sort-key .*/sort-key 01-install/' \
    -e '/^options /s/$/ veloguard.install/' "$L/01-archiso-linux.conf" > "$L/01-veloguard-install.conf"
sed -i "s/^title .*/title    Start $TITLE/" "$L/01-archiso-linux.conf"
C="$PROFILE/syslinux/archiso_sys-linux.cfg"
sed -i "s/$TITLE install medium (.*) with/Start $TITLE with/" "$L"/*.conf "$C"
FIRST="$(sed '/^$/q' "$C")"             # the first entry: up to the first empty line
{ sed -e "s/^MENU LABEL .*/MENU LABEL Start $TITLE/" -e "s/^Boot the .*/Try $TITLE from this disc./" \
      -e 's/^It allows you to .*/Nothing on this machine changes./' <<< "$FIRST"
  echo
  sed -e 's/^LABEL .*/LABEL veloguardinstall/' -e "s/^MENU LABEL .*/MENU LABEL ^Install $TITLE/" \
      -e "s/^Boot the .*/Start $TITLE with its installer open./" \
      -e 's/^It allows you to .*/Nothing on this machine changes before you press Install there./' \
      -e '/^APPEND /s/$/ veloguard.install/' <<< "$FIRST"
  echo
  sed -e '1,/^$/d' -e "s/^Boot the .*/Start $TITLE with a screen reader (speakup)./" -e '/^It allows you to /d' "$C"
} > "$C.new"
mv "$C.new" "$C"
# the BIOS menu's picture and layout (iso/bootmenu); its help texts start below the shield
cp "$REPO"/iso/bootmenu/{archiso_head.cfg,splash.png} "$PROFILE/syslinux/"
sed -i '/^TEXT HELP/,/^ENDTEXT/{/^TEXT HELP/b;/^ENDTEXT/b;s/^/       /}' "$C" "$PROFILE/syslinux/archiso_tail.cfg"
[ "$(cat "$L"/*.conf "$C" | grep -c 'veloguard\.install$')" = 2 ] || { echo "ERROR: archiso's boot entries look different now: no Install entry" >&2; exit 1; }
# What the live session writes is kept in RAM, as it's written: up to half of
# it, not archiso's 256 MB — Steam's client alone is over 1 GB the first time.
# And the image is complete: pacman's hooks made its library cache, users and
# journal catalog during this build. Without the word, systemd makes them all
# again at every start of the disc, reading each library from the stick, and
# everything else waits for it (an installed system keeps doing so after updates).
# (mkarchiso takes one variable per architecture; ARM's has options of its own.)
LIVE_PARAMS="cow_spacesize=50% systemd.condition_needs_update=no"
echo "kernel_params_$ARCH+=' $LIVE_PARAMS'" >> "$PROFILE/profiledef.sh"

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
#    terminal" launcher that ran it is gone too), and so does cloud-init, which
#    sets up servers in a cloud. Comments and blank lines are stripped so only
#    package names land in the archiso list.
rm -rf "$PROFILE/airootfs/etc/systemd/system/cloud-init.target.wants"
{
  grep -vxF -e archinstall -e cloud-init "$PKGS" || true
  cat "$REPO/iso/packages.extra"
  if [ "$HARDWARE" = yes ]; then cat "$REPO/iso/packages.hardware"; fi
  cat "$REPO/desktop/$DESKTOP_LIST"
  if [ -f "$FDIR/packages.add" ]; then cat "$FDIR/packages.add"; fi
} | sed 's/#.*//; s/[[:space:]]//g; /^$/d' \
  | { if [ -f "$FDIR/packages.drop" ]; then grep -vxF -f <(sed 's/#.*//; s/[[:space:]]//g; /^$/d' "$FDIR/packages.drop"); else cat; fi; } \
  | awk '!seen[$0]++' > "$PKGS.new"
mv "$PKGS.new" "$PKGS"
# 3.1 aarch64 (Arch Linux ARM): UEFI only; its kernel is linux-aarch64 (an
#     EFI-stub /boot/Image — iso/arch/aarch64 gives it the names archiso and
#     the installer expect); stock Hyprland; and every name its repositories
#     don't carry (x86 microcode, BIOS boot, x86-only drivers, VeloGuard's
#     own x86_64 packages) comes out of the list, each one named here.
if [ "$ARCH" = aarch64 ]; then
  # the list spans lines in releng's profile: the whole of it goes
  sed -i "/^bootmodes=(/,/)/c\\bootmodes=('uefi.systemd-boot')" "$PROFILE/profiledef.sh"
  bash -n "$PROFILE/profiledef.sh"
  rm -f "$PROFILE/airootfs/etc/mkinitcpio.d/linux.preset"
  # archiso's memdisk hook (a disc started by syslinux's memdisk): BIOS only
  sed -i '/^HOOKS=/ s/\bmemdisk\b *//' "$PROFILE/airootfs/etc/mkinitcpio.conf.d/archiso.conf"
  cp -a "$REPO/iso/arch/aarch64/airootfs/." "$PROFILE/airootfs/"
  sed -i -e 's/^linux$/linux-aarch64/' -e 's/^linux-headers$/linux-aarch64-headers/' \
         -e 's/^hyprland-multicursor$/hyprland/' "$PKGS"
  # what the disc's own pacman.conf can install (its repos, not the host's)
  pacman --config "$PROFILE/pacman.conf" -Sy >/dev/null
  { pacman --config "$PROFILE/pacman.conf" -Slq; pacman --config "$PROFILE/pacman.conf" -Sgq; } 2>/dev/null \
    | sort -u > "$PROFILE/available"
  mapfile -t missing < <(sort -u "$PKGS" | comm -23 - "$PROFILE/available")
  if [ "${#missing[@]}" -gt 0 ]; then
    echo "  aarch64: not in Arch Linux ARM, left out: ${missing[*]}"
    grep -vxF -f <(printf '%s\n' "${missing[@]}") "$PKGS" > "$PKGS.new" && mv "$PKGS.new" "$PKGS"
  fi
  rm -f "$PROFILE/available"
fi
echo "  $FLAVOUR ($ARCH): $(wc -l < "$PKGS") packages, desktop $DESKTOP ($DESKTOP_LIST)"

# 3.4 32-bit packages (the gaming disc: Steam): multilib for the build and
#     for the installed system's own pacman.conf (so its updates keep them)
if [ "$(fconf MULTILIB no)" = yes ]; then
  sed -i '/^#\[multilib\]/,/^#Include/ s/^#//' "$PROFILE/pacman.conf"
  install -d "$PROFILE/airootfs/etc"
  cp "$PROFILE/pacman.conf" "$PROFILE/airootfs/etc/pacman.conf"
  grep -q '^\[multilib\]' "$PROFILE/airootfs/etc/pacman.conf" || { echo "ERROR: couldn't enable multilib" >&2; exit 1; }
fi

# 3.5 local package repo: calamares (+ ckbcomp) — the GUI installer is not in
#     Arch's official repos and Chaotic-AUR dropped it, so we build it from AUR
#     once (container) and pin the package here. Hermetic: no AUR at ISO time.
if [ "$ARCH" != x86_64 ]; then
  echo "  local repo: none on $ARCH (its packages are x86_64 builds) — the fast installer is the installer"
elif ls "$REPO/iso/pkgs/"*.pkg.tar.zst >/dev/null 2>&1; then
  printf '\n[veloguard]\nSigLevel = Optional TrustAll\nServer = file://%s\n' \
    "$REPO/iso/pkgs" >> "$PROFILE/pacman.conf"
  printf 'calamares\nckbcomp\n' >> "$PKGS"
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
if [ "$ARCH" = x86_64 ] && ! ls "$REPO/iso/pkgs/"hyprland-multicursor-[0-9]*.pkg.tar.zst >/dev/null 2>&1; then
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

# 4a. VeloGuard's programs. install-tree.sh laid out the release's own static
#     ones (rust/prebuilt); refuse to put stale ones on a disc. What's built
#     here is only what can't be static or stays on the disc: the approval
#     dialog and the installer's window (GTK), and the installer.
want="$(bash "$REPO/rust/build-static.sh" --source-hash)"
have="$(tar --zstd -xOf "$REPO/rust/prebuilt/$ARCH.tar.zst" ./SOURCE)"
[ -n "$want" ] && [ "$want" = "$have" ] \
  || { echo "ERROR: rust/prebuilt/$ARCH.tar.zst isn't built from this source — run rust/build-static.sh and commit" >&2; exit 1; }
command -v cargo >/dev/null || { echo "ERROR: cargo is missing (pacman -S rust)" >&2; exit 1; }
cargo build --release --locked --manifest-path "$REPO/rust/Cargo.toml" -p veloguard-ask -p veloguard-installer -p veloguard-installer-gui
RB="$REPO/rust/target/release"
install -Dm755 "$RB/veloguard-ask" "$PROFILE/airootfs/opt/veloguard/bin/veloguard-ask"
install -Dm755 "$RB/veloguard-installer" "$PROFILE/airootfs/opt/veloguard/bin/veloguard-installer"
install -Dm755 "$RB/veloguard-installer-gui" "$PROFILE/airootfs/opt/veloguard/bin/veloguard-installer-gui"
ln -sf /opt/veloguard/bin/veloguard-installer "$PROFILE/airootfs/usr/local/bin/veloguard-installer"

# 4a'. the firmware index: which package holds each firmware file, for every
#      firmware family in Arch's repos — so an installed system that dropped
#      a family still knows which package to fetch when hardware needing it
#      shows up (veloguard-hwplan --add)
FWIDX="$PROFILE/airootfs/usr/share/veloguard/hardware/firmware-index.tsv"
if pacman -Fy >/dev/null 2>&1; then
  mapfile -t fwpkgs < <(pacman -Slq core extra 2>/dev/null | grep -E '^(linux-firmware-.+|sof-firmware|alsa-firmware)$' | sort -u)
  { echo "# veloguard-hwplan firmware index: package<TAB>firmware name (iso/build.sh, $(date -u +%F))"
    pacman -Fl "${fwpkgs[@]}" | awk '$2 ~ /^usr\/lib\/firmware\/.*[^\/]$/ {
      n = $2; sub(/^usr\/lib\/firmware\//, "", n); sub(/\.(zst|xz|gz)$/, "", n); print $1 "\t" n }'
  } > "$FWIDX"
  echo "  firmware index: $(grep -vc '^#' "$FWIDX") files in ${#fwpkgs[@]} packages"
else
  echo "  (no firmware index: pacman -Fy failed — the repo's copy stays)"
fi

# 4b/5b. KEEP SCRIPTS EXECUTABLE: mkarchiso copies airootfs with
# --no-preserve=mode and restores ONLY the paths listed in profiledef.sh's
# file_permissions — anything else lands 0644. Without these entries every
# /opt/veloguard program and the owner's scripts in /usr/local/bin (owner/bin)
# ship non-executable and silently no-op on the live ISO.
{
  printf 'file_permissions+=(\n'
  for p in "$PROFILE/airootfs/opt/veloguard/bin/"* \
           "$PROFILE/airootfs/opt/veloguard/provision/"* \
           "$PROFILE/airootfs/usr/local/bin/"*; do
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
# The live session's package keyring: archiso makes it once the internet has set
# the clock, so never without a network; the installer copies it. Make it at
# every start, behind everything that draws the desktop.
KEYRING="$PROFILE/airootfs/etc/systemd/system/pacman-init.service"
sed -i -e 's/^\(After=.*\) time-sync\.target$/\1/' -e 's/^\[Service\]$/&\nNice=15/' "$KEYRING"
! grep -q time-sync "$KEYRING" && grep -q '^Nice=15$' "$KEYRING" || { echo "ERROR: archiso's pacman-init.service changed" >&2; exit 1; }
# No SSH server on a live disc: archiso starts one, and lets root in with a
# password. (By hand: a password for the live user, `systemctl start sshd`, and
# port 22 in /etc/veloguard/open-ports.)
rm "$PROFILE/airootfs/etc/systemd/system/multi-user.target.wants/sshd.service" \
   "$PROFILE/airootfs/etc/ssh/sshd_config.d/10-archiso.conf"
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
# never ran. NM only runs root-owned, non-world-writable hooks (the hook is a
# link to veloguard-tools, whose mode file_permissions above restores), and its
# dispatcher is D-Bus-activated through the dbus-org alias that exists only once
# the unit is enabled.
ln -sf /usr/lib/systemd/system/NetworkManager-dispatcher.service \
  "$PROFILE/airootfs/etc/systemd/system/dbus-org.freedesktop.nm-dispatcher.service"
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
  # dash (veloguard-target cleanup removes this file from installs).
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
  # the greeter is skipped for autologin, so no DisplayServer/CompositorCommand.
  # Relogin: logging out, or Steam's "Switch to Desktop", starts a session
  # again instead of ending at a login screen for an account nobody chose.)
  mkdir -p "$PROFILE/airootfs/etc/sddm.conf.d"
  printf '[Autologin]\nUser=veloguard\nSession=%s\nRelogin=true\n' "$SESSION" > "$PROFILE/airootfs/etc/sddm.conf.d/10-veloguard-autologin.conf"
fi

# 7.7 Calamares's pictures, generated from the wallpaper.
IM="$(command -v magick || command -v convert || true)"
[ -n "$IM" ] || { pacman -S --noconfirm --needed imagemagick; \
                  IM="$(command -v magick || command -v convert)"; }
WALLSRC="$PROFILE/airootfs/usr/share/backgrounds/veloguard/default.png"
# The wide artwork for the welcome page, and a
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

# The driver depot (/opt/veloguard/drivers): drivers that must not be active
# on the live disc but install offline when the hardware plan adds them —
# broadcom-wl-dkms (its blacklists would break b43/brcmfmac users; Arch has it
# only as DKMS, so dkms and the kernel headers come along), and on discs
# that carry it NVIDIA's driver (flavour.conf DRIVERS). The packages and
# whatever they need that the disc doesn't carry, with Arch's signatures, as
# a pacman repo (veloguard-hardware drivers installs from it).
DEPOT="$PROFILE/airootfs/opt/veloguard/drivers"
mkdir -p "$DEPOT"
read -r -a DRIVERS <<< "$(fconf DRIVERS "$([ "$HARDWARE" = yes ] && echo broadcom-wl-dkms)")"
[ "$ARCH" = x86_64 ] || DRIVERS=()      # broadcom-wl and NVIDIA's: x86 only
if [ "${#DRIVERS[@]}" -eq 0 ]; then
  echo "  (no driver depot on the $FLAVOUR disc)"
else
  tdb="$(mktemp -d)"; mkdir -p "$tdb/sync"
  cp /var/lib/pacman/sync/*.db "$tdb/sync/"
  # every package the disc installs, and every package the drivers pull in
  pacman -Sp --dbpath "$tdb" --print-format '%n' $(grep -vxE 'calamares|ckbcomp|hyprland-multicursor|albert|brother-dcpt530dw' "$PKGS") \
    2>/dev/null | sort -u > "$tdb/disc" || true
  mapfile -t need < <(pacman -Sp --dbpath "$tdb" --print-format '%n' "${DRIVERS[@]}" 2>/dev/null | sort -u | comm -23 - "$tdb/disc")
  if [ "${#need[@]}" -gt 0 ] && pacman -Sw --noconfirm --dbpath "$tdb" --cachedir "$DEPOT" "${need[@]}" >/dev/null 2>&1; then
    # -Sw also fetched packages the disc already has: only the depot's own stay
    for f in "$DEPOT"/*.pkg.tar.zst; do
      n="$(bsdtar -xOf "$f" .PKGINFO | sed -n 's/^pkgname = //p')"
      printf '%s\n' "${need[@]}" | grep -qxF "$n" || rm -f "$f"
    done
    # Arch's detached signatures, so the depot is verified like any repo
    for f in "$DEPOT"/*.pkg.tar.zst; do
      n="$(basename "$f")"
      # -dd: the package's own URL, not its dependencies' first
      url="$(pacman -Sp -dd --dbpath "$tdb" --print-format '%l' "$(bsdtar -xOf "$f" .PKGINFO | sed -n 's/^pkgname = //p')" 2>/dev/null | head -1)"
      if [ "${url##*/}" = "$n" ] && curl -fsSL --retry 3 -o "$f.sig" "$url.sig"; then :; else
        echo "ERROR: no signature for $n — the depot is installed with signatures required" >&2; exit 1
      fi
    done
    repo-add -q --include-sigs "$DEPOT/veloguard-drivers.db.tar.gz" "$DEPOT"/*.pkg.tar.zst
    echo "  driver depot: $(ls "$DEPOT" | grep -c 'pkg.tar.zst$') packages ($(du -sh "$DEPOT" | cut -f1)) for: ${DRIVERS[*]}"
  else
    echo "  (driver depot skipped — ${DRIVERS[*]} unavailable)"
  fi
  rm -rf "$tdb"
fi

# build stamp — lets veloguard-wifi-doctor (and humans) tell stale ISOs apart:
# the date, the commit (veloguard-update's floor on a fresh install), the flavour
{ date -u +'%Y-%m-%dT%H:%MZ'
  # (root, in CI's container, over somebody else's checkout: git wants to be told)
  git -c safe.directory='*' -C "$REPO" rev-parse --short HEAD 2>/dev/null || echo unknown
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
ISO=$(ls -t "$OUT"/"$(fconf ISO_NAME veloguardos)"-*.iso | head -1)
# what the boot menu really hands the kernel (a parameter that isn't there fails nothing)
for e in 01-archiso-linux 01-veloguard-install; do
  O=$(bsdtar -xOf "$ISO" "loader/entries/$e.conf" | grep '^options') || true
  case " $O " in *" $LIVE_PARAMS "*) ;; *) echo "ERROR: $e.conf on the disc lacks our kernel parameters: ${O:-no such entry}" >&2; exit 1 ;; esac
done
echo "✅ $FLAVOUR ISO written to: $OUT"
ls -lh "$ISO"
