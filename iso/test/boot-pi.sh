#!/bin/bash
# iso/test/boot-pi.sh IMAGE.img [virt|raspi3b] — start a server card image
# (iso/build-pi.sh; unpack it first: xz -dk) in QEMU with the Pi's own kernel,
# initramfs and device tree, taken out of the image's boot partition. It stays
# in the foreground until the guest powers off: run it in the background.
#
# A first start WRITES to the card (it grows, takes an id of its own, erases the
# passwords in veloguard.txt, writes veloguard-status.txt), so a copy is booted:
# $VM_DIR/card.img. IMAGE is never changed — to start the same card again, give
# $VM_DIR/card.img itself. A reboot in the guest ends QEMU: a Pi reads
# cmdline.txt afresh each time (and the first start rewrites it), so start the
# card again with this script.
#
#   virt     (default) QEMU's ARM machine with virtio-MMIO devices (this kernel
#            has no PCI host for it). The serial console is on the socket.
#   raspi3b  QEMU's Raspberry Pi 3: the image as its SD card, USB network and
#            keyboard. Its screen: echo "screendump $VM_DIR/screen.ppm" |
#            socat - "$VM_DIR/mon.sock". Nothing on its serial line. QEMU's USB
#            network card has the id of a cable between two computers, which
#            systemd gives a link-local address and no DHCP: use virt for ssh.
#
#   $VM_DIR/serial.sock  the serial console (all of it in serial.log)
#   $VM_DIR/mon.sock     HMP monitor
#   $VM_DIR/qemu.pid     QEMU's pid (stop it with: kill "$(cat "$VM_DIR/qemu.pid")")
#
# Environment:
#   VM_DIR    state directory (default: $XDG_RUNTIME_DIR/veloguard-pi, else /tmp/veloguard-pi)
#   VM_MEM    MiB of RAM (default 4096; raspi3b always has 1024)
#   VM_CPUS   vCPUs (default 4; raspi3b always has 4)
#   VM_SIZE   the card's size (default 8G, more than the image: it has to grow;
#             for raspi3b a power of two)
#   HOSTFWD   a host port forwarded into the guest (default tcp:127.0.0.1:2222-:22)
#
# Read the status afterwards:  mtype -i "$VM_DIR/card.img@@4M" ::/veloguard-status.txt
# Needs qemu-system-aarch64, qemu-img and mtools.
# (c) VeloGuardOS — IVELINYTBG1
set -euo pipefail
IMG="${1:?usage: boot-pi.sh IMAGE.img [virt|raspi3b]}"
BOARD="${2:-virt}"
VM_DIR="${VM_DIR:-${XDG_RUNTIME_DIR:-/tmp}/veloguard-pi}"
case "$BOARD" in virt|raspi3b) ;; *) echo "boot-pi.sh: virt or raspi3b, not '$BOARD'" >&2; exit 2 ;; esac
[ -f "$IMG" ] || { echo "boot-pi.sh: no $IMG" >&2; exit 2; }
for t in qemu-system-aarch64 qemu-img mcopy; do
  command -v "$t" >/dev/null || { echo "boot-pi.sh: $t is missing" >&2; exit 1; }
done
mkdir -p "$VM_DIR"
: > "$VM_DIR/serial.log"
card="$VM_DIR/card.img"
if [ ! "$IMG" -ef "$card" ]; then
  cp --sparse=always "$IMG" "$card"
  qemu-img resize -q -f raw "$card" "${VM_SIZE:-8G}"
fi

# what the Pi's firmware would load, from the boot partition (at 4 MiB)
dtb=bcm2710-rpi-3-b.dtb
files=(kernel8.img initramfs-linux.img cmdline.txt)
[ "$BOARD" = virt ] || files+=("$dtb")
for f in "${files[@]}"; do
  rm -f "$VM_DIR/$f"
  mcopy -i "$card@@4M" "::/$f" "$VM_DIR/$f"
done
# the serial line, not the Pi's own UART's name — and last: that is /dev/console
append="$(sed 's/console=serial0,115200 console=tty1/console=tty1 console=ttyAMA0,115200/' "$VM_DIR/cmdline.txt")"

common=(-no-reboot -kernel "$VM_DIR/kernel8.img" -initrd "$VM_DIR/initramfs-linux.img" -append "$append" -display none
        -chardev "socket,id=s0,path=$VM_DIR/serial.sock,server=on,wait=off,logfile=$VM_DIR/serial.log" -serial chardev:s0
        -monitor "unix:$VM_DIR/mon.sock,server,nowait" -pidfile "$VM_DIR/qemu.pid")
net="user,id=n0,hostfwd=${HOSTFWD:-tcp:127.0.0.1:2222-:22}"
if [ "$BOARD" = virt ]; then
  exec qemu-system-aarch64 -machine virt -cpu cortex-a76 -smp "${VM_CPUS:-4}" -m "${VM_MEM:-4096}" \
    -accel tcg,thread=multi "${common[@]}" \
    -drive "file=$card,if=none,id=hd,format=raw,cache=unsafe" -device virtio-blk-device,drive=hd \
    -netdev "$net" -device virtio-net-device,netdev=n0
else
  exec qemu-system-aarch64 -machine raspi3b "${common[@]}" -dtb "$VM_DIR/$dtb" \
    -drive "file=$card,if=sd,format=raw,cache=unsafe" \
    -netdev "$net" -device usb-net,netdev=n0 -device usb-kbd
fi
