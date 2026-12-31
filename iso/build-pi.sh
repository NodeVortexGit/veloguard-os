#!/usr/bin/env bash
# Build a VeloGuardOS card image for the Raspberry Pi 5 (and 4): an SD card,
# USB stick or NVMe drive it starts from as it is. A Pi boots through its own
# firmware, so the UEFI discs (build.sh) can't start there; and there is no
# installer: the person fills in veloguard.txt on the card's first partition.
#
#   bash iso/build.sh server     # → ./out/veloguardos-server-rpi-YYYY.MM.DD-aarch64.img.xz
#
# Run as root on Arch Linux ARM (CI), or on x86_64 Arch with QEMU's binfmt for
# aarch64 registered (qemu-user-static-binfmt). Needs arch-install-scripts,
# mtools, dosfstools, e2fsprogs, xz, mkinitcpio. The image is never mounted:
# both file systems are filled by their tools, so it works in any container.
# (OUT=…, WORK=…, PACMAN_CONF=… work too)
set -euo pipefail
umask 022
REPO="$(cd "$(dirname "$0")/.." && pwd)"
FLAVOUR="${1:-server}"
FDIR="$REPO/iso/flavours/$FLAVOUR"
die() { echo "ERROR: $*" >&2; exit 1; }
fconf() { sed -n "s/^$1=\"\{0,1\}\([^\"]*\)\"\{0,1\}[[:space:]]*\$/\1/p" "$FDIR/flavour.conf" | head -n1; }
[ "$(fconf IMAGE)" = raspberrypi ] || die "$FLAVOUR isn't a Raspberry Pi flavour"
OUT="${OUT:-$REPO/out}"
WORK="${WORK:-$REPO/work/$FLAVOUR}"
# Arch Linux ARM Build System: signs its packages (archlinuxarm-keyring)
ALARM_KEY=68B3537F39A313B3E574D06777193F152BDBE6A6
BOOT_MB=512 START_MB=4
ROOT_MB_AT=$((START_MB + BOOT_MB))

# 1. what's needed
[ "$(id -u)" = 0 ] || die "run as root"
CROSS=no
if [ "$(uname -m)" != aarch64 ]; then
  CROSS=yes
  [ -e /proc/sys/fs/binfmt_misc/qemu-aarch64 ] \
    || die "building on $(uname -m) needs QEMU's binfmt for aarch64 (qemu-user-static-binfmt)"
fi
for t in pacstrap arch-chroot mkfs.vfat mcopy mdir mtype mke2fs e2fsck debugfs sfdisk lsinitcpio bsdtar zstd xz; do
  command -v "$t" >/dev/null || die "$t is missing"
done
v="$(mke2fs -V 2>&1 | awk 'NR==1{print $2}')"
[ "$(printf '1.43\n%s\n' "$v" | sort -V | head -n1)" = 1.43 ] || die "mke2fs $v: 1.43 or later fills a file system from a folder"
want="$(bash "$REPO/rust/build-static.sh" --source-hash)"
have="$(tar --zstd -xOf "$REPO/rust/prebuilt/aarch64.tar.zst" ./SOURCE)"
[ -n "$want" ] && [ "$want" = "$have" ] \
  || die "rust/prebuilt/aarch64.tar.zst isn't built from this source — run rust/build-static.sh and commit"
[ ! -d "$WORK" ] || [ -z "$(ls -A "$WORK")" ] || die "WORK=$WORK isn't empty. Remove it or pick another."
mkdir -p "$WORK" "$OUT"
W="$(cd "$WORK" && pwd)"
R="$W/root"
set -x

# Arch Linux ARM's packages, from another architecture: its repositories and a
# keyring of our own. The keyring package itself is checked against the build
# key, fetched by its full fingerprint, before anything it holds is trusted.
conf="${PACMAN_CONF:-/etc/pacman.conf}"
if [ "$CROSS" = yes ] && [ -z "${PACMAN_CONF:-}" ]; then
  conf="$W/pacman.conf"
  {
    printf '[options]\nArchitecture = aarch64\nSigLevel = Required DatabaseOptional\nParallelDownloads = 5\nGPGDir = %s\n' "$W/gnupg"
    for repo in core extra alarm aur; do
      printf '\n[%s]\nServer = http://mirror.archlinuxarm.org/$arch/$repo\n' "$repo"
    done
  } > "$conf"
  mkdir -p "$W/db" "$W/keyring" "$W/gnupg"
  mkdir -m 700 "$W/verify"
  trap 'for d in gnupg verify; do gpgconf --homedir "$W/$d" --kill all 2>/dev/null || true; done' EXIT
  pacman --config "$conf" --dbpath "$W/db" --logfile "$W/pacman.log" --disable-sandbox -Sy
  url="$(pacman --config "$conf" --dbpath "$W/db" --logfile "$W/pacman.log" -Sdd --print-format %l archlinuxarm-keyring)"
  curl -fsSL --retry 3 -o "$W/keyring.pkg" "$url"
  curl -fsSL --retry 3 -o "$W/keyring.sig" "$url.sig"
  curl -fsSL --retry 3 -o "$W/key.asc" "https://keyserver.ubuntu.com/pks/lookup?op=get&options=mr&search=0x$ALARM_KEY"
  gpg --homedir "$W/verify" --batch --import "$W/key.asc"
  gpg --homedir "$W/verify" --batch --status-fd 1 --verify "$W/keyring.sig" "$W/keyring.pkg" > "$W/verified"
  grep -q "VALIDSIG .*$ALARM_KEY" "$W/verified" || die "archlinuxarm-keyring isn't signed by $ALARM_KEY"
  bsdtar -xf "$W/keyring.pkg" -C "$W/keyring" usr/share/pacman/keyrings
  pacman-key --gpgdir "$W/gnupg" --init
  pacman-key --gpgdir "$W/gnupg" --populate-from "$W/keyring/usr/share/pacman/keyrings" --populate archlinuxarm
fi

# 2. the system. The initramfs drop-in goes first: the kernel's hook builds it
#    while pacstrap runs.
install -Dm644 "$FDIR/airootfs/etc/mkinitcpio.conf.d/10-veloguard.conf" "$R/etc/mkinitcpio.conf.d/10-veloguard.conf"
echo KEYMAP=us > "$R/etc/vconsole.conf"
mapfile -t pkgs < <(sed 's/#.*//; s/[[:space:]]//g; /^$/d' "$FDIR/packages.list")
pacstrap -C "$conf" -G -M "$R" "${pkgs[@]}"
VELOGUARD_ARCH=aarch64 bash "$REPO/iso/install-tree.sh" --src "$REPO" --root "$R" --mode installed --flavour "$FLAVOUR"

# 3. what an installed system has and this one must too (the installer's
#    system(), build.sh), and nothing that should differ between two machines
sed -i 's/^root:[^:]*:/root:!*:/' "$R/etc/shadow"      # Arch's is EMPTY: locked
: > "$R/etc/machine-id"                                # made at the first start
rm -f "$R/etc/ssh/"ssh_host_*
arch-chroot "$R" /opt/veloguard/bin/veloguard-target language en_US.UTF-8
echo veloguard-pi > "$R/etc/hostname"
printf '127.0.0.1\tlocalhost\n::1\t\tlocalhost\n127.0.1.1\tveloguard-pi.localdomain\tveloguard-pi\n' > "$R/etc/hosts"
ln -sfn /usr/share/zoneinfo/UTC "$R/etc/localtime"
echo '%wheel ALL=(ALL:ALL) ALL' > "$R/etc/sudoers.d/10-veloguard-wheel"
chmod 440 "$R/etc/sudoers.d/10-veloguard-wheel"
# (the date, the commit — veloguard-update's floor — and the flavour, as build.sh)
{ date -u +'%Y-%m-%dT%H:%MZ'
  git -c safe.directory='*' -C "$REPO" rev-parse --short HEAD 2>/dev/null || echo unknown
  echo "$FLAVOUR"
} > "$R/etc/veloguard-build"
# (wpa_supplicant by name: NetworkManager's D-Bus activation of it has failed us)
systemctl --root="$R" enable NetworkManager.service NetworkManager-wait-online.service NetworkManager-dispatcher.service \
  wpa_supplicant.service systemd-resolved.service systemd-timesyncd.service bluetooth.service docker.socket \
  fstrim.timer veloguard-server-setup.service
systemctl --root="$R" mask systemd-networkd.service systemd-networkd.socket systemd-networkd-wait-online.service
systemctl --root="$R" set-default multi-user.target
ln -sfn /run/systemd/resolve/stub-resolv.conf "$R/etc/resolv.conf"
# every machine makes its own keyring (the setup), and needs no package twice
gpgconf --homedir "$R/etc/pacman.d/gnupg" --kill all 2>/dev/null || true
rm -rf "$R/etc/pacman.d/gnupg" "$R/var/cache/pacman/pkg/"*

# 4. the boot partition's own files (config.txt as the kernel's package has it)
id=00000000
while [ "$id" = 00000000 ]; do id="$(od -An -N4 -tx4 /dev/urandom | tr -d ' ')"; done
install -m644 "$FDIR/boot/veloguard.txt" "$R/boot/veloguard.txt"
# (cgroup_…: the Pi's firmware switches the memory controller off otherwise,
# and our units and Docker limit memory)
echo "root=PARTUUID=$id-02 rw rootwait console=serial0,115200 console=tty1 fsck.repair=yes cgroup_enable=memory cgroup_memory=1" \
  > "$R/boot/cmdline.txt"
printf 'PARTUUID=%s-02\t/\text4\trw,relatime\t0 1\nPARTUUID=%s-01\t/boot\tvfat\trw,relatime,fmask=0077,dmask=0077\t0 2\n' \
  "$id" "$id" > "$R/etc/fstab"

# 5. the image
mkfs.vfat -F 32 -n VELOGUARD -C "$W/boot.img" $((BOOT_MB * 1024))
mcopy -i "$W/boot.img" -s "$R/boot/"* ::/
rm -rf "${R:?}/boot/"*
used="$(du -s --block-size=1M "$R" | cut -f1)"
total=$(( (ROOT_MB_AT + used + used / 4 + 256 + 3) / 4 * 4 ))
root_mb=$((total - ROOT_MB_AT))
mke2fs -q -t ext4 -L veloguard-root -d "$R" "$W/root.img" "${root_mb}M"
IMG="$OUT/$(fconf ISO_NAME)-$(date -u +%Y.%m.%d)-aarch64.img"
rm -f "$IMG" "$IMG.xz"
truncate -s "${total}M" "$IMG"
sfdisk -q "$IMG" <<PARTS
label: dos
label-id: 0x$id
start=$((START_MB * 2048)), size=$((BOOT_MB * 2048)), type=c, bootable
start=$((ROOT_MB_AT * 2048)), size=$((root_mb * 2048)), type=83
PARTS
dd if="$W/boot.img" of="$IMG" bs=1M seek="$START_MB" conv=notrunc,sparse status=none
dd if="$W/root.img" of="$IMG" bs=1M seek="$ROOT_MB_AT" conv=notrunc,sparse status=none

# 6. what was built, read back from the image itself
boot="$IMG@@${START_MB}M" ext="$IMG?offset=$((ROOT_MB_AT * 1048576))"
for f in kernel8.img initramfs-linux.img bcm2712-rpi-5-b.dtb overlays config.txt veloguard.txt; do
  mdir -i "$boot" "::/$f" >/dev/null || die "the boot partition has no $f"
done
[ "$(sfdisk --disk-id "$IMG")" = "0x$id" ] || die "the partition table's id isn't $id"
mtype -i "$boot" ::/cmdline.txt | grep -q "root=PARTUUID=$id-02 " || die "cmdline.txt names another partition"
e2fsck -fn "$ext" || die "the root file system isn't clean"
mcopy -i "$boot" ::/initramfs-linux.img "$W/initramfs"
lsinitcpio "$W/initramfs" > "$W/initramfs.files"
for m in virtio_blk virtio_mmio; do
  grep -q "/$m\.ko" "$W/initramfs.files" || die "the initramfs has no $m (iso/test/boot-pi.sh needs it)"
done
for p in veloguard veloguard-tools veloguard-integrity veloguard-fleet; do
  debugfs -R "stat /opt/veloguard/bin/$p" "$ext" 2>/dev/null | grep -q 'Mode: *0755' || die "$p isn't there or can't run"
done
# file capabilities came along (the first file that has one)
capped="$(cd "$R" && getcap -r usr 2>/dev/null | head -n1 | cut -d' ' -f1 || true)"
[ -z "$capped" ] || debugfs -R "ea_list /$capped" "$ext" 2>/dev/null | grep -q security.capability \
  || die "/$capped lost its capability"

# 7. packed
xz -T0 -6 "$IMG"
(cd "$OUT" && sha256sum "${IMG##*/}.xz" > "${IMG##*/}.xz.sha256")
rm -rf "${R:?}" "${W:?}/boot.img" "$W/root.img" "$W/initramfs"
set +x
echo "✅ $FLAVOUR image written to: $OUT"
ls -lh "$IMG.xz"
