# VeloGuardOS — open items (handoff)

Everything known about this tree that isn't done, written so another person or
agent can pick any item up cold. State as of 2026-12-05, `main` at `8186b06`
("VeloGuard: integrity re-seal on deploy, expiring notifications, agent plugin
refresh, wake-word and model handling", PR #19). Each item: where it lives, the
symptom, what's already ruled out, and the next step.

Contents: [Release 0.1.1](#1-release-011--only-the-signature-is-left) ·
[Hey Guard on i3 / Xfce](#2-hey-guard-card-on-i3-and-xfce--not-run-yet) ·
[Honeypot on the VM ISO](#3-honeypot-fails-on-the-nov-29-vm-iso--fixed-iso-is-stale) ·
[Stale ISOs](#4-both-isos-are-stale) · [ARM port](#5-arm-aarch64-port) ·
[Tests that fail as root](#6-three-tests-fail-when-run-as-root-in-a-container) ·
[Smaller things](#7-smaller-things-worth-knowing) · [Testing notes](#8-how-things-were-tested-and-how-to-test-again)

---

## 1. Release 0.1.1 — only the signature is left

`main` holds the fixes, but no machine gets them: the signed `manifest.json`
names no `veloguard.commit`, so `veloguard update check` says *"the signed
manifest names no release commit yet"* (`NotOffered` in
`veloguard/guardd/updater.py`, `fetch_release`). The prepared manifest, the
exact commands and the checklist are in
[`docs/release/0.1.1.md`](release/0.1.1.md). Not done on purpose: the
manifest in the repo isn't changed and nothing is signed — an unsigned
`manifest.json` on `main` would make every machine's update check fail closed
(*signature INVALID*) until the `.sig` lands.

## 2. Hey Guard card on i3 and Xfce — not run yet

**What:** the voice card hangs from the bar and slides in/out of it
(`iso/airootfs/etc/xdg/quickshell/veloguard/VoicePopup.qml`). Verified in VMs
on **Hyprland** (Waybar top and bottom: bar click, IPC, enter/retract filmed in
slow motion) and **GNOME 51** (VM ISO; extension loads, card under the shield,
the mic button toggles it). **Not run on i3 or Xfce** — the X11 code paths:

- i3: the `LazyLoader` with `FloatingWindow` + `spot(m)` (placement via
  `I3.dispatch('… move absolute position X px Y px')`), and the i3 rules that
  float it — check the i3 config in `desktop/defaults/i3/`.
- Xfce: the X11 `PanelWindow` with `margins` = the panel's thickness.
- The bar's position comes from `veloguard-bar anchor`
  (`desktop/bin/veloguard-bar`: `anchor_i3()` reads polybar's dock gap from
  `i3-msg -t get_workspaces` rects vs `get_outputs`; `anchor_x11()` reads
  `_NET_WORKAREA` through ctypes/libX11). The math is unit-tested
  (`veloguard/tests/test_voice_bar.py`, class `Anchor`), not run on a real X
  server.

**Why not done:** the regular live ISO ships only Hyprland sessions
(`/usr/share/wayland-sessions/hyprland*.desktop`, no `/usr/share/xsessions`).
**Next step:** an installed system with i3/Xfce, or Xvfb in an Arch chroot:
`Xvfb :99` + `i3` + `polybar -c desktop/defaults/polybar/config.ini` (resp.
`xfce4-session` with `desktop/defaults/xfce/xfce4-panel.xml`), then
`qs -c veloguard`, `veloguard-voice demo`, `qs -c veloguard ipc call voice
setup` (stays out 45 s) and screenshots (`import -window root`). Expect: card
flush under the bar at its left start, under the shield and the 󰍬 button.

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
**Optional hardening:** `LogsDirectory=veloguard` and `StateDirectory=veloguard`
with `StateDirectoryMode=0711` (the tmpfiles mode — systemd would otherwise
re-chmod `/var/lib/veloguard` to 0755), dropping both from `ReadWritePaths=`,
so the unit never depends on tmpfiles again.

## 4. Both ISOs are stale

`veloguardos-2026.11.29-x86_64.iso` and `veloguardos-vm-2026.11.29-x86_64.iso`
predate `ee46998` and everything since (Hey Guard on the bar, 0.1.1). Seen on
them besides #3: the swaync restart loop (fixed `47bf16b`), Quickshell warning
*"built against Qt 6.12.0 but the system has updated to Qt 6.12.1"* (rebuild
the `quickshell` package, or pin Qt, before the next ISO), and
`protonvpn` daemon failing at boot on the VM ISO (not investigated). Rebuild
both from `main` (`iso/build.sh`, `FLAVOUR=regular|vm|all`) and boot-test.

## 5. ARM (aarch64) port

**Status: the kernel channel is per-architecture (done, below); the build
is not started.** Decided target: one generic **UEFI aarch64
ISO** per flavour (Apple Silicon VMs — UTM/Parallels/VMware Fusion — Ampere,
Snapdragon X; testable in `qemu-system-aarch64 -M virt` with AAVMF firmware);
Raspberry Pi images and Asahi are separate, later targets. Land it as small
PRs, each leaving `main` building.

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

## 6. Three tests fail when run as root in a container

Same failures before and after every change on 2026-12-05; all three are the
test environment (root, no logind), not the code under test:

- `tests.test_guard.IncidentHandOff.test_the_watch_announces_when_it_runs`:
  `ValueError: not enough values to unpack (expected 2, got 0)`. The test
  patches `subprocess.Popen` module-wide; as root, `incident.announce()` takes
  its `session_user()` branch (`guardd/agent_plugins.py`), whose
  `subprocess.run(["loginctl", …])` hits that mock (`communicate()` returns
  nothing). As a normal user the branch isn't taken and it passes.
  `session_user()` itself handles "nobody logged in" (returns None) — checked.
  Fix the test: patch `incident.os.geteuid` to 1000, or `session_user`.
- `tests.test_guard.AgentPlugins.test_no_bwrap_means_no_brain`: expects
  *"never run unsandboxed"*, gets *"Stub: nobody is signed in to a desktop
  session — an agent brain runs as that user, never as root"* — the session
  check runs before the bwrap check; the test assumes a desktop user.
- `tests.test_guard.ElevateWrapper.test_reason_timeout_and_report_reach_the_helper`:
  expects `/opt/veloguard/bin/veloguard-elevate-root` as argv[0], gets
  `uid=0(root)…` — as root the wrapper takes another path.

Also: `tests/test_block_ip_validation_audit.py` imports `veloguard` as a
package and has no unittest cases (it runs 0 tests under `python3 -m unittest`
from `veloguard/`; pytest-style). Ruff: ~62 findings predate this work in
`guardd/{watch,voice,ai_adapter,osstate,updater,__main__}.py` (mostly
`PLW1510`); code added since is clean.

## 7. Smaller things worth knowing

- **Kernel artifact URLs use `releases/latest/download/…`** (manifest
  `kernel.artifact`, under `IVELINYTBG1/veloguard-os`). The sha256 pins the
  content, but once a newer release is published *latest* no longer has the
  7.0 file and the pinned URL 404s. Use tag URLs
  (`releases/download/<tag>/…`) in the next kernel manifest.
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

## 8. How things were tested (and how to test again)

QEMU/TCG (no KVM here): `-device virtio-vga` + QMP `screendump`, the guest
agent (`qemu-ga`) for commands, `usb-tablet` + QMP `input-send-event` for
clicks. Under TCG the compositor lags a second or more behind the app:
Quickshell's 340 ms slide shows as several seconds; film with a 10× slower
debug copy of `VoicePopup.qml` when the motion itself matters. `pgrep -x`
can't match `qemu-system-x86_64` (15-character process names) — use `pgrep
qemu-system`. The voice UI is driven by `veloguard-voice demo` (a stand-in
daemon: `listen` acts out a question, `enroll` an enrollment).
