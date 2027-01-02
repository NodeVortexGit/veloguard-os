# VeloGuardOS desktop layer (Omarchy-style Hyprland)

This directory is the VeloGuardOS **desktop**: an Omarchy-derived Hyprland
(Wayland tiling) environment, re-branded and made **self-contained** so the ISO
builds hermetically from official Arch repos. It replaces the old GNOME/GDM
desktop while the VeloGuard **guard** (kernel, `veloguard`, VPN, honeypot, updater,
installer) is unchanged and is wired into the desktop.

Derived from Omarchy (MIT, © David Heinemeier Hansson / 37signals). See
[`omarchy/OMARCHY-LICENSE`](omarchy/OMARCHY-LICENSE) and
[`omarchy/PROVENANCE.md`](omarchy/PROVENANCE.md).

## Layout

| Path | Installed to | What it is |
|---|---|---|
| `defaults/hypr/` | `/usr/share/veloguard/desktop/hypr/` | Shipped Hyprland defaults (envs, autostart, look'n'feel, window rules, keybindings). Read-only. |
| `skel/.config/` | `/etc/skel/.config/` → every user's `~/.config` | Per-user configs: Hyprland entry + overrides, Waybar, mako, wofi, alacritty, hyprlock, hypridle. |
| `themes/<name>/` | `/usr/share/veloguard/themes/<name>/` | Themes (colors for Hyprland/Waybar/mako/alacritty/hyprlock). Default: `veloguard`. |
| `login/` | `/usr/share/sddm/themes/veloguard/`, `/usr/share/gnome-shell/extensions/veloguard-login@veloguardos/` | VeloGuardOS's own login screen, one design for both login managers (see below). |
| `art/` | `/usr/share/pixmaps/veloguard*.svg` | The logo as vectors (GNOME's login screen and About page), and the scripts that draw it and Aurora's wallpaper. |
| `hardware/` | `/usr/share/veloguard/hardware/` | The driver plan and firmware index; the setup itself is `veloguard-hardware`, run at first boot (see below). |
| `agents/` | `/usr/share/veloguard/agents/` | Agent plugin: MCP config + skill for driving the guard (see below). |
| `bin/` | `/usr/local/bin/` | Guard↔desktop helpers (see below). |
| `packages.desktop` | — | The desktop package set (official repos only). |
| `packages.gnome` | — | GNOME as VeloGuard sets it up: the VM disc's desktop, and what the installer adds when GNOME is picked. |

## Keybindings — stock Hyprland defaults

By request, VeloGuardOS uses the **default Hyprland keybindings** (not Omarchy's):
`defaults/hypr/bindings/hyprland-default.lua` (SUPER+Q terminal, SUPER+C close,
SUPER+E files, SUPER+R launcher, SUPER+V float, SUPER 1-0 workspaces, …). Only
the app variables point at VeloGuard's shipped apps. Omarchy's **look & feel**
(gaps/blur/animations, Waybar, mako, theming) is kept. VeloGuard's own additions
live in `veloguard.lua`, all under SUPER+SHIFT / SUPER+CTRL so they never
clobber a default.

## Hyprland config is Lua

Hyprland 0.57 removed `hyprland.conf`: it reads only `~/.config/hypr/hyprland.lua`
(Lua configs work since 0.55). VeloGuard's Hyprland config is Lua:

- `defaults/hypr/init.lua` loads the shipped defaults (`envs`, `autostart`,
  `looknfeel`, `windows`, `bindings/*`, the NVIDIA env when present, the active
  theme's `hyprland.lua`); `skel/.config/hypr/hyprland.lua` loads that, then the
  user's own `monitors/input/bindings/looknfeel/autostart.lua`, which win.
- The `*.conf` twins stay for accounts that still `source` them;
  `defaults/hypr/legacy-skel/` keeps the old per-user `.conf` files so
  `veloguard-hypr-migrate` can tell a user's own changes from VeloGuard's.
- `veloguard-hypr-migrate` moves `.conf` accounts to Lua, converting the usual
  personal settings (monitors, input/keyboard layout, `bind`/`unbind` with
  `exec`, `exec-once`, simple looks) and listing what it couldn't in
  `~/.config/hypr/MIGRATED-FROM-CONF.txt`. A pacman hook runs it whenever
  Hyprland is installed or upgraded.
- `hyprctl dispatch` takes Lua since 0.57 (`hl.dsp.exit()`), so scripts go
  through `veloguard-hypr dpms on|off|toggle` / `veloguard-hypr exit`.

## Hardware / drivers: only what this machine needs

The disc carries every driver a real machine might need — every firmware
family, Vulkan and video decoding for Intel, AMD and NVIDIA (Mesa's NVK), CPU
microcode for both vendors, laptop and VM helpers (`iso/packages.hardware`) —
so the live session boots anything and the installation never downloads a
driver. **The installed system keeps only what its own devices need.**

`veloguard-hwplan` (Rust, `rust/hw`) decides, offline, in well under a second:

- **Firmware is measured, not listed.** For every device in sysfs it finds the
  kernel modules that bind it (the kernel's own `modules.alias`), follows their
  dependencies, and collects the firmware files those modules declare. Every
  installed package holding firmware is kept when it holds one of those files
  and dropped otherwise. A USB Bluetooth radio counts only its own vendor's
  helper (`[bluetooth_helpers]`), not every vendor's.
- **Driver packages follow `hardware/plan.toml`'s rules**: microcode by CPU
  vendor, Vulkan/VA-API by GPU vendor, NVIDIA's open driver for Turing and
  newer, `broadcom-wl-dkms` only for wl-only chips, SOF firmware when an SOF audio
  driver binds, thermald on Intel laptops, the sensor, fingerprint and
  Thunderbolt helpers when the hardware is there, each hypervisor's guest tools
  only in that hypervisor's VMs.
- Nothing a kept package depends on is dropped; the `linux-firmware` meta
  package goes when its families do. `linux-firmware-realtek` and `-mediatek`
  always stay, for a USB Wi-Fi stick plugged in later (no network to fetch
  firmware with otherwise).

`veloguard-hwplan` prints the plan with a reason for every package
(`--json`, `--drop`, `--add`). On a typical Intel laptop it drops ~150 MiB of
firmware, and ~400 MiB in a VM.

The installer (`veloguard-target hardware`) removes what the plan drops, installs
what it adds from the disc's **driver depot** (`/opt/veloguard/drivers`: a
local pacman repo with Arch's signatures — `broadcom-wl-dkms` on every hardware
disc, NVIDIA's driver where the flavour's `DRIVERS` carries it), and applies
the hardware layer's settings — all offline. The first boot with a network
(`veloguard-hardware.service`, `veloguard-hardware`) upgrades the system and
fetches what the depot didn't have (NVIDIA's driver on discs without it); its
`drivers` step also installs firmware for hardware
plugged in since the install, using the firmware index
(`hardware/firmware-index.tsv`: which package holds each firmware file,
rewritten by every ISO build). Re-run any time with `sudo veloguard-hardware`.

The per-device steps (`rust/tools/src/system/hardware/`) are derived from
Omarchy's `install/hardware/` (MIT), with its `omarchy-*` helpers reimplemented
self-contained (`pkg.rs`).

## Printing

CUPS is on every disc and starts on demand; printers are added in **Print
Settings** (system-config-printer) or GNOME's Printers panel. The owner's
**Brother DCP-T530DW** has Brother's own driver (`brother-dcpt530dw`, built from
`iso/pkgs-src/brother-dcpt530dw` into the local repo): plug it in over USB and
a queue named `Brother_DCP-T530DW` appears, with Brother's driver, A4 paper
(Letter on a Letter locale), not shared, and the default printer when there is
none (`sudo brother-dcpt530dw-setup` does the same by hand). CUPS and every
driver's filters get a private `/tmp` (`cups.service.d/10-veloguard.conf`):
Brother's filters write fixed names there.

Scanning: Brother's scanner drivers (brscan4/brscan5, as of 0.4.11/1.8.1)
don't list the DCP-T530DW. A network scanner that speaks eSCL/WSD (AirPrint
scanning) works through `sane-airscan` in Document Scanner.

## AI agent plugin

`veloguard-agent` launches VeloGuard's guarded autonomous agent Omarchy-style
(`Super+Shift+A`, or the guard menu → "AI agent…"). Two brains, both restored in
the guard (`rust/src/ai.rs`): **claude** (API) and **ollama**
(local). Everything the agent does still goes through the guard. External coding
agents (Claude Code, Codex) can drive the guard over MCP — see `agents/`.

## Guard ↔ desktop integration

The old GNOME Shell extension's behavior is ported to Hyprland/Waybar:

| Helper | Role |
|---|---|
| `veloguard-waybar-guard` | Waybar `custom/guard` module — read-only VPN / Wi-Fi-trust / staged-update / guard status, color-coded. |
| `veloguard-guard-menu` | `wofi` menu → VPN connect/import/Tor, Wi-Fi trust toggle, Bulgarian Mode. Wraps the existing `veloguard-vpn`, `veloguard-wifi-trust`, `veloguard-bulgarian-mode` helpers (polkit rules unchanged). |
| `veloguard-powermenu` | Power menu incl. **Reboot & Update** → `veloguard-arm-offline-update`. |
| `veloguard-theme` | Theme switcher (relinks `~/.config/veloguard/current`, live-reloads the session). |
| `veloguard-agent` | Launch the guarded autonomous agent (claude/ollama), Omarchy-style. |
| `veloguard-hardware` | Run the Omarchy-derived driver/hardware setup. |
| `veloguard-firstboot-desktop` | Runs `veloguard setup` once on first graphical login. |

VeloGuard keybindings (added on top of the Hyprland defaults): `Super+Shift+G`
guard menu · `Super+Shift+V` VPN · `Super+Shift+A` agent · `Super+Escape` power
menu · `Super+Shift+T` theme. Full set in `defaults/hypr/bindings/`.

## Every desktop gets the same buttons

The installer's Desktop page offers more than VeloGuard Hyprland. Whichever is
picked, it gets VeloGuard's buttons — the same set as the Hyprland bar: the
guard menu (󰒃), AI plan usage, the guard's state (VPN / network trust /
staged update / root grant), keyboard layout, Wi-Fi, Bluetooth, volume,
brightness, power profile, battery + power menu, tray, notifications, and the
quick panel (󰒓) — plus VeloGuard's keys and the active theme's colours.

| Desktop | Bar | Quick panel | Menus | Notifications | Config (per account) |
|---|---|---|---|---|---|
| VeloGuard Hyprland | Waybar | Quickshell | wofi | swaync | `~/.config/hypr`, `~/.config/waybar` |
| niri | Waybar (`defaults/waybar/niri.jsonc`) | Quickshell | wofi | swaync | `~/.config/niri/config.kdl` |
| COSMIC | Waybar (`defaults/waybar/cosmic.jsonc`) in place of COSMIC's top panel; the dock stays | Quickshell | wofi | COSMIC's (bell on the dock) | `~/.config/cosmic/…` |
| i3 | polybar (`defaults/polybar`) | Quickshell (X11) | rofi | dunst | `~/.config/i3/config`, `~/.config/polybar` |
| Xfce | the Xfce panel, VeloGuard buttons as Generic Monitor plugins | Quickshell (X11) | rofi | xfce4-notifyd | xfconf (`defaults/xfce`) |
| GNOME | GNOME's top bar + the VeloGuard Shell extension | GNOME's quick settings (+ VPN, Trusted, Bulgarian Mode) | zenity / the extension's menus | GNOME's | system dconf (`defaults/gnome`) |
| Clean Config | kept exactly as published | its own island panel, with VeloGuard's buttons fitted in (VPN, Trusted, Guard, AI agent, AI usage — `veloguard-clean-config-buttons`) | wofi | its own | the Clean Config repo |

What makes that possible:

| Helper | Role |
|---|---|
| `veloguard-dmenu` | One menu for every desktop: wofi (Wayland), rofi (X11), zenity (GNOME). Every VeloGuard menu goes through it. |
| `veloguard-session` | The session actions each desktop does its own way: log out, lock, screens off, next keyboard layout, screenshot, night light, do not disturb, notifications, clipboard history, show/hide the bar, wallpaper. |
| `veloguard-bar` | The bar's status buttons for polybar and Xfce's Generic Monitor (and Clean Config's panel): the guard, AI usage, Bluetooth, network, power profile, brightness, the bell. Escapes what it shows (the guard's tooltip carries the Wi-Fi's name). |
| `veloguard-desktop-autostart` | Starts the VeloGuard session on niri, COSMIC, i3, Xfce and GNOME. |
| `veloguard-desktop-setup` | Puts a desktop's VeloGuard configs into an account (the installer runs it; files already there are kept). |
| `veloguard-polybar` | polybar on i3, with this machine's battery / Wi-Fi filled in. |
| `veloguard-wifi-menu`, `veloguard-bt-menu` | The bar's network and Bluetooth buttons (below). |
| `veloguard-sound` | Where the sound plays: `watch` (the service), `list`, `use NAME`, `next`, `show` (below). |
| `veloguard-osd` | The volume, microphone and brightness keys. |

Changing your mind later: `sudo /opt/veloguard/bin/veloguard-target desktop <desktop> <you>` installs
another desktop with its VeloGuard rice; pick it at the login screen.

### Wi-Fi and Bluetooth: lists that keep themselves up to date

The bar's two buttons (and the arrows on the quick panel's two tiles) open a list in
the quick panel's window. It opens with everything the computer already knows and
follows every change while it's open: signal, new and vanished networks, devices that
connect, batteries. Rows stay where they are while the pointer is on them.

- **Wi-Fi**: a click connects; the password is asked for in the row, and a wrong one is
  said there. Right-click a saved network to forget it. The radio is asked to listen
  again every 4 seconds; a round takes it a few seconds, and a network that's gone
  leaves the list after two of them.
- **Bluetooth**: your devices, and under them what's nearby. It searches only while the
  list is open. A click pairs and connects; codes to compare, show or type appear in
  the row. Right-click one of your devices to disconnect or forget it.
- **Keyboard**: arrows, Enter, Right (more), Backspace (to the panel), Escape.
- Files: `quickshell/veloguard/{WifiMenu,BluetoothMenu,MenuPage,MenuRow}.qml`. They read
  NetworkManager and BlueZ directly; `veloguard-tv-wifi` connects and
  `veloguard-bt-menu pair|connect` pairs. Without the panel the two buttons show a
  plain list. GNOME and Clean Config use their own.

### Sound: the device connected last plays

Plug in a TV, connect earbuds: the sound moves there by itself, playing streams
included, and a card at the screen's lower edge says so, with a tile for every
output (the computer's own speakers as a laptop or a PC, Bluetooth and USB speakers as
a speaker). When the device goes, the sound returns to where it was before. Turning the
volume, muting, the microphone's key and the brightness keys show the same card for a
moment, only the level.

- **Change it by hand**: a tile on the card, the bar's volume button (opens the card),
  the quick panel (tiles under the volume), or `Super+Shift+O`; pressed again, the
  next output. In a terminal: `veloguard-sound list`, `veloguard-sound use buds`.
- **What counts as new**: anything that is plugged in, connected or switched on after
  login. Not: a monitor that only slept, what comes back with the computer's own sleep,
  and S/PDIF sockets. The headphone socket of a game controller or a microphone is a
  tile like any other, but it only plays when you pick it.
- `veloguard-sound watch` (user service `veloguard-sound`, started with the sound
  server) does it on every desktop and writes `$XDG_RUNTIME_DIR/veloguard/sound.json`,
  which the pop-ups read. The card is `quickshell/veloguard/SoundPopup.qml`. On GNOME
  it's a banner with the outputs as buttons. GNOME and COSMIC keep their own volume
  pop-up. VeloGuard TV shows a note over the film and has its Sound page.
- Don't want it: `systemctl --user mask --now veloguard-sound` (the volume part of the
  card stays).

Known gap: **night light on COSMIC**. The button is there, but COSMIC 1.11's
compositor doesn't let apps tint the screen (no wlr-gamma-control), so it says
so instead of turning on. Everywhere else it works: hyprsunset (Hyprland),
wlsunset (niri), GNOME's own, gammastep (i3, Xfce).

## The login screen

One design on every disc, drawn twice because the login managers differ: `login/sddm/`
(QML, for Hyprland, niri, i3, Xfce) and `login/gnome/` (an extension of GDM's greeter).
The shield is the clock's colon. Its network lights up a node for each character of the
password, its seam flashes ember when the password is wrong, and opens when it's right.
After a minute without a key or the mouse everything dims.

- **SDDM**: `/etc/sddm.conf.d/05-veloguard-theme.conf` picks the theme; a later file there
  picks another.
- **GDM**: `99_veloguard.gschema.override` switches the extension on for the greeter's
  session only. GDM still does the logging in: the extension places and styles GDM's own
  pieces, and if one of them is missing (a new GNOME) it takes every change back and the
  stock greeter stays, so nobody is locked out.

## Theming

A theme is a directory of color files under `/usr/share/veloguard/themes/`. The
active theme is the symlink `~/.config/veloguard/current`; every desktop config
sources its colors *through* that symlink, so switching is a relink + reload.
Configs that can't read Waybar's CSS (rofi, polybar, dunst, i3, niri) include
colour files that `veloguard-theme` writes into `~/.config/veloguard/generated`
from the theme's `waybar.css` palette:

```bash
veloguard-theme list          # frost, veloguard, tokyo-night, catppuccin
veloguard-theme set tokyo-night
veloguard-theme menu          # pick with wofi (Super+Shift+Ctrl+Space)
```

## Not vendored

Omarchy's installer, its `omarchy-*` helper scripts, `omarchy-menu`/walker,
web-app launchers, and branding assets are **not** included — VeloGuardOS ships
its own guard-integrated equivalents from official-repo tools only.
