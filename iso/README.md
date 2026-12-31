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
three aarch64 ones, or all seven, and keeps them as the run's artifacts; a
`v*` tag builds all and attaches them to a Release. Locally, on Arch or in an
Arch container (as root), for the machine's own architecture:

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
