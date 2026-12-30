#!/usr/bin/env bash
#
# calamares-target-cleanup — runs INSIDE the freshly-installed system (chroot)
# during install, before the initramfs is regenerated. The install copies the
# live squashfs 1:1, so everything that makes the live ISO "live" must be
# stripped here or the installed system boots like (or fails like) the ISO.
set -u

# 1. archiso initramfs machinery → stock Arch initramfs
rm -f /etc/mkinitcpio.conf.d/archiso.conf
if [ "$(uname -m)" = aarch64 ]; then
  # Arch Linux ARM's kernel package (linux-aarch64) has a preset of its own,
  # and the live disc replaced it with archiso's (iso/arch/aarch64)
  rm -f /etc/mkinitcpio.d/linux.preset
  cat > /etc/mkinitcpio.d/linux-aarch64.preset <<'EOF'
# mkinitcpio preset file for the 'linux-aarch64' package (restored by VeloGuardOS installer)
ALL_kver="/boot/Image"

PRESETS=('default')

default_image="/boot/initramfs-linux.img"
EOF
else
cat > /etc/mkinitcpio.d/linux.preset <<'EOF'
# mkinitcpio preset file for the 'linux' package (restored by VeloGuardOS installer)
ALL_kver="/boot/vmlinuz-linux"

PRESETS=('default' 'fallback')

default_image="/boot/initramfs-linux.img"

fallback_image="/boot/initramfs-linux-fallback.img"
fallback_options="-S autodetect"
EOF
fi

# 2. live-session autologin (tty + SDDM + GDM) must not reach the installed
#    system. The SDDM drop-in names the live account "veloguard", which does
#    not exist here — the installed system tried to autologin a ghost user.
rm -rf /etc/systemd/system/getty@tty1.service.d
rm -f  /etc/sddm.conf.d/10-veloguard-autologin.conf /etc/gdm/custom.conf
# (the VM disc's GNOME live session: no lock, no blanking, the installer in the
# dash — dconf recompiles without it at the install's GNOME step and at boot)
rm -f  /etc/dconf/db/local.d/90-veloguard-live

# 3. live-only units + their activation links (releng's live helpers, its
#    cloud-init wiring, and our live-boot hardware probe for the installer)
for u in pacman-init.service choose-mirror.service veloguard-live-user.service \
         reflector.service reflector.timer etc-pacman.d-gnupg.mount \
         livecd-talk.service livecd-alsa-unmuter.service veloguard-hwprobe.service \
         cloud-config.service cloud-final.service cloud-init-local.service \
         cloud-init-main.service cloud-init-network.service; do
    rm -f "/etc/systemd/system/$u" \
          "/etc/systemd/system/"*.wants/"$u" 2>/dev/null
done
systemctl disable --no-reload reflector.service reflector.timer >/dev/null 2>&1 || true

# 4. live NOPASSWD sudo: the users module writes proper %wheel sudoers
rm -f /etc/sudoers.d/10-wheel-nopasswd

# 5. the installer itself makes no sense on an installed system
rm -f /usr/share/applications/install-to-disk.desktop \
      /usr/share/applications/install-to-disk-advanced.desktop \
      /etc/polkit-1/rules.d/49-veloguard-live-calamares.rules
# what's installed, read once (a pacman call per name costs seconds each on a
# slow machine — the fast installer already left all of these out)
INSTALLED="$(pacman -Qq 2>/dev/null)"
for p in calamares ckbcomp archinstall; do
  grep -qxF "$p" <<<"$INSTALLED" && pacman -Rns --noconfirm "$p" >/dev/null 2>&1
done
rm -rf /etc/calamares /usr/lib/calamares /usr/share/calamares
INSTALLED="$(pacman -Qq 2>/dev/null)"   # again: -Rns took their dependencies too

# 5b. the live rescue toolkit. The installed system starts as a copy of the
#     live squashfs, i.e. archiso's "releng" rescue ISO — so every install got
#     its rescue and dial-up kit: Clonezilla & disk imaging, testdisk,
#     memtest86+, rEFInd/syslinux/EFI shell, NFS/iSCSI/NBD network storage,
#     exotic filesystem tools, ModemManager + ppp + wvdial, PPTP (insecure),
#     L2TP, vpnc, OpenConnect, iwd… ~110 MB nobody's desktop uses. The live USB
#     keeps all of it for emergencies. Kept on purpose: OpenVPN (the NM
#     plugin), dnsmasq (Wi-Fi hotspot sharing), nmap/tcpdump (incident
#     work), libfido2/tpm2-tools (security keys, TPM), arch-install-scripts,
#     reflector, b43-fwcutter; bc + jq are marked wanted first (the kernel
#     pipeline needs bc; jq is handy), so dependency clean-up can't take them.
#     Best-effort: whatever is missing or still needed by something stays.
# the list is shared with the fast installer (which never copies their files)
LIST="$(dirname "$(readlink -f "$0")")/live-only.packages"
mapfile -t LIVE_ONLY < <(sed 's/#.*//; s/[[:space:]]//g; /^$/d' "$LIST" 2>/dev/null | grep -vxE 'calamares|ckbcomp|archinstall')
present=()
for p in "${LIVE_ONLY[@]}"; do grep -qxF "$p" <<<"$INSTALLED" && present+=("$p"); done
if [ ${#present[@]} -gt 0 ]; then
  pacman -D --asexplicit bc jq >/dev/null 2>&1 || true
  pacman -Rns --noconfirm "${present[@]}" >/dev/null 2>&1 \
    || for p in "${present[@]}"; do pacman -Rns --noconfirm "$p" >/dev/null 2>&1 || true; done
  # memtest's GRUB entries go with it; the bootloader module writes grub.cfg later
fi

# 6. archiso login cosmetics
rm -f /root/.automated_script.sh /root/.zlogin /etc/motd 2>/dev/null

# 7. releng's live-session system policy, which the squashfs copy carried
#    straight into every install:
#    - logind ignored the lid switch and suspend keys (a laptop never slept
#      with the lid shut),
#    - journald kept logs in RAM only (every boot's logs gone at shutdown),
#    - resolved announced the hostname over mDNS on every network,
#    - sshd was enabled with PermitRootLogin + password auth.
rm -f /etc/systemd/logind.conf.d/do-not-suspend.conf \
      /etc/systemd/journald.conf.d/volatile-storage.conf \
      /etc/systemd/resolved.conf.d/archiso.conf \
      /etc/ssh/sshd_config.d/10-archiso.conf \
      /etc/systemd/system/multi-user.target.wants/sshd.service

# 8. root: the live image's /etc/shadow has an EMPTY root password and the
#    users module doesn't set one (setRootPassword: false) — so `su` gave any
#    local process root with no password. Administration is sudo via %wheel;
#    lock an empty root password (`sudo passwd root` sets one deliberately;
#    a password the users module was configured to set is left alone).
[ -z "$(getent shadow root | cut -d: -f2)" ] && passwd -l root >/dev/null

# 9. pacman keyring. On the live system /etc/pacman.d/gnupg is a tmpfs that
#    pacman-init.service fills at boot, so the squashfs (= this target) holds
#    an EMPTY keyring: every signed package — the drivers and desktop picked in
#    the installer, first-boot hardware setup, updates — failed verification.
#    Build this machine's own keyring (its own master key, not the live one).
if [ "${VELOGUARD_KEEP_KEYRING:-0}" = 1 ] && { [ -s /etc/pacman.d/gnupg/pubring.gpg ] || [ -s /etc/pacman.d/gnupg/pubring.kbx ]; }; then
  # the fast installer copied the live session's keyring in (made fresh at
  # this boot by pacman-init, populated) — re-making it costs ~10 s
  echo "pacman keyring kept (copied from the live session)"
elif rm -rf /etc/pacman.d/gnupg && pacman-key --init >/dev/null 2>&1 && pacman-key --populate archlinux >/dev/null 2>&1; then
  echo "pacman keyring initialised"
else
  echo "WARNING: pacman keyring setup failed — run: sudo pacman-key --init && sudo pacman-key --populate" >&2
fi
# 10. dual boot: GRUB ships with other-OS detection off, so an existing
#     Windows (or other Linux) never appeared in the boot menu and looked
#     wiped. Turn it on (os-prober is on the disc); grub-mkconfig runs later.
if command -v os-prober >/dev/null 2>&1 && [ -f /etc/default/grub ]; then
  if grep -q '^#\?GRUB_DISABLE_OS_PROBER=' /etc/default/grub; then
    sed -i 's/^#\?GRUB_DISABLE_OS_PROBER=.*/GRUB_DISABLE_OS_PROBER=false/' /etc/default/grub
  else
    printf '\nGRUB_DISABLE_OS_PROBER=false\n' >> /etc/default/grub
  fi
fi

# pacman-key leaves a gpg-agent running inside the target; it would keep the
# target busy and make the final unmount fail.
gpgconf --homedir /etc/pacman.d/gnupg --kill all >/dev/null 2>&1 || true

exit 0
