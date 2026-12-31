# VeloGuardOS ISO — live USB (archiso)

Builds the **live, bootable** VeloGuardOS discs: write one to a USB stick, start
from it, look around, install it. Built by [`build.sh`](build.sh), which layers
our overlay on top of archiso's official `releng` profile (so the BIOS + UEFI
boot configs are always correct).

The boot menu's first entry, **Start VeloGuardOS**, is the live system.
**Install VeloGuardOS** is the same with the installer already open and nothing
before it (the gaming disc starts Steam otherwise, the theater disc the TV).

## The discs

| | regular | vm | gaming | theater |
|---|---|---|---|---|
| File | `veloguardos-*.iso` | `veloguardos-vm-*.iso` | `veloguardos-gaming-*.iso` | `veloguardos-theater-*.iso` |
| For | a laptop or desktop | virtual machines | a gaming PC | the PC under the TV |
| Starts in | VeloGuard Hyprland (SDDM) | **GNOME** (GDM) | Steam's gamepad UI under gamescope | VeloGuard TV, made for a remote |
| Its desktop | VeloGuard Hyprland | GNOME | VeloGuard Hyprland | VeloGuard Hyprland |
| Hardware | every driver and firmware family; the installer keeps what the machine needs | none of it: a VM has no such hardware | as regular, and NVIDIA's driver on the disc | as regular |
| Of its own | — | guest tools for QEMU/KVM, VirtualBox, VMware and Hyper-V (each starts only on its own hypervisor); animations off, no suspend, journal ≤ 256 MB | Steam with its 32-bit libraries, gamescope, MangoHud, GameMode | Kodi, a browser for YouTube's TV site, HDMI-CEC |
| ARM (aarch64, UEFI) | yes | yes | no: Steam is x86 only | yes |

All come from the same tree; a **flavour** is `iso/flavours/<name>/`:
`flavour.conf` (which desktop is on the disc, its display manager, the session
it starts, the ISO's name), `packages.add` / `packages.drop`, and an `airootfs/`
overlay. The other desktops are on the installer's Desktop page (downloaded
once the machine is online). An installed system remembers its flavour
(`/usr/share/veloguard/flavour.conf`), so `veloguard-update` keeps a VM
install a VM install.

What a live session writes stays in RAM: up to half of it, taken as it's used.

The ARM discs carry what Arch Linux ARM packages. Where ours are x86_64 builds,
that's stock Hyprland (without several cursors), wofi's application menu on
Albert's keys, and no Brother driver. Codex comes from npm there, the Tor
Browser from the Tor Project itself; Discord and Viber don't exist for ARM.

## The server image (Raspberry Pi 5)

VeloGuardOS as a server, without a desktop: the guard, an AI agent (Hermes and
the others), Home Assistant in Docker, optionally the voice stack. For the
Raspberry Pi 5 (and 4). A Pi starts through its own firmware, not UEFI, so this
is no disc but a **card image** for an SD card, USB stick or NVMe drive:
`veloguardos-server-rpi-YYYY.MM.DD-aarch64.img.xz`.

1. Write it to the card (Raspberry Pi Imager → *Use custom*, without its own
   settings; or `xz -dc veloguardos-server-rpi-*.img.xz | sudo dd of=/dev/sdX bs=4M`,
   which erases `/dev/sdX`: check which it is).
2. Open the card's first partition (`VELOGUARD`, readable on any computer) and
   fill in `veloguard.txt`: your user name and password, your SSH public key or
   the fleet's line, Wi-Fi if there is no cable.
3. Put the card into the Pi and switch it on. The first start takes some
   minutes, grows the system to the whole card, and writes what happened to
   `veloguard-status.txt` beside `veloguard.txt`. The passwords in
   `veloguard.txt` are erased.
4. `ssh you@veloguard-pi.local` (the name is `name` in `veloguard.txt`).

- **SSH takes keys only.** Without `ssh_key` or `fleet`, SSH stays off and the
  Pi is reached with a screen and keyboard alone.
- A missing or unusable user name or password is asked for on the screen; on a
  Pi without one, the status file says so — fix `veloguard.txt` and restart.
- The firewall lets in only what you asked for: SSH (22), `name.local` (UDP
  5353), Home Assistant (8123). More: a line in `/etc/veloguard/open-ports`,
  then `sudo systemctl reload veloguard-firewall`. It forwards nothing, so
  Docker containers need host networking (`--network host`) to reach the network.
- **Agents** (`agents = hermes`, or several): installed once the Pi is online;
  the first one named is the guard's brain (another: `veloguard-agent set …`).
  Nobody sits at a screen to be asked, so what the guard would ask about is
  refused: do that yourself over SSH.
- **Home Assistant** (`home_assistant = yes`) is downloaded on the first start
  and served at `http://name.local:8123`. A Zigbee stick:
  `HA_ARGS=--device /dev/ttyACM0` in `/etc/veloguard/home-assistant.env`, then
  `sudo veloguard integrity update` (the guard watches that folder).
- **Voice** (a USB microphone and speaker):
  `sudo /opt/veloguard/provision/install-voice.sh`.

Build it on Arch Linux ARM, or on x86_64 Arch with QEMU's binfmt for aarch64,
as root: `bash iso/build.sh server` (it hands over to
[`build-pi.sh`](build-pi.sh); needs `arch-install-scripts mtools dosfstools
e2fsprogs xz mkinitcpio`). The flavour is `flavours/server/`: `packages.list`
is its whole package list, `boot/veloguard.txt` the template, `airootfs/` its
units. To try an image in QEMU: [`test/boot-pi.sh`](test/README.md).

## What's in it

- Arch base + an **Omarchy-derived Hyprland desktop on Wayland + PipeWire**
  (Waybar, swaync, Albert, Quickshell), NetworkManager. The desktop is vendored
  hermetically from `desktop/`; see [`desktop/README.md`](../desktop/README.md).
  Everything comes from the official Arch repositories except the few packages
  in `iso/pkgs`, built from the recipes in `iso/pkgs-src`.
- The **VeloGuard guard** at `/opt/veloguard`, its programs on `PATH`
  (`veloguard`, `veloguard-vpn`, `veloguard-update`, …).
- Security stack: `nftables`, Proton VPN, `bubblewrap`, `firecracker`, `clamav`,
  Tor Browser.
- `flatpak`, `vlc`/`ffmpeg`, broad filesystem tools, printing and scanning.
- **Updater baked in**: `veloguard-update.timer` is enabled (signed, fail-closed;
  see `veloguard/keys/SIGNING.md`).
- Bulgarian Mode assets at `/opt/Bulgarian_Mode` + its launcher. 🇧🇬
- **Install VeloGuardOS**, VeloGuard's own installer (`rust/installer`): offline,
  under a minute on an SSD. It keeps only the drivers and firmware this
  machine's devices use (`veloguard-hwplan`); what needs a network arrives in
  the background at the first start with one.
- **Install VeloGuardOS (advanced)**, Calamares: your own partitions, dual boot,
  LVM. It adds a **Desktop** page — Clean Config (NodeVortex's Hyprland rice,
  installed exactly as published, pre-selected on laptops), VeloGuard Hyprland,
  GNOME, Xfce, niri, i3, COSMIC, or **Headless** (no desktop: text login; the
  guard, VPN, drivers and Ollama stay). It doesn't start at the moment:
  [`docs/OPEN-ITEMS.md`](../docs/OPEN-ITEMS.md) §3.

## Build it

In CI: Actions → *Build VeloGuardOS ISO* builds the four x86_64 discs, the
three aarch64 ones with the Pi's card image, or everything, and keeps them as
the run's artifacts; a `v*` tag builds all and attaches them to a Release.
Locally, on Arch or in an Arch container (as root), for the machine's own
architecture:

```bash
pacman -Sy --needed archiso
bash iso/build.sh            # → ./out/veloguardos-*.iso      (regular)
bash iso/build.sh vm         # → ./out/veloguardos-vm-*.iso   (or gaming, theater)
bash iso/build.sh all        # every one, one after the other
# OUT=…, WORK=… and PROFILE=… move the output, work and profile directories;
# WORK must be empty (mkarchiso would reuse what's there) and goes once written

# from any distro with podman/docker:
podman run --rm --privileged -v "$PWD":/repo -w /repo archlinux:latest \
  bash -c 'pacman -Sy --noconfirm archiso && bash iso/build.sh all'
```

Write it to a USB stick (this erases the stick):

```bash
sudo dd if=out/veloguardos-*.iso of=/dev/sdX bs=4M status=progress oflag=sync
```

Or several discs on one stick with [Ventoy](https://www.ventoy.net): copy the
`.iso` files onto it and pick one at boot — VeloGuardOS boots that way
(tested by the owner, 2026-12-06). Every disc is under 4 GiB, so any
filesystem Ventoy offers holds them.

## The custom kernel (retired)

**Retired 2026-12-06** — the disc and every install run Arch's `linux`; see
[`../kernel/README.md`](../kernel/README.md) for why and how to revive it. What
follows is how it was meant to work.

The ISO uses Arch's `linux` for a guaranteed-bootable base. To run the
**VeloGuardOS kernel** (Linus's tree + `veloguard/kernel/*.config`), build it and
install it on top — a `linux-veloguard` package + CI job is the clean next step.
