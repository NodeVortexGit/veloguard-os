# VeloGuardOS — open items (handoff)

Everything known about this tree that isn't done, written so another person or
agent can pick any item up cold. State as of 2026-12-06: `main` at `d588d14`,
the merge of PR #22 (the new default wallpaper, the installer icon fitted to
it), on top of PR #21 (`iso/test/`, these docs), PR #20 (`e130c04`: both ISOs
rebuilt and boot-tested, `VELOGUARD_TTS=cmd`, ARM step 1, the i3 card fix) and
PR #19 (`8186b06`). Each item: where it lives, the symptom, what's already
ruled out, and the next step. Leads nobody has chased yet are collected in §9.

Contents: [Release 0.1.1](#1-release-011--only-the-signature-is-left) ·
[Hey Guard on i3 / Xfce](#2-hey-guard-card-on-i3-and-xfce--verified-2026-12-05) ·
[Honeypot on the VM ISO](#3-honeypot-fails-on-the-nov-29-vm-iso--fixed-iso-is-stale) ·
[ISOs](#4-isos--both-rebuilt-and-boot-tested-2026-12-05) · [ARM port](#5-arm-aarch64-port) ·
[Test suite](#6-the-test-suite--green-as-root-and-as-a-normal-user-2026-12-07) ·
[Smaller things](#7-smaller-things-worth-knowing) · [Testing notes](#8-how-things-were-tested-and-how-to-test-again) ·
[Leads not chased](#9-leads-not-chased)

---

## 1. Release 0.1.1 — only the signature is left

`main` holds the fixes, but no machine gets them: the signed `manifest.json`
names no `veloguard.commit`, so `veloguard update check` says *"the signed
manifest names no release commit yet"* (`NotOffered` in
`veloguard/guardd/updater.py`, `fetch_release`). The prepared manifest names
**`d588d14`** — the owner's choice on 2026-12-06: `e130c04` (PR #20) plus the
new wallpaper, the only difference an installed machine sees (not `8186b06`:
machines installed from the 2026-12-05 ISOs would refuse it, §4). Signing needs
the private release key, made on the owner's laptop (their only machine) on
2026-11-29, passphrase-protected (`9ea0829`); a search by its usual file name
found only the public key — find it by content, or replace it if it's gone (the
release doc's *Finding the key*). Why, the exact
commands, the checklist and a dry run from every known install point are in
[`docs/release/0.1.1.md`](release/0.1.1.md). Not done on purpose: the
manifest in the repo isn't changed and nothing is signed — an unsigned
`manifest.json` on `main` would make every machine's update check fail closed
(*signature INVALID*) until the `.sig` lands.

## 2. Hey Guard card on i3 and Xfce — verified (2026-12-05)

Run on a real X server for the first time (Xvfb in an x86_64 Arch chroot, the
rice's own startup: i3 with `desktop/defaults/i3/config` →
`veloguard-desktop-autostart`; Xfce with the panel layout
`veloguard-desktop-setup` gives a new user). **Both work now**: the card hangs
flush under the bar at its left start (i3: window at y=35 against polybar's
35 px strut; Xfce: y=30 against the panel's 30 px), slides out and back in
intact (filmed slowed on i3), and leaves nothing on screen when it's in.
The run found four bugs, fixed in `7bcac5c`:

- `desktop/bin/veloguard-session-start` ran everything through `systemd-cat`;
  without a reachable journal (container, chroot, journald restarting) it
  never started the bar or the shell. Now: the journal only when its socket is
  there.
- picom (`desktop/defaults/picom/picom.conf`) dimmed the never-focused card
  (`inactive-opacity` 0.80 → ~0.74 effective) and faded it in as it mapped (the
  slide's first ~200 ms). Now an opacity rule and `fade-exclude` for it.
- After a shell reload (every update that touches the QML) Quickshell's
  "Config reloaded" toast — an X11 panel reserving ~72 px — was up exactly when
  the card measured the bar: the first card hung at y=107. `shell.qml`
  suppresses the success toast; the card re-measures the bar 2 s and 8 s after
  start (on Xfce at login the work area was still full-screen when the shell
  first measured it — the re-measure is what put the card at y=30).
- i3 placement also follows i3's own window events (`I3IpcListener`, "new" /
  "floating"), not only two moves 40/80 ms after mapping.

Left as is (design, not a bug): on X11 there's no blur behind the card, so its
0.93 opacity (measured 0.94 on Xfce) lets ~7% of high-contrast text behind it
show as a faint ghost. If that bothers anyone: a fully opaque body when
`!v.shell.wayland`. The rig (Xvfb in an Arch root, the packages, how to stop
a session safely) is in [`iso/test/README.md`](../iso/test/README.md).

## 3. Honeypot fails on the Nov 29 VM ISO — fixed, ISO is stale

**Symptom** (`journalctl -b -u veloguard-honeypot` on
`veloguardos-vm-2026.11.29-x86_64.iso`):
`Failed to set up mount namespacing: /var/log/veloguard: No such file or
directory` → `status=226/NAMESPACE`, 4 restarts, then it runs once the first
audit write creates the directory (~4 min after boot).
**Cause:** the unit's `ReadWritePaths=/var/lib/veloguard /var/log/veloguard`
(`iso/airootfs/etc/systemd/system/veloguard-honeypot.service`) needs both to
exist; that ISO's `/etc/tmpfiles.d/veloguard.conf` had no `/var/log/veloguard`
line. **Fixed** by `ee46998` (2026-11-29 19:49 UTC); the VM ISO was built at
19:30. Installed systems keep `/var/log/veloguard` once created (the owner's
laptop is unaffected).
**Ruled out:** a port clash (decoys are 2222/2323/2121/8080, not 22),
`veloguard-honeypot-net` (always exits 0), its exec bit, the `ExecStart` path.
**Optional hardening, carefully:** `LogsDirectory=veloguard` (dropping
`/var/log/veloguard` from `ReadWritePaths=`) would make the unit create its log
directory itself. **Not `StateDirectory=veloguard`**: when an existing state
directory's owner/group doesn't match the service's, systemd re-owns it
*recursively* — root:root here — which would reset `/var/lib/veloguard/incidents`
(root:wheel 0750, `iso/airootfs/etc/tmpfiles.d/veloguard.conf`) and lock wheel
users out of the incidents. The tmpfiles line (`ee46998`) already fixes the
actual failure, so this is optional.

## 4. ISOs — both rebuilt and boot-tested (2026-12-05)

**Regular ISO rebuilt** from `9cf93b6` (`veloguardos-2026.12.05-x86_64.iso`,
2.8 GB; built in the scratch Arch chroot — not published anywhere: rebuild with
`bash iso/build.sh` or CI) and boot-tested in QEMU: honeypot active with 0
restarts and no NAMESPACE errors (§3 fixed for real), `/var/log/veloguard`
made at boot, firewall active, `veloguard-agent-refresh.service` enabled and
ran at login (empty agent list: none connected on a live disc), swaync 0
restarts, no failed user units, **no Quickshell/Qt mismatch warning any
more**, the Hey Guard card flush under Waybar. The only failed unit is the
usual live-disc `systemd-loop@…sr0`. One thing seen: archiso's `releng`
profile enables `systemd-time-wait-sync.service` (not our repo), and installed
systems inherit it (`calamares-target-cleanup.sh` doesn't drop it) — where NTP
is blocked, timers (clamav-freshclam-once, man-db, shadow,
archlinux-keyring-wkd-sync) wait forever and `systemctl is-system-running`
stays "starting". Services run; decide whether to keep it.

**VM flavour rebuilt** from `cc9cb79` (`veloguardos-vm-2026.12.05-x86_64.iso`,
2.3 GB, same place) and boot-tested to the GNOME live session: honeypot active,
0 restarts, no NAMESPACE errors; the VeloGuard extension loads with no errors
and answers on D-Bus (the GNOME 51 fix holds on a fresh disc); the card hangs
from the top bar under the shield; agent refresh enabled and ran. Seen and
harmless here: `xdg-desktop-portal(-gnome)` time out once under emulation
("Failed to open service channel Wayland connection … Timeout was reached")
and come up on systemd's retry.

**Build release ISOs from `main`, at or after the release commit.** An install
records the commit its disc was built from, and the updater deploys only a
release that descends from it. Both 2026-12-05 discs came from branch commits
(`9cf93b6`, `cc9cb79`) that weren't in `main` yet: had 0.1.1 been signed on
`8186b06`, every machine installed from them would have refused it (*not a
descendant of the installed …*). The release commit (`d588d14`) contains both,
and the dry run in `docs/release/0.1.1.md` shows installs from them accept it. The
two ISO files exist only in the scratch container that built them — publish
nothing from them; rebuild from `main`.

The notes below are about the Nov 29 discs:


`veloguardos-2026.11.29-x86_64.iso` and `veloguardos-vm-2026.11.29-x86_64.iso`
predate `ee46998` and everything since (Hey Guard on the bar, 0.1.1). Seen on
them besides #3: the swaync restart loop (fixed `47bf16b`), Quickshell warning
*"built against Qt 6.12.0 but the system has updated to Qt 6.12.1"* (rebuild
the `quickshell` package, or pin Qt, before the next ISO), and
`protonvpn` daemon failing at boot on the VM ISO (not investigated). Rebuild
both from `main` (`iso/build.sh`, `FLAVOUR=regular|vm|all`) and boot-test.

## 5. ARM (aarch64) port

**Status: the kernel channel is per-architecture (done, below); the build
is not started.** The VeloGuard kernel channel itself is retired since
2026-12-06 (`kernel/README.md`): the Pi runs Arch Linux ARM's own kernel, and the
kernel items below only matter if the channel returns. Land it as small PRs, each leaving `main` building.

**First target (changed 2026-12-05): a headless Raspberry Pi 5 (8 GB) server**
— the owner's: the guard's agent (Hermes, cloud brain), Home Assistant in
Docker, the voice stack. **No desktop**: no compositor, Waydroid, rices, bars or
the Hey Guard card — all of that is dead weight there. So the first ARM slices
are the *server path*, in this order:

1. guardd (`veloguard/guardd/`, pure Python), its policy and polkit rules, the
   firewall and honeypot units;
2. the Rust helpers (`rust/`: `veloguard-check`, `-integrity`, `-mcp-rs`, `ask`)
   built for `aarch64-unknown-linux-gnu`;
3. the integrity baseline (`veloguard integrity update` on first boot);
4. agent plugin connect (`desktop/bin/veloguard-agent-connect`) and the agent
   sandbox (bwrap);
5. the voice daemon (sherpa-onnx, faster-whisper and Piper all ship aarch64
   wheels — `veloguard/provision/install-voice.sh` still to check on the Pi).

The Pi 5 boots through its own firmware (no UEFI by default): an SD/NVMe image
with Arch Linux ARM's Raspberry Pi kernel, not the generic UEFI ISO. A
server-only install path (no `iso/packages.extra` desktop list, no Calamares)
is the shape — probably `iso/install-tree.sh` with a "server" flavour over an
Arch Linux ARM rootfs. The generic **UEFI aarch64 ISO** (Apple Silicon VMs,
Ampere, Snapdragon X; testable in `qemu-system-aarch64 -M virt` with AAVMF)
comes after.

Two things the Pi will hit (reported by the owner's agent from its own box):
- **The micro-VM tier may not exist there.** Firecracker is built for aarch64
  (Arch Linux ARM ships it), but whether it runs on the Pi 5 — its KVM, its
  GIC-400 interrupt controller — has to be tried on the device. Either way a
  machine should *say* which sandbox tiers it lacks (`system_state` now lists
  them: `sandbox.microvm`), not fail at call time.
- **The agent runs in bwrap with only its launcher bound** (plugin manifests,
  e.g. `desktop/agents/plugins/hermes.json` `home.ro: ["~/.local/bin/hermes"]`):
  a launcher that is a wrapper exec'ing a *sibling* binary dies with exit 127
  inside the sandbox. Either launchers must be self-contained, or the sandbox
  should bind what a launcher script execs (or its resolved target, for a
  symlink) — decide before the Pi.

**Already there:** kernel config fragments validated on arm64 (README: 72
symbols), `veloguard/bin/veloguard-kernel-sync --arch arm64`, Firecracker image
fetch keyed on `uname -m` (`veloguard/provision/install-sandbox.sh`).

**Packages** (checked 2026-12-05 against Arch Linux ARM `core/extra/alarm/aur`
for aarch64): of the 48 in `iso/packages.extra` only **`openai-codex`** is
missing. Present: hyprland, quickshell, niri, cosmic-session, gnome-shell,
firecracker, grub, efibootmgr, kernel `linux-aarch64`. Missing: `archiso` (use
the upstream git or Arch's `any` package), `calamares` (+ `ckbcomp`; built
from AUR into `iso/pkgs/` — needs an aarch64 build), our
`iso/pkgs-src/hyprland-multicursor` and `iso/pkgs-src/albert` (`arch=(x86_64)`
in both PKGBUILDs). VM flavour (`iso/flavours/vm/packages.add`):
`virtualbox-guest-utils`, `hyperv` (x86 hypervisors: drop on ARM),
`open-vm-tools` (VMware Fusion on Apple Silicon needs it: build from source),
`ollama` (upstream ships arm64 binaries).

**x86-only spots to change** (one PR each is fine):
- `iso/build.sh`: `packages.x86_64` throughout (≈ lines 73–89), syslinux
  splash/configs (BIOS only — drop on ARM), releng base profile.
- Paths with `x86_64` baked in: `iso/airootfs/etc/calamares/modules/unpackfs.conf`
  (`arch/x86_64/airootfs.sfs`), `veloguard/bin/veloguard-install-gui` (same),
  `veloguard/provision/calamares-stage-kernel.sh` (`arch/boot/x86_64/vmlinuz-linux`;
  the ARM kernel is `/boot/Image`).
- Bootloader: GRUB `arm64-efi` (no BIOS); the Calamares bootloader module.
- Kernel: `kernel/PKGBUILD` (`arch=(x86_64)`, `make x86_64_defconfig`),
  `kernel/build-recipe.sh` (package names `-x86_64.pkg.tar.zst`),
  `veloguard/guardd/updater.py` (≈ line 1029, `x86_64_defconfig` in the
  build-from-source path), `.github/workflows/build-kernel.yml` (x86 runner).
- ~~The kernel channel must become per-arch before any ARM machine updates~~
  **done**: `updater.kernel_block()` picks this machine's block from
  `"kernel": {"x86_64": {…}, "aarch64": {…}}` (a single old-style block reads
  as x86_64), `check`/`stage_kernel`/`apply_kernel` use it, and a package whose
  file name names another architecture is refused (`_kernel_artifacts`).
  Tests: `tests/test_upkeep.py::KernelForThisArchOnly`; format in
  `veloguard/keys/SIGNING.md`. Still x86-only: the build-from-source path's
  `x86_64_defconfig` (`apply_kernel`).
- Firmware/microcode: `veloguard/provision/install-firmware-codecs.sh`
  (`intel-ucode amd-ucode`), `calamares-target-cleanup.sh` (removes x86 bits —
  harmless on ARM but check the list).
- CI: `.github/workflows/build-iso.yml` runs on `ubuntu-latest`; add a job on
  `ubuntu-24.04-arm` in an Arch Linux ARM container (bootstrap from
  `ArchLinuxARM-aarch64-latest.tar.gz`, verify its `.sig` with the Arch Linux
  ARM build key).

**Toolchain notes (from this container, Ubuntu 24.04):**
`apt-get install qemu-system-arm qemu-efi-aarch64 qemu-user-static` (run
`apt-get update` first: the index was stale); `mount -t binfmt_misc binfmt_misc
/proc/sys/fs/binfmt_misc` works, register
`/usr/lib/binfmt.d/qemu-aarch64.conf`; Arch Linux ARM mirrors answer over
**http** (`http://mirror.archlinuxarm.org/aarch64/…`, 302 to a geo mirror);
`https://os.archlinuxarm.org` fails TLS with a certificate name mismatch
(their certificate, not the proxy) — use http and rely on pacman/GPG
signatures, never disable TLS checks. Cross-building from an x86_64 Arch
chroot with binfmt is the fast path: scriptlets run emulated, `mksquashfs` and
`grub-mkstandalone -O arm64-efi -d <root>/usr/lib/grub/arm64-efi` run native.

## 6. The test suite — green as root and as a normal user (2026-12-07)

`cd veloguard && python3 -m unittest discover -s tests`: 252 tests pass as
root (a container, CI) and as a normal user (the owner's agent on the laptop),
and `cd rust && cargo test --release` passes 39. What used to fail, and why —
every one the tests reading the machine they ran on, none the code:

- **As root** (a container): `IncidentHandOff.test_the_watch_announces_when_it_runs`,
  `AgentPlugins.test_no_bwrap_means_no_brain`, `ElevateWrapper.test_reason_timeout_and_report_reach_the_helper`
  — the code takes its (correct) root branch: ask loginctl who's signed in, hand
  the brain to that user, or just exec the command. The tests now say they run
  as a person (`geteuid` → 1000, a stub `id -u`).
- **As a normal user on the owner's laptop:**
  - `VpnHelperApps.test_no_app_and_no_profile_is_code_2` — the real
    `/usr/bin/protonvpn` counted as an installed app, and the test ran it. The
    VPN tests now see `/usr/bin` without the VPN apps (`sysbin_without_vpn_apps`).
  - `VpnHelperApps.test_stranded_long_name_is_renamed_once` — the one-time
    rename runs only as root (as the helper does, via pkexec). It is told it is.
  - `DispatchEndToEnd.test_failures_are_audited_not_raised` — it expected
    `sandbox_run` to fail; the laptop has bwrap (and Firecracker), so `id` ran.
    It now removes every isolation tier first.
  - `OwnerPrompt.test_sync_reaches_installed_agents_only…` — `/usr/bin/codex`
    (VeloGuard installs it) made Codex a third installed agent. Only the test's
    own home counts now.
- **Everywhere:** `test_block_ip_validation_audit.py` was pytest-style and
  imported `veloguard.guardd`, so unittest couldn't load it — an error in every
  run, and its 28 block-IP security cases (loopback, private and mapped ranges,
  malformed input) never ran. It's a `TestCase` now; they all pass.

Rule for new tests: never depend on what the host has — stub the tools (or
hide them), pin `geteuid`/`id -u`, keep `HOME` and state in a temp dir. Note
`discover -s tests -t .` fails on Python 3.13 (*Start directory is not
importable*: `tests/` has no `__init__.py`); use `-s tests` alone.

Ruff: ~62 findings predate this work in
`guardd/{watch,voice,ai_adapter,osstate,updater,__main__}.py` (mostly
`PLW1510`); code added since is clean.

## 7. Smaller things worth knowing

- **Kernel URLs named `releases/latest/download/…`** — fixed 2026-12-06. The
  sha256 pins the content, but *latest* moves with every release published (the
  next kernel, an ISO from a `v*` tag — `build-iso.yml` publishes one), and the
  pinned URL then 404s. `kernel/build-recipe.sh` wrote that URL into every
  kernel block (`RELEASE_BASE`); it now writes the Release tag
  (`releases/download/kernel-<BASE>/…`), and `kernel/AGENT.md` says to publish
  to that tag. 0.1.1's manifest names `kernel-v7.0` (staging the 7.0 package
  from it proven through `updater.stage_kernel`). The manifest live before 0.1.1
  still says *latest* — no `v*` tag until 0.1.1 is signed. (Later that day the
  kernel channel was retired altogether — §9.)
- **Agent plugin refresh** (`desktop/bin/veloguard-agent-connect --refresh`,
  `veloguard-agent-refresh.service`): a machine connected before the list
  existed is detected by each agent's plugin footprint; an agent whose CLI
  can't answer within `VELOGUARD_CONNECT_TIMEOUT` (60 s) on that first look is
  *not* listed — conservative on purpose (never install into an agent that
  wasn't connected); `veloguard-agent connect <agent>` adds it.
- **`veloguard-session de`** prints `other` when `XDG_CURRENT_DESKTOP` isn't
  in the environment (e.g. under `sudo -u`); real session processes have it.
- **GNOME**: the extension supports shell 47–52 (`metadata.json`); GNOME 51
  dropped `affectsInputRegion` (see `addCardChrome()` in `extension.js`).
  Changing the extension needs a logout; on the live VM ISO, GDM autologins
  again only after `loginctl terminate-user veloguard` + `systemctl restart gdm`.
- **Voice — any local TTS**: `VELOGUARD_TTS=cmd` + `VELOGUARD_TTS_CMD`
  (`{text}`, `{wav}`, or stdin; never a shell; `guardd/voice.py`
  `tts_command`/`_speak_cmd`). It replaces stand-in binaries such as a fake
  `~/.local/bin/indextts2` that execs another TTS — delete those once it's
  deployed. Configure it with `systemctl --user edit veloguard-voice`
  (`veloguard/README.md`).
- **Unmerged configs**: `veloguard update status` and the agent's
  `system_state` list `.vgnew` files until merged or deleted
  (`updater.pending_merges()`).
- **Default wallpaper** (`iso/airootfs/usr/share/backgrounds/veloguard/default.png`,
  changed 2026-12-06): the owner's new picture, 1672×941. The old one was
  2752×1536, so this one is soft when scaled up on 1440p and 4K screens. A
  higher-resolution export of the same picture drops in as is: same file name;
  `iso/build.sh` generates the boot splash, the GDM logo and the installer art
  from it, and the installer icon's crop is proportional. Installed systems
  get it with 0.1.1 (`d588d14`); discs built from `main` have it at once.
- **`veloguard/VERSION` says `0.1.0` in the 0.1.1 commit** (`d588d14`): nobody
  bumped it. Only `veloguard update check` reads it (`updater.local_veloguard_version()`),
  and only on a machine with no recorded commit (*0.1.0 (as installed)*) —
  harmless. Bump it in the commit the next release names, before signing.

## 8. How things were tested (and how to test again)

**ISOs in QEMU: [`iso/test/`](../iso/test/README.md).** The harness every ISO
check above used, out of the scratch directory it lived in: `boot.sh` (q35,
4 vCPUs, 6 GiB, the disc's own boot loader — systemd-boot under OVMF —,
virtio-vga 1280×800, usb-tablet, the QEMU guest agent on virtio-serial,
QMP/HMP/serial on sockets; TCG with `-cpu Nehalem` when there's no KVM),
`qga.py` (commands in the guest, as root), `shot.py`, `click.py`, `key.py`.
Its README has the timings under emulation (the agent ~200 s after power-on,
GNOME ~7 min more), how to reach the live user's session (`hyprctl`,
`gnome-extensions`), the checks the 2026-12-05 discs passed, building an ISO in
a non-Arch container (an Arch bootstrap root, the proxy's CA) and the Xvfb rig
for the X11 rices. The repo copy was run once more on 2026-12-05 (after PR #20)
against the VM disc: systemd-boot menu screenshot, agent after 168 s, build
stamp `cc9cb79`, honeypot active with 0 restarts, only the `sr0` unit failed,
`is-system-running` *starting* (time-wait-sync), clean power-off through the
agent.

**Things that look like bugs and aren't** (each cost time once):
- Under TCG the compositor runs a second or more behind the app: a card that
  "never appeared" did, late. Check timestamps (or film a 10× slower debug copy
  of `VoicePopup.qml`) before suspecting the QML.
- `pgrep -x qemu-system-x86_64` never matches (process names stop at 15
  characters): `pgrep qemu-system`. `pkill -f <pattern>` kills the shell
  running it.
- Restarting GDM a second time lands on the greeter, not the autologin:
  `loginctl terminate-user veloguard` first.
- Without a reachable journal (chroot, container) `systemd-cat` fails — the
  session start used to die on it (fixed, §2).

**Driving the voice UI** without a microphone: `veloguard-voice demo` (a
stand-in daemon: `listen` acts out a question, `enroll` an enrollment).

**Unit tests:** `cd veloguard && python3 -m unittest discover -s tests`
(252, all pass as root and as a normal user — §6) and `cd rust && cargo test
--release` (39). `ruff check`: the findings that predate 2026-12-05 are counted
in §6; code added since is clean.

## 9. Leads not chased

Seen, written down, never run to ground — roughly in order of how much they
matter:

- **The voice stack has never run on real audio.** Wake word, speech-to-text
  and TTS (`VELOGUARD_TTS=cmd` included) are covered by unit tests and
  `veloguard-voice demo` only; no container here had a microphone or a speaker.
  The first real run is the owner's laptop once 0.1.1 lands (Kokoro through
  `VELOGUARD_TTS=cmd`; then delete the stand-in binary — §7).
- **`systemd-time-wait-sync` on installs** (§4): keep it or drop it — undecided.
- **The micro-VM tier on the Pi 5, and bwrap launchers that exec a sibling**
  (§5): both need the device.
- **`protonvpn` failing at boot** on the Nov 29 VM disc: never investigated. Not
  seen on the 2026-12-05 VM disc (its only failed unit was the `sr0` loop unit)
  — check again on the next disc before calling it gone.
- **Quickshell vs Qt** (§4): the Nov 29 discs warned *built against Qt 6.12.0
  but the system has updated to Qt 6.12.1*; the 2026-12-05 builds didn't. It
  returns whenever Arch moves Qt before Quickshell is rebuilt — look for it in
  the user journal after every ISO build and every `pacman -Syu`.
- **`iso/test/boot.sh` with KVM** (`-accel kvm -cpu host`) has never run: every
  boot here was TCG. `-cpu Nehalem` under TCG is inherited from the first
  harness (2026-11-21); `-cpu max` was never compared.
- **The kernel channel is retired** (2026-12-06, the owner's call): Arch's
  `linux` is the kernel — our config was 92% Arch's stock one, hardening
  included (`kernel/README.md`). Until the kernel-less manifest is signed
  (`docs/release/0.1.1.md`, *Later the same day*), the live one still offers the
  end-of-life 7.0 — to a machine on Arch's long-term 6.18, for one, behind a
  restart it has to confirm. Kernel CI now runs by hand only. If the channel
  returns: boot-test every package before signing it (an installed disk image,
  `iso/test/boot.sh` with `DISK=`) — that gate was never built.
- **The installer's desktop previews**
  (`iso/airootfs/etc/calamares/branding/veloguardos/previews/*.jpg`, seven
  screenshots) still show the old wallpaper — retake them (their README says
  how).
- Design calls left open: the X11 card's faint ghost (§2), the honeypot's
  `LogsDirectory=` (§3).
