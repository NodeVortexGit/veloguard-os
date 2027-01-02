# VeloGuardOS — open items (handoff)

What isn't done, what nobody has checked yet, and what looks like a bug and
isn't, so another person or agent can pick any item up cold. State as of
2026-12-31 on branch `ccr-245d0687-nfe0l7`: everything since 0.1.1
(`git log origin/main..`), not merged, not released. How things work is in the
READMEs; how to test them in [`iso/test/README.md`](../iso/test/README.md).
The previous edition (the 0.1.1 cycle, 2026-12-06) is in git history.

Contents: [The next release](#1-the-next-release--on-hold) ·
[Waiting for the owner](#2-waiting-for-the-owner) ·
[Known gaps](#3-known-gaps) ·
[Never checked](#4-never-checked) ·
[Decided](#5-decided-so-nobody-asks-again) ·
[Looks like a bug and isn't](#6-looks-like-a-bug-and-isnt)

---

## 1. The next release — on hold

On hold since 2026-12-30: the owner is making a phone connection app that is to
ship with it. Until they say so: no tag, no merge, no release. Then, in order:

1. The owner's additions go into [`owner/`](../owner/README.md) (§2).
2. `veloguard/VERSION` still says `0.1.0`: bump it in the release commit.
3. If any Rust changed since the last build: `rust/build-static.sh`, commit
   `rust/prebuilt`. The tests refuse a stale archive.
4. Merge into `main`. Only commits that descend from the installed one are ever
   deployed, so never squash or rebase what a disc was built from.
5. Actions → *Build VeloGuardOS ISO* → `all` builds the seven discs (regular,
   vm, gaming, theater for x86_64; regular, vm, theater for aarch64) and the
   Raspberry Pi's card image in about 20 minutes. Boot each one.
6. Tag `vX.Y.Z`: CI builds them once more and attaches them to the Release (over
   1.9 GB in parts: `cat` puts them back together, `SHA256SUMS` covers the
   parts and the whole). GitHub adds the source as `.zip` and `.tar.gz` itself.
7. The owner signs a `manifest.json` that names the release commit; the steps
   are in [`docs/release/0.1.1.md`](release/0.1.1.md). The key and its
   passphrase never go near an agent. Until the signature is on `main`, no
   installed machine is offered the release.

For the release notes: a machine on 0.1.1 takes this update with its old Python
updater, whose last lines may read oddly (it reports on files the Rust programs
replaced); afterwards it runs the new one. `/opt/veloguard/.venv` can then be
deleted by hand, voice engines set up before need
`sudo /opt/veloguard/provision/install-voice.sh` once more, and a micro-VM image
made before keeps its old init until `sudo
/opt/veloguard/provision/install-sandbox.sh --firecracker` is run again.

## 2. Waiting for the owner

- **Additions of their own**: the mechanism is there and tested, `owner/` holds
  only its README. Their sound switcher is only needed if it does more than
  `veloguard-sound` (`desktop/README.md`, "Sound").
- **The phone app**: the same way in.
- **The signature** (§1, step 7).

## 3. Known gaps

- **Calamares can't start** ("Install VeloGuardOS (advanced)": own partitions,
  dual boot, LVM). The package in `iso/pkgs` (3.4.2-2) links a library Arch no
  longer has. The recipe for 3.4.3 is in `iso/pkgs-src/calamares`; it needs
  `sudo iso/pkgs-src/rebuild.sh calamares` on Arch and a commit of `iso/pkgs`.
  Until then the launcher says so and points to the fast installer. No aarch64
  build either.
- **The login screen of GNOME**: tried with one monitor and one keyboard layout
  (SDDM's with two of each). A GNOME chosen in the installer of a non-GNOME disc
  gets the extension with an update, but keeps its own schema override.
- **The micro-VM sandbox needs KVM.** Its init (`vg-init`) has run in an emulated
  boot of Firecracker's own guest kernel and image, never in Firecracker itself.
  Whether that runs on a Raspberry Pi 5 has to be tried on one. `system_state`
  says which sandboxes a machine has.
- **The default wallpaper on X11 desktops**: no blur behind the "Hey Guard"
  card there, so about 7 % of what's behind it shows through.
- **The old installer pictures**
  (`iso/airootfs/etc/calamares/branding/veloguardos/previews/*.jpg`) still show
  the previous wallpaper.

## 4. Never checked

No container here has the hardware, so these have run only in emulation or not
at all. The first real run is the check.

- **The card image on a real Raspberry Pi 5** (or 4): its first start, second
  start, SSH, firewall and joining the main computer's fleet ran in QEMU's
  generic ARM machine, and it starts on QEMU's Raspberry Pi 3. Not the Pi 5's
  own Ethernet, USB, NVMe and Wi-Fi. No agent, sandbox or voice has been
  downloaded on it, and Home Assistant's service ran with a stand-in image.
- A microphone: the wake phrase was measured on synthetic speech and
  recordings; questions and answers ran from recordings.
- The Brother DCP-T530DW itself: the driver's filter ran on test pages, the
  setup against stand-ins for CUPS.
- Steam's gamepad UI under gamescope on a real graphics card; NVIDIA's driver
  from the disc.
- HDMI-CEC and infrared remotes, YouTube's TV site in the TV browser.
- Sound moving to a real TV over HDMI/DisplayPort and to real Bluetooth earbuds:
  the rule ran with USB sound cards plugged into an emulated computer, and with
  pretend cards that behave like a laptop's HDMI and headphone sockets, a graphics
  card's HDMI and Bluetooth earbuds.
- Pairing real Bluetooth devices from the Bluetooth list: it ran against BlueZ with a
  pretend radio on each side (comparing a code) and against a stand-in (typing and
  showing codes, refusals).
- The Wi-Fi list with a real card: it ran against NetworkManager with pretend routers,
  whose radio listens far more slowly than a real one.
- Proton VPN's app and the VPN lock's two-minute path; a real access point with
  NetworkManager's own policies.
- `iso/test/boot.sh` with KVM: every boot here was emulated.

## 5. Decided, so nobody asks again

- **Arch's own kernel.** The VeloGuard kernel channel is retired
  ([`kernel/README.md`](../kernel/README.md)); the live manifest offers none.
- **`systemd-time-wait-sync` stays off installed systems** (archiso's profile
  turns it on): without a reachable time server it held back every timer that
  wants the right time. It still runs on the live discs.
- **Proton is the only VPN provider**, Tor Browser is in, Spotify is out.
- **No gaps and no rounded windows** in the default Hyprland desktop.
- **"hey guard" is the wake phrase the system ships with**; any other is each
  machine's own setting.
- **What stays outside Rust**: build and test scripts, and two Python files a
  running system needs in Python: Hermes's plugin (Hermes loads Python) and two
  tiny stand-ins (`provision/sysdeploy.py`, `guard_hook.py`) through which
  machines on an older release reach the Rust programs.

## 6. Looks like a bug and isn't

Under emulation (no KVM), each of these cost time once:

- The compositor runs a second or more behind the programs. A card that "never
  appeared" did, late.
- `Proton VPN Daemon` and `xdg-desktop-portal` time out once at start and come
  up on systemd's retry.
- `systemd-nsresourced` ("Namespace Resource Manager") needs over a minute there
  and holds the early start up with it; on real hardware it's a moment.
- GNOME's shell gets 90 seconds to start (systemd's default). With other heavy
  work on the host it needs longer, and the live session ends at the login screen.
- A live disc stays at `systemctl is-system-running` = `starting` while it has
  no time server (`systemd-time-wait-sync`, above), and `systemd-analyze blame`
  hangs for as long: the journal has every unit's times.
- The one failed unit of a healthy live disc is `systemd-loop@…sr0`; without
  the internet `veloguard-speedtest-fetch` too, until it can fetch.
- An orange shield means a network nobody has called trusted, without the VPN.
- The GNOME login screen rests at a fifth of its brightness after a minute
  without input.
- Restarting GDM a second time lands on the login screen, not the automatic
  login: `loginctl terminate-user veloguard` first.
- `pgrep -x qemu-system-x86_64` never matches (names stop at 15 characters):
  `pgrep qemu-system`. `pkill -f PATTERN` also ends the shell that runs it.
- `veloguard-session de` prints `other` under `sudo -u`: `XDG_CURRENT_DESKTOP`
  isn't in that environment.
- Quickshell built against an older Qt than the disc's warns in the user
  journal: rebuild order at Arch, gone with their next Quickshell.
- Only a "Dummy Output" after someone ran `wpctl` while the sound server was
  starting: PipeWire 1.6.12 keeps the unfinished answer to a program that quits
  early and gives it to everyone (`remove_busy_resource` in `impl-device.c`, the
  same in its master), so a card that has just appeared has no profiles.
  `systemctl --user restart pipewire pipewire-pulse wireplumber` cures it.
  VeloGuard's own programs use `pactl`, which can't cause it.
