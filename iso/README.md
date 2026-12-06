# VeloGuardOS ISO — live USB (archiso)

Builds a **live, bootable, mutable** VeloGuardOS ISO — boot it or `dd` it to a
USB stick and it runs live, with an "Install to Disk" option. Built by
[`build.sh`](build.sh), which layers our overlay on top of archiso's official
`releng` profile (so the BIOS+UEFI boot configs are always correct).

## Two discs

| | `veloguardos-*.iso` (regular) | `veloguardos-vm-*.iso` (for virtual machines) |
|---|---|---|
| On the disc, live and as the installer's default | VeloGuard Hyprland (SDDM) | **GNOME** (GDM) |
| Offline install gets | VeloGuard Hyprland | GNOME |
| Hardware | firmware, Wi-Fi, Bluetooth, the Broadcom driver depot | none of it: a VM has no such hardware |
| Guest tools | console-only (from archiso) | QEMU/KVM (`qemu-guest-agent`, `spice-vdagent`), VirtualBox, VMware, Hyper-V — each starts only on its own hypervisor |
| Tuning | — | animations off (software rendering), no auto-suspend, the power button powers off, blank after 15 min, journal ≤ 256 MB |

Both come from the same tree; a **flavour** is `iso/flavours/<name>/`:
`flavour.conf` (which desktop is on the disc, its display manager, the ISO's
name), `packages.add` / `packages.drop`, and an `airootfs/` overlay. Every
other desktop is still on the Desktop page of both installers (downloaded
during installation). An installed system remembers its flavour
(`/usr/share/veloguard/flavour.conf`), so `veloguard-update` keeps a VM
install a VM install.

## What's in it

- Arch base + an **Omarchy-derived Hyprland desktop on Wayland + PipeWire**
  (Waybar, mako, wofi, SDDM autologin → Hyprland via uwsm), NetworkManager.
  The desktop is vendored hermetically from `desktop/` (official Arch repos
  only, no AUR); see [`desktop/README.md`](../desktop/README.md).
- The **VeloGuard guard** at `/opt/veloguard` with `veloguard`, `veloguard-vpn`,
  `veloguard-update`, `veloguard-install`, `veloguard-bulgarian-mode` on `PATH`.
- Security stack: `nftables`, `wireguard-tools`, `bubblewrap`, `tor`.
- `flatpak`, `mpv`/`ffmpeg`, broad filesystem tools.
- **Updater baked in**: `veloguard-update.timer` is enabled (signed, fail-closed;
  stays quiet until you add your release key — see `veloguard/keys/SIGNING.md`).
- Bulgarian Mode assets at `/opt/Bulgarian_Mode` + its launcher. 🇧🇬
- **Install VeloGuardOS** launcher → **Calamares**, the one installer
  (archinstall is gone). Beyond the stock pages it adds a **Desktop** page —
  Clean Config (NodeVortex's Hyprland rice, installed exactly as published,
  pre-selected on laptops), VeloGuard Hyprland, GNOME, Xfce, niri, i3, COSMIC,
  or **Headless** (no desktop: text login, desktop stack removed; the guard,
  VPN, drivers and Ollama stay). The installer wears the default VeloGuard
  theme (navy + cyan). During installation it probes every
  component (`veloguard-hwprobe`) and installs its drivers: NVIDIA (open/
  legacy, DKMS for every kernel), Vulkan, VA-API, Broadcom `wl`, Bluetooth,
  and on laptops power-profiles/thermald/sensors/fingerprint/Thunderbolt and
  NVIDIA PRIME power management. Offline installs still work: VeloGuard
  Hyprland is on the disc, and the drivers + chosen desktop finish on the
  first online boot (`veloguard-hardware.service`).

## Build it

In CI: push a `v*` tag → `.github/workflows/build-iso.yml` builds both and
attaches them to a Release. **Not until 0.1.1 is signed:** that Release
becomes the repo's *latest*, and the manifest signed before 0.1.1 fetches the
kernel from `releases/latest/download/…` (`docs/OPEN-ITEMS.md` §7). 0.1.1's
names the Release tag (`kernel-v7.0`), so once it's signed, tags are safe. Locally, on Arch or in an Arch container (as root):

```bash
pacman -Sy --needed archiso
bash iso/build.sh            # → ./out/veloguardos-*.iso      (regular)
bash iso/build.sh vm         # → ./out/veloguardos-vm-*.iso   (virtual machines)
bash iso/build.sh all        # both, one after the other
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
(tested by the owner, 2026-12-06). Both discs are under 4 GiB, so any
filesystem Ventoy offers holds them.

## The custom kernel (retired)

**Retired 2026-12-06** — the disc and every install run Arch's `linux`; see
[`../kernel/README.md`](../kernel/README.md) for why and how to revive it. What
follows is how it was meant to work.

The ISO uses Arch's `linux` for a guaranteed-bootable base. To run the
**VeloGuardOS kernel** (Linus's tree + `veloguard/kernel/*.config`), build it and
install it on top — a `linux-veloguard` package + CI job is the clean next step.
