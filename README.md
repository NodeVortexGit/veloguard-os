<div align="center">

# VeloGuardOS 🛡️

**An AI-first, security-focused Linux — where an AI can run the machine, but only through a guard that keeps *you* in control.**

Lightweight like Arch. Fully mutable for the tinkerers. Built on Linus's kernel.

`GPL-2.0-only` · x86-64 + arm64 · [build an ISO](#-build-an-iso)

</div>

---

## What makes it different

Most "AI + OS" ideas bolt a chatbot onto root and hope for the best. VeloGuardOS
does the opposite: the AI is powerful **and** contained. Every action an AI (or
you) asks for becomes a **typed action → policy check → consent gate → audit
log** before it ever touches the kernel. That guard is the product.

```
  AI PLANE  (swappable: Claude · OpenAI/Codex · local Ollama · offline)
      │  natural-language intent ("block that scanner", "run this safely")
      ▼
  ★ VELOGUARD CONTROL PLANE ★   policy · consent · rate-limit · audit · memory
      │  only typed, validated actions get through
      ▼
  KERNEL PLANE   nftables · WireGuard · namespaces · LSM   (Arch's kernel)
```

The AI never speaks to the kernel directly. A weak local model can be *wrong* but
it **cannot** make the guard block your own LAN, act on an IP you never named, or
do anything outside policy.

## Features

- **🧠 Pluggable AI plane** — run fully **local** (Ollama, private, free) or via
  **API** (Claude, OpenAI/Codex, Groq…). Hot-swap the brain at runtime; keys are
  stored `chmod 600` and never logged. First-boot **setup screen** picks for you.
- **🔒 Auto-VPN on untrusted Wi-Fi** — open/unknown network → the VPN comes up
  automatically. Easiest: **Proton VPN's own app (preinstalled), signed in
  once** — VeloGuard connects through it from then on (`veloguard-vpn connect
  proton`). Proton is the one VPN provider VeloGuard supports; a WireGuard
  config (Proton's, or your own server's) imports too, plus a **Tor**
  fallback. *(No peer-relay — we won't make you liable for strangers' traffic.)*
- **🍯 Honeypot + AI diagnosis** — decoy services capture attackers; the AI writes
  the threat report. **Bonus:** a local high-end model gets the deepest analysis.
- **🧊 Process quarantine** — freeze an unknown process into a RAM (tmpfs) sandbox;
  release it or kill-and-wipe on your word.
- **📦 Virtualization layer** — unsure about an app? `run-safe` launches it in a
  read-only/RAM-overlay sandbox (bubblewrap → gVisor → microVM by risk). On disk
  one second, in a disposable digital layer the next.
- **🔄 Signed updater** — one command for the whole system: `sudo veloguard-update
  apply` — VeloGuard's signed release from git (**verified against a pinned key,
  fail-closed**), `pacman -Syu`, and the kernel, keeping your data, your config
  edits (`.vgnew` beside them) and your enabled/disabled services; `rollback`
  undoes the files. Agent-drivable (`veloguard-update check --json`).
  See [`veloguard/README.md`](veloguard/README.md#updating--veloguard-update).
- **🧩 Universal apps** — Flatpak, Snap, AppImage, `.deb`/`.rpm` — one
  `veloguard-install <anything>`.
- **🐧 Kernel** — Arch's own `linux`, patched within days of each upstream
  point release. VeloGuard's custom kernel channel is retired (2026-12-06): its
  config was 92% Arch's stock one, hardening included. The tooling stays in
  [`kernel/`](kernel/README.md) for the day a real kernel-level feature needs it.
- **🖥️ Desktop** — Wayland + PipeWire + an **Omarchy-derived Hyprland** tiling
  desktop (Waybar, mako, wofi, SDDM), re-branded and **guard-integrated**: a
  Waybar 🛡 module and a `Super+Shift+G` menu drive the VPN, Wi-Fi trust,
  Bulgarian Mode, the AI agent, and staged updates. **Default Hyprland
  keybindings**, Omarchy's look & feel, live theme switching (`veloguard-theme`).
  See [`desktop/`](desktop/). Derived from [Omarchy](https://omarchy.org) (MIT).
- **🔌 Omarchy hardware layer** — a first-boot driver setup (NVIDIA/Vulkan/Wi-Fi/
  Bluetooth/touchpad…) so hardware "just works"; re-run with `veloguard-hardware`.
- **🤖 Agentic brains** — the guard reasons with **Claude** (API) or **Ollama**
  (local) and drives the machine only through the guard; launch Omarchy-style
  with `veloguard-agent`, or attach any MCP coding agent. **Your instructions
  for the agent** (set in the installer or `veloguard-agent prompt edit`) go to
  every brain: switch agents and keep them — same prompt, different brain.
  See [`desktop/agents/`](desktop/agents/).
- **🎙️ "Hey Guard"** — a local, CPU-light voice assistant on every desktop: say
  the wake phrase (or click 󰍬, next to the guard's shield on the bar) and a
  Cortana-style VeloGuard card slides out from under the bar — and back into it
  when it's done — listens, and answers with your chosen brain. **Voice ID**,
  Voice Match-style: say a few phrases once and only *your* voice wakes it — a
  friend's "hey guard" is ignored. Nothing but the question leaves the machine.
  See [`veloguard/README.md`](veloguard/README.md#hey-guard--voice-voice-id-and-the-pop-up).
- **🔊 Sound that follows** — connect earbuds or a TV and the sound moves there by
  itself; unplug it and the sound goes back. A card at the screen's lower edge shows
  the volume as you turn it, and every output to pick from (`Super+Shift+O`). See
  [`desktop/README.md`](desktop/README.md#sound-the-device-connected-last-plays).
- **🇧🇬 Bulgarian Mode** — an easter egg. You'll find it.

## Quick start (the guard)

```bash
cd veloguard
veloguard setup                         # pick your AI plane (local or API)
veloguard "block the ssh scanner at 203.0.113.10"           # dry-run by default
veloguard run-safe ./sketchy.AppImage                       # isolate an app
veloguard honeypot --analyze --block                        # decoy + AI report
veloguard help
```

Everything is **dry-run by default**; add `--apply` (and root) to enforce for
real. See [`veloguard/README.md`](veloguard/README.md) for the full guard docs
and [`veloguard/provision/README.md`](veloguard/provision/README.md) for the
desktop / hardware / apps / updater provisioning.

## 💿 Build an ISO

A real bootable ISO is large and needs root + image tooling, so it's built in
**CI, not committed**. Run the workflow and the discs are its artifacts; push a
tag and GitHub Actions attaches them to a Release:

```bash
git tag vX.Y.Z && git push origin vX.Y.Z     # → Actions builds → Releases/*.iso
```

The recipe lives in [`iso/`](iso/) (archiso profile) and
[`.github/workflows/build-iso.yml`](.github/workflows/build-iso.yml). It bakes in
our `veloguard/` tree, the guard, the default apps, and a first-boot setup, on
Arch's own kernel (the custom kernel channel is retired — [`kernel/`](kernel/README.md)).
See [`iso/README.md`](iso/README.md).

## 💿 Four discs

| disc | starts in | for |
|------|-----------|-----|
| **VeloGuardOS** (`regular`) | VeloGuard Hyprland | a laptop or desktop |
| **VeloGuardOS (VM)** (`vm`) | GNOME, every hypervisor's guest tools | virtual machines |
| **VeloGuardOS Gaming** (`gaming`) | Steam's gamepad UI under gamescope — controller first, like a console; Steam's *Switch to Desktop* opens Hyprland | a gaming PC |
| **VeloGuardOS Theater** (`theater`) | VeloGuard TV — big tiles for Kodi, YouTube's TV site, Steam, the web; Wi-Fi, Bluetooth, sound and power pages made for a remote (HDMI-CEC, IR, Bluetooth) | the PC under the TV |

Each is `bash iso/build.sh <disc>`; `iso/flavours/<disc>/` says what it carries.
All but gaming (Steam is x86 only) also come for **ARM** (aarch64, UEFI). In
the boot menu, *Start* is the live system and *Install* goes straight to the
installer.

For a **Raspberry Pi 5** (or 4) there is a card image instead, a server without a
desktop: the guard, an AI agent, Home Assistant, voice. Write it to a card, fill
in `veloguard.txt` on it, switch the Pi on
([how](iso/README.md#the-server-image-raspberry-pi-5)).

## ⚡ Installation: offline, under a minute

**Install VeloGuardOS** on the disc is VeloGuard's own installer
(`rust/installer` + `rust/installer-gui`): language, keyboard and time zone, the
disk (optionally encrypted, LUKS2), you, your desktop and AI agents — then it
installs **without the network, in under a minute on an SSD**. It copies the
live system minus what *this* machine doesn't need: the disc carries every
driver and firmware family, and the hardware plan (`veloguard-hwplan`) keeps
only what this machine's devices use (an Intel laptop drops ~150 MiB of
firmware, a VM ~400 MiB). What needs a network — your AI agents, the default
apps, the sandbox images, a desktop that isn't on the disc — arrives in the
background on the first start with one. For your own partitions, dual boot or
LVM there is **Install VeloGuardOS (advanced)** (Calamares).

## 🛰 Your machines, from your main computer

`veloguard-fleet` makes one computer — your main laptop — the controller of
your others, over SSH and **one way**: the controller holds the fleet's
certificate authority (root only) and the other machines trust only
certificates it signs, so no other machine can control another, or the
controller (which never takes fleet logins). `sudo veloguard-fleet init` on
the main computer, `sudo veloguard-fleet join '…'` on each device, then
`veloguard-fleet run all -- …`, `shell`, `update`. The guard asks you before
an AI agent acts on your fleet.

## 🧩 Your own additions

Put your scripts, launcher entries, Hyprland snippets and user services in
[`owner/`](owner/README.md): every ISO build and every update installs them.

## 🔐 Security model

- The guard mediates **everything**; protective actions (VPN up, quarantine) are
  automatic, destructive ones (kill, VPN down, updates) require consent.
- **Updates are signed and fail-closed** — no valid signature, no update.
- **Wayland + PipeWire** isolate apps (no X11-style snooping); the desktop's
  consent model mirrors the guard's.
- It's a *security* OS, so we said no to the genuinely dangerous shortcuts
  (peer-relay VPN) even when asked.

## License

[`GPL-2.0-only`](LICENSE) — the same license as the Linux kernel it builds on.
VeloGuardOS components are GPL-2.0 © the VeloGuardOS authors; the kernel is
fetched at build time and remains GPL-2.0 © its own authors.

The desktop layer under [`desktop/`](desktop/) is **derived from
[Omarchy](https://github.com/basecamp/omarchy)** (MIT © David Heinemeier Hansson
/ 37signals); the MIT license is compatible with GPL-2.0. Its license and a
file-by-file provenance map are kept in
[`desktop/omarchy/`](desktop/omarchy/). Credits: [`CONTRIBUTORS.md`](CONTRIBUTORS.md).

<div align="center"><sub>Built with Claude Code. For my brothers — the techies and experimenters. 🇧🇬</sub></div>

## 🤖 Full agentic control via API (through the guard)

Two ways an AI drives the whole machine — both go through the guard (policy,
consent-by-autonomy, audit). There is no back door.

**Attach any agent over MCP** (Claude Code, Codex, custom):

```jsonc
// .mcp.json  (see veloguard/examples/claude-code.mcp.json)
{ "mcpServers": { "veloguard": { "command": "veloguard-mcp",
    "env": { "VELOGUARD_AGENT_AUTONOMY": "guarded" } } } }
```

The MCP server exposes every kernel-tool action (`block_ip`, `vpn_up`,
`quarantine`, `sandbox_run`, …) plus read tools (`status`, `classify_network`,
`check_update`, `recall`).

**Or run the built-in autonomous loop:**

```bash
veloguard agent --autonomy full "lock this box down: block 203.0.113.10 and raise the VPN"
```

### Autonomy — "full" without "suicidal"

| Level | Mutating tools | Destructive ops |
|-------|----------------|-----------------|
| `read` | disabled | — |
| `guarded` (default) | allowed | need an interactive yes |
| `full` | allowed | auto-approved (session = consent) |

**The floor never moves**, even at `full`: `DENY` still blocks (you can't block
loopback/your LAN even via MCP — verified), the updater stays fail-closed, and
every single call is written to the audit log. That's the whole point of a
*guard* — the AI gets full reach, but never unaccountable root.
