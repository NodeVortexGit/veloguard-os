# Boot-testing an ISO (`iso/test/`)

The harness every disc of VeloGuardOS is checked with. Host needs:
`qemu-system-x86_64` (≥ 7.1 for PNG screenshots, else ImageMagick), UEFI
firmware (`ovmf` / `edk2-ovmf`), Python 3. For the ARM discs
(`VM_ARCH=aarch64`): `qemu-system-aarch64` and its firmware
(`qemu-efi-aarch64` / `edk2-aarch64`).

```bash
export VM_DIR=/tmp/vg-vm                       # sockets, NVRAM, screenshots
iso/test/boot.sh out/veloguardos-vm-*.iso > /tmp/vg-vm.log 2>&1 &   # uefi (default) or bios
iso/test/shot.py boot-menu                     # → $VM_DIR/boot-menu.png
iso/test/qga.py wait                           # until the guest agent answers (≤ 900 s)
iso/test/qga.py sh 'systemctl --failed --no-legend'    # any command, as root
iso/test/qga.py guest-shutdown                 # power off (or: kill "$(cat $VM_DIR/qemu.pid)")
```

What `boot.sh` sets, and why: q35; 4 vCPUs, 6 GiB (GNOME on the VM disc
wants it); the ISO on an IDE CD-ROM with `bootindex=0`, so it boots through its
own loader — systemd-boot under OVMF, syslinux under `bios` (archiso
releng's `bootmodes`) — like a user's VM;
`virtio-vga` at 1280×800 (rendering is Mesa llvmpipe: *Accelerated: no*);
`usb-tablet` for absolute clicks; a virtio-serial port for the QEMU guest agent
(every disc runs `qemu-guest-agent` — it's how every check talks to the guest)
and a `qemu-vdagent` (SPICE) port for `spice-vdagentd`; serial, HMP monitor
and QMP on UNIX sockets; a fresh copy of the OVMF NVRAM each boot. Without
`/dev/kvm` it emulates (TCG, `-cpu Nehalem`); with it, `-accel kvm -cpu host`
(not exercised here: no KVM in the container these checks ran in).

**The ARM discs**: `VM_ARCH=aarch64 iso/test/boot.sh out/veloguardos-*-aarch64.iso`
— QEMU's `virt` machine, UEFI only, a virtio GPU, the disc on a SCSI CD-ROM.
Emulated on x86_64 the desktop is up about six minutes after power-on. Their
root file system is gzip, not zstd: Arch Linux ARM's kernel has no zstd in its
squashfs (`iso/build.sh`), and such a disc stops in the initramfs with
*"squashfs: Filesystem uses "zstd" compression. This is not supported."*

**Under TCG, expect** (4 host cores, a build sharing them): the guest agent
answers ~3 min after power-on (198 s measured); GNOME needs ~7 more to draw. A compositor runs a second or more behind the app, so
Quickshell's 340 ms slide shows as several seconds — film motion with a 10×
slower debug copy of `VoicePopup.qml`. `xdg-desktop-portal(-gnome)` time out
once (*Failed to open service channel Wayland connection … Timeout was
reached*) and come up on systemd's retry; `systemd-time-wait-sync` keeps
`systemctl is-system-running` at *starting* where NTP is blocked — both the
emulator/network, not the disc. The one failed unit on a healthy live disc is
`systemd-loop@…sr0`.

**Into the live session** (user `veloguard`, uid 1000, autologin — SDDM →
Hyprland on the regular disc, GDM → GNOME on the VM disc, SDDM → Steam or
VeloGuard TV on the gaming and theater ones; without a GPU gamescope can't
start and the gaming disc shows Hyprland and says why):

```bash
# GNOME: wait for the shell, then ask it
iso/test/qga.py sh 'journalctl -b -o cat _COMM=gnome-shell | grep -q "GNOME Shell started"'
iso/test/qga.py sh 'sudo -u veloguard env DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus gnome-extensions info veloguard@veloguardos'
# Hyprland: hyprctl needs the instance signature
iso/test/qga.py sh 'S=$(basename "$(ls -d /run/user/1000/hypr/*/ | head -1)"); sudo -u veloguard env XDG_RUNTIME_DIR=/run/user/1000 HYPRLAND_INSTANCE_SIGNATURE=$S hyprctl layers'
```

Changing the GNOME extension needs a new session: `loginctl terminate-user
veloguard` **then** `systemctl restart gdm` (restarting GDM alone a second
time lands on the greeter, not the autologin).

The checks the 2026-12-05 discs passed: `systemctl --failed` (only the `sr0`
loop unit); `veloguard-honeypot` active with `NRestarts=0` and no
`226/NAMESPACE` in its journal; `/var/log/veloguard` present at boot;
`veloguard-agent-refresh.service` enabled and run at login; no Quickshell
*"built against Qt …"* warning in the user journal; on GNOME, the extension
*ACTIVE* with nothing from it in the shell's journal; the card hanging flush
from the bar (screenshot).

A Wi-Fi router for a VM that has no Wi-Fi card — copy `fake-wifi.sh` into the
guest and run it there as root: `fake-wifi.sh up "Living Room" some-password`
gives the guest an ordinary-looking Wi-Fi card and, in a network namespace of
its own, an access point with DHCP to connect it to (`fake-wifi.sh down` takes
both away).

Other helpers: `click.py X Y [left|right|middle]` / `click.py move X Y`
(screen pixels), `key.py ret` / `key.py meta_l-ret` (HMP `sendkey` names).
Find QEMU with `pgrep qemu-system` — `pgrep -x qemu-system-x86_64` never
matches (process names stop at 15 characters).

## The server card image (`boot-pi.sh`)

A Pi has no UEFI, so the card image (`iso/build-pi.sh`) is started with the
kernel, initramfs and device tree from its own boot partition. Host needs:
`qemu-system-aarch64`, `qemu-img`, `mtools`.

```bash
xz -dk out/veloguardos-server-rpi-*.img.xz
export VM_DIR=/tmp/vg-pi
# fill in a user first, or the first start waits at the screen:
#   mcopy -i IMG@@4M ::/veloguard.txt . ; edit ; mcopy -o -i IMG@@4M veloguard.txt ::/
iso/test/boot-pi.sh out/veloguardos-server-rpi-*.img > /tmp/vg-pi.log 2>&1 &   # virt (default) or raspi3b
tail -f "$VM_DIR/serial.log"
mtype -i "$VM_DIR/card.img@@4M" ::/veloguard-status.txt      # after the first start
kill "$(cat "$VM_DIR/qemu.pid")"
```

It boots a copy, `$VM_DIR/card.img`, grown to `VM_SIZE` (8 G): a first start
writes to the card. A reboot in the guest ends QEMU (the first start rewrites
`cmdline.txt`, which has to be read again): give `$VM_DIR/card.img` itself to
start the same card again.
`virt` (Cortex-A76, virtio-MMIO disk and network) is the quicker one and has
only the serial console; `raspi3b` is QEMU's Raspberry Pi 3 with the image as
its SD card, its screen read with the monitor's `screendump`: it shows the Pi
kind of boot, but prints nothing on serial. Neither is a Pi 5: the Pi 5's own
hardware (RP1: its USB, Ethernet and GPIO; NVMe; Wi-Fi) is only tried on a real
one. Emulated, a first start is "Ready" after about three minutes; the hardware
step then keeps the machine busy for several more.

## Building the ISO without Arch (a container)

`iso/build.sh` needs an Arch userland (`mkarchiso`). On another distro: unpack
`archlinux-bootstrap-x86_64.tar.zst` (from an Arch mirror's `iso/latest/`),
`pacman-key --init && pacman-key --populate archlinux` and `pacman -S
archiso` inside it, then build in a chroot with `proc`, `sys`, `dev` (bind) and
a tmpfs `run` mounted, from a clean environment:

```bash
chroot "$ROOT" /usr/bin/env -i PATH=/usr/local/sbin:/usr/local/bin:/usr/bin HOME=/root LANG=C.UTF-8 \
  bash -c 'cd /root/veloguard-os && OUT=/root/out WORK=/root/work-vm PROFILE=/root/profile-vm bash iso/build.sh vm'
```

Behind a TLS-intercepting proxy, pass `HTTPS_PROXY`/`https_proxy`/`http_proxy`
through `env -i` and add the proxy's CA inside the root (`trust anchor --store
ca.crt`); never turn verification off. One flavour is ~2.3–3.5 GB out, plus
several GB of `WORK` (the unpacked root); keep `WORK` per flavour.

## The X11 rices without a VM (i3, Xfce)

The card on i3/Xfce was verified in the same Arch root with `xorg-server-xvfb
i3-wm polybar xfce4 xfce4-genmon-plugin quickshell imagemagick xdotool`:
`Xvfb :9 -screen 0 1280x800x24 &`, then the rice's own startup on `DISPLAY=:9`
(i3 with `desktop/defaults/i3/config` → `veloguard-desktop-autostart`; Xfce
with the panel layout `veloguard-desktop-setup` writes), `veloguard-voice
demo`, `qs -c veloguard ipc call voice setup`, screenshots with `import
-window root`. Stop a session by matching `/proc/PID/root` against the root,
never with `pkill -f` patterns (they match the shell running them).
