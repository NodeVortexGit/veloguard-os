#!/bin/bash
# iso/test/boot.sh ISO|none [uefi|bios] — boot a VeloGuardOS ISO the way a VM user
# would (its own boot loader, no direct-kernel tricks), headless, with every
# channel the ISO checks use. Run it in the background; it stays in the
# foreground of its own shell until the guest powers off.
#
#   $VM_DIR/qmp.sock     QMP: screenshots (shot.py), the pointer (click.py)
#   $VM_DIR/mon.sock     HMP monitor: keys (key.py)
#   $VM_DIR/qga.sock     the QEMU guest agent (qga.py) — both discs run it
#   $VM_DIR/serial.sock  the serial console
#   $VM_DIR/qemu.pid     QEMU's pid (stop it with: kill "$(cat "$VM_DIR/qemu.pid")")
#
# Environment:
#   VM_DIR    state directory (default: $XDG_RUNTIME_DIR/veloguard-vm, else /tmp/veloguard-vm)
#   VM_MEM    MiB of RAM (default 6144 — GNOME on the VM disc wants it)
#   VM_CPUS   vCPUs (default 4)
#   VM_CPU    CPU model under emulation (default Nehalem — what every ISO check used)
#   DISK      a raw image attached as a virtio disk (an install target);
#             with ISO "none" the machine boots from it (an installed system)
#   HOSTFWD   e.g. tcp::2222-:22 — a host port forwarded into the guest
#   OVMF_CODE / OVMF_VARS   UEFI firmware, if not in a known place
#
# With a writable /dev/kvm it uses KVM; without (a cloud container) TCG —
# pure emulation, a few minutes to boot: see iso/test/README.md.
# (c) VeloGuardOS — IVELINYTBG1
set -euo pipefail
ISO="${1:?usage: boot.sh ISO|none [uefi|bios]}"
FW="${2:-uefi}"
VM_DIR="${VM_DIR:-${XDG_RUNTIME_DIR:-/tmp}/veloguard-vm}"
mkdir -p "$VM_DIR"
: > "$VM_DIR/serial.log"

fw=()
if [ "$FW" = uefi ]; then
  if [ -z "${OVMF_CODE:-}" ]; then
    # Debian/Ubuntu (ovmf), then Arch (edk2-ovmf)
    for pair in /usr/share/OVMF/OVMF_CODE_4M.fd:/usr/share/OVMF/OVMF_VARS_4M.fd \
                /usr/share/edk2/x64/OVMF_CODE.4m.fd:/usr/share/edk2/x64/OVMF_VARS.4m.fd; do
      if [ -f "${pair%%:*}" ] && [ -f "${pair#*:}" ]; then
        OVMF_CODE="${pair%%:*}" OVMF_VARS="${pair#*:}"; break
      fi
    done
  fi
  [ -n "${OVMF_CODE:-}" ] && [ -n "${OVMF_VARS:-}" ] ||
    { echo "boot.sh: no UEFI firmware found — install ovmf/edk2-ovmf or set OVMF_CODE and OVMF_VARS" >&2; exit 1; }
  cp "$OVMF_VARS" "$VM_DIR/uefi-vars.fd"      # a fresh NVRAM each boot
  fw=(-drive "if=pflash,format=raw,readonly=on,file=$OVMF_CODE"
      -drive "if=pflash,format=raw,file=$VM_DIR/uefi-vars.fd")
elif [ "$FW" != bios ]; then
  echo "boot.sh: firmware is uefi or bios, not '$FW'" >&2; exit 2
fi

if [ -w /dev/kvm ]; then
  accel=(-accel kvm -cpu host)
else
  accel=(-accel tcg,thread=multi -cpu "${VM_CPU:-Nehalem}")
fi
disk=()
if [ -n "${DISK:-}" ]; then
  if [ "$ISO" = none ]; then
    disk=(-drive "file=$DISK,if=none,id=hd,format=raw,cache=unsafe" -device virtio-blk-pci,drive=hd,bootindex=0)
  else
    disk=(-drive "file=$DISK,if=virtio,format=raw,cache=unsafe")
  fi
fi
cd_=()
[ "$ISO" = none ] || cd_=(-drive "file=$ISO,media=cdrom,if=none,id=cd,readonly=on" -device ide-cd,drive=cd,bootindex=0)
nic="user,model=virtio-net-pci${HOSTFWD:+,hostfwd=$HOSTFWD}"

exec qemu-system-x86_64 -machine q35 "${accel[@]}" -smp "${VM_CPUS:-4}" -m "${VM_MEM:-6144}" \
  "${fw[@]}" \
  "${cd_[@]}" \
  "${disk[@]}" \
  -nic "$nic" \
  -device virtio-vga,xres=1280,yres=800 -display none \
  -device qemu-xhci -device usb-tablet \
  -device virtio-serial-pci \
  -chardev "socket,id=qga0,path=$VM_DIR/qga.sock,server=on,wait=off" \
  -device virtserialport,chardev=qga0,name=org.qemu.guest_agent.0 \
  -chardev qemu-vdagent,id=vda0,clipboard=on \
  -device virtserialport,chardev=vda0,name=com.redhat.spice.0 \
  -chardev "socket,id=s0,path=$VM_DIR/serial.sock,server=on,wait=off,logfile=$VM_DIR/serial.log" \
  -serial chardev:s0 \
  -monitor "unix:$VM_DIR/mon.sock,server,nowait" \
  -qmp "unix:$VM_DIR/qmp.sock,server,nowait" \
  -pidfile "$VM_DIR/qemu.pid"
