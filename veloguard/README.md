# VeloGuard — control plane (prototype)

The piece that makes VeloGuardOS *AI-first* without making it *AI-owned*.

An AI with root is a liability. VeloGuard puts a **guard** between the AI and
the kernel: every intent must become a typed action, pass a policy engine, get
the user's consent when it matters, and land in an audit log. The guard is the
product.

```
  intent (NL)        Action            Decision           kernel
  "block that    ->  block_ip      ->  allow / deny  ->   nftables
   ssh scanner"      {ip: …}           / ask user         (in-kernel netfilter)
       │                │                  │                  │
      ai.rs         actions.rs        policy.rs         executor.rs
   (the brain       (the only         (the GUARD:        (only code that
    you choose,     contract the      consent, rate      touches the
    or the mock     AI can speak)     limit, protect)    kernel; dry-run
    fallback)                                             by default)
```

## This is the vertical slice

One capability, proven end to end: **"block an IP."** It exercises the whole
spine so every later feature (honeypots, VPN toggles, LSM policy) just plugs in
as another `Action` + adapter case + policy rule + executor method.

## Try it (safe — dry-run by default, no root needed)

```bash
cd veloguard
./demo.sh                                    # full guided tour
veloguard --setup                            # show the nft table it manages
veloguard "block 203.0.113.10"               # parse + guard + consent prompt
veloguard --yes "ban 203.0.113.10"           # skip the prompt
```

Real enforcement (touches the live firewall — needs root):

```bash
sudo veloguard --apply --setup
sudo veloguard --apply --yes "block 203.0.113.10"
```

## The AI plane — local unless you choose otherwise

Out of the box nothing you say to your machine leaves it: the default is the
offline keyword mode. You choose the brain, and some of them are cloud services:

| Brain | Where it runs |
|-------|---------------|
| `mock` | here: keywords, no model, works offline (the default) |
| `ollama` | here: a local model through Ollama |
| `snn` | here: VeloGuardOS's own **spiking neural network**, in-process — *pending*: the plane says so until the model code lands in `rust/src/ai.rs`, `Snn` (its contract is documented there) |
| `claude` | Anthropic's API: what you ask is sent there; needs an API key |
| an installed agent (Claude Code, Codex, Hermes, OpenClaw, Kimi) | with that agent's own account: most of them ask a cloud model |

```bash
veloguard --adapter ollama "block 203.0.113.10"   # this once
veloguard --adapter mock   "block 203.0.113.10"   # the offline fallback
```

**Set your default once** with `veloguard use BRAIN` (or `"adapter"` in
`config.json`) and drop the `--adapter` flag. The flag always wins.

## Hot-swapping the core — runtime commands

The active brain is **hot-swappable, but only when you type a command**.
Nothing switches on its own. A swap takes effect on the *very next* intent.

```bash
veloguard use ollama                 # a local model
veloguard use mock                   # offline keyword fallback
veloguard model ollama llama3.1      # which model a brain uses
veloguard key claude                 # its API key (asked for, not shown)
veloguard status                     # what's active
```

Where things live and who wins:

| Setting | Resolution order (first found wins) |
|---------|-------------------------------------|
| active provider | `--adapter` flag → stored (`veloguard use`) → `config.json` → `mock` |
| model | `$VELOGUARD_<BRAIN>_MODEL` → stored (`veloguard model`) → default |
| Claude's key | `$VELOGUARD_CLAUDE_KEY`, `$ANTHROPIC_API_KEY` → stored (`veloguard key claude`) |

Runtime state is written to `~/.config/veloguard/` (override with
`$VELOGUARD_STATE`): `state.json` holds the selection, `credentials.json`
(only you can read it) the API key, if you gave one. It is never logged.

## What the guard guarantees today

- **Protected ranges** — the AI can never block loopback, RFC1918, CGNAT,
  link-local, IPv6 ULA, multicast or broadcast. It cannot be talked into
  locking you out of your own box.
- **Shaped targets** — process targets are a PID or an exact process name,
  VPN profiles a WireGuard interface name: no paths, patterns or options ever
  reach the root-run `pkill`/`rm`/`wg-quick` (tests: `rust/src/actions.rs`).
- **Fail closed** — `sandbox_run` refuses to run at all when no isolation
  layer is installed, instead of running the command unsandboxed.
- **Consent gate** — state-changing actions stop and ask, unless `--yes`.
- **Rate limit** — sliding window caps runaway action storms (shared across
  calls in long-running servers: MCP, agent loop, honeypot).
- **Audit** — every decision (allowed, denied, aborted, failed) is one JSON
  line in `audit.log`: `/var/log/veloguard/audit.log` for root, the checkout's
  `audit.log` in a dev tree, else `~/.config/veloguard/audit.log`
  (`$VELOGUARD_AUDIT_LOG` overrides).
- **Dry-run default** — nothing touches the kernel without `--apply`.

Run the guard's regression tests: `cargo test` in `rust/`, and
`python3 -m unittest discover -s tests -v` here (the scripts and the layout).

## Layout

| File (`rust/src/`) | Plane | Role |
|------|-------|------|
| `ai.rs`        | AI | intent → Action; claude, ollama, snn (local) or mock |
| `actions.rs`   | — | the typed contract the AI is limited to |
| `policy.rs`    | control | allow / deny / needs-approval |
| `executor.rs`  | kernel | nftables today, netlink → VeloGuard LSM later |
| `audit.rs`     | — | append-only decision log |
| `cli.rs`       | — | wires the pipeline; the `veloguard` command |
| `policy.json` (here) | control | editable policy ("fully mutable") |

How it is built and shipped: [`rust/PORTING.md`](../rust/PORTING.md).

## Roadmap from here

1. Replace `nft` shell-out with direct **netlink** (no fork per action).
2. Run as a **daemon** with a local socket; the CLI becomes a thin client.
3. New actions: honeypot spin-up, WireGuard up/down, seccomp/landlock profiles.
4. Move enforcement into a real **`security/veloguard/` LSM** in the kernel tree.

## VPN, auto-protect, quarantine & AI memory

New guard actions (same pipeline: AI/intent → policy → consent → executor → audit):

| Action | Consent? | What it does |
|--------|----------|--------------|
| `vpn_up` | **auto** (protective) | WireGuard tunnel up (profile, or `tor`) |
| `vpn_down` | needs consent | tunnel down — undoing protection |
| `quarantine` | **auto** (protective) | freeze an unknown process, stash its exe in a RAM (tmpfs) sandbox |
| `release_quarantine` | needs consent | unfreeze + clear (you trust it) |
| `kill_quarantine` | needs consent | SIGKILL + wipe the RAM stash (you reject it) |

**Auto-protect on Wi-Fi** — the network brain:

```bash
veloguard net --ssid "Airport_Free_WiFi" --security open   # → untrusted → auto VPN
veloguard net --ssid HomeNet --bssid de:ad:.. --security wpa2   # → ask, then remember
```

`rust/src/netclass.rs` classifies (memory first, then heuristics: open = untrusted),
and on a real box `veloguard-netwatch` runs it automatically on every Wi-Fi
connect (NetworkManager dispatcher `veloguard-nm-dispatcher`).

**The VPN exit is a real endpoint, not peer-relay.** Routing users through each
other (the Hola model) makes every user liable for strangers' traffic — we don't
do that. Set a backend with `veloguard-vpn` (Proton VPN — its app or its
WireGuard configs — or your own WireGuard server), with **Tor** as the fallback.

**AI memory** (`rust/src/memory.rs`) — the guard remembers in SQLite (one
`memory.db`, through the `sqlite3` program): networks, processes, preferences and
past decisions, which `recall` searches by shared words.

## Honeypot + AI attack diagnosis

A decoy honeypot (`rust/src/honeypot.rs`) opens fake services (SSH/HTTP/Telnet/FTP),
baits attackers with real-looking banners, and records every session to a RAM
(tmpfs) capture log. The active AI then diagnoses each attack and reports to you.

```bash
veloguard honeypot --ports 2222,8080,2323 --analyze --block
```

- captures the attacker's payload (creds, commands, exploit strings)
- the AI summarizes: attack class, severity, IOCs, remediation
- `--block` auto-blocks the source through the guard (protected ranges stay safe)
- analyze a saved capture later:  `veloguard analyze <captures.jsonl>`

### The bonus for the tech community: depth scales with your model

| Tier | When | What you get |
|------|------|--------------|
| full | any brain that reasons: a local one (Ollama), an agent, Claude | technique, severity, IOCs, recommended fix |
| basic | no model (mock) | offline heuristic triage |

With a local brain or none, diagnosis happens entirely on your own hardware;
with a cloud one, the evidence is sent to it.
(The heuristic tier is verified live: it flagged a sqlmap+dropper attack HIGH.)

## Always on — `veloguard watch`, the honeypot service, your agent's report

Nothing above waits to be asked any more:

- **`veloguard watch`** (user service `veloguard-watch`): ClamAV scans every new
  download (a hit is moved to `~/.local/share/veloguard/quarantine`, mode 000);
  every new process is checked for running from memory, from Downloads/tmp,
  deleting its own file, miner or reverse-shell command lines — a match is
  **frozen** (SIGSTOP + children). Clean new *programs* get a quiet "run in a
  sandbox / check with your agent" notification.
- **`veloguard-honeypot.service`**: the decoys run all the time with auto-block;
  their ports open in the zero-trust firewall only while it runs, and 22/23/21/80
  are pointed at them when nothing real listens there. Local-network attackers
  can be blocked too — never the gateway, the DNS servers or this machine.
- **The report**: every incident goes to the *current* agent (`veloguard-agent
  set …`, else the guard's brain), sandboxed with tools off, evidence framed as
  data; a virus sample is first **detonated in the Firecracker micro-VM** (no
  network) and what it did goes into the report. The notification carries the
  verdict and the buttons (Kill it / Let it run, Delete / Restore, Open report,
  Investigate) for 2 minutes, like the Approve / Deny dialog: no answer, nothing
  is done (what was frozen stays frozen, quarantined stays quarantined), the
  balloon stays as a plain note, and you decide later with your agent
  (`veloguard-agent ask --incident ID`). 8 reports an hour, 40 a day, one per
  attacker IP per 12 h.

`veloguard watch status` · `veloguard detonate FILE` · reports in
`~/.local/share/veloguard/reports`.

## Every restriction is yours to approve

An agent never gets what the guard restricts *by itself* — but the person can
give it: switching the guard off or rewriting its files, what malware does,
reading credentials — each is an **Approve/Deny pop-up** with the exact command,
folder and reason (`rust/src/approve.rs`; root commands keep the root-drawn dialog
of `veloguard-elevate-root`). Deny is the default; no answer in 90 s is a Deny;
every answer is in the audit log. Claude Code keeps its own prompt for warnings;
Codex, Kimi Code, Hermes and OpenClaw ask on the desktop.

## "Hey Guard" — voice, Voice ID and the pop-up

Opt-in, per person, and entirely local on the CPU (`veloguard-voiced`, from
`rust/voice`; the `veloguard-voice.service` user unit; engines:
`sudo provision/install-voice.sh`, about 260 MB into `/opt/veloguard/voice-models`,
all run through the sherpa-onnx library it fetches):

| | |
|---|---|
| **wake** | sherpa-onnx's open-vocabulary keyword spotter (3.3 M params, int8): any phrase you pick in `veloguard setup`, no training. It runs only while someone is speaking (silero VAD), on two phase-shifted streams — about 3% of one core while it waits. |
| **Voice ID** | Voice Match-style: say the phrase three times, then two short questions (the pop-up walks you through it: the quick panel's *Voice ID*, or `veloguard-voice setup`). A CAM++ speaker embedding checks every wake against your voiceprint, with a threshold calibrated on your own samples; anyone else's "hey guard" is ignored, silently. The voiceprint stays in `~/.local/share/veloguard` (0600); `veloguard-voice forget` deletes it. |
| **answer** | Whisper (base.en, int8) writes the question down; your brain answers in one to three sentences, with a line of what the guard sees (network, trust, VPN) and your standing instructions; Piper says it when the moment allows. Nothing answers while the session is locked. |
| **pop-up** | the same VeloGuard card everywhere, hanging from the bar like Cortana's from the taskbar: it slides out from under the bar's edge at the bar's start — under the guard's shield and the Hey Guard button (󰍬) next to it — and slides back in when it's done, never fading in or out of thin air. Hyprland, niri, COSMIC, Xfce and i3: Quickshell, `VoicePopup.qml` (a bar on the bottom or a side works too: `veloguard-bar anchor` finds it); GNOME: the VeloGuard extension, from the top bar. The halo follows your voice, spins while it thinks, bounces while it speaks; ✕ stops it mid-sentence. The bar button asks (no wake phrase needed), click it again to put the card away; right-click: Voice ID. |

Any phrase of letters and spaces will do. The computer says it to itself once
and learns how it sounds to the detector; setup tells you when a phrase is hard
to hear. Short common words wake it by accident, so take two words, the second
being a name.

```bash
veloguard-voice on            # listen for the wake phrase (and at every login)
                              # (a phrase it can't listen for: it says so on screen and
                              # answers to "Hey Guard" until you pick another in setup)
veloguard-voice setup         # Voice ID, in the pop-up
veloguard-voice listen        # ask without the wake phrase
veloguard-voice toggle        # what the bar's Hey Guard button does: the card out, or back in
veloguard-voice demo          # a stand-in daemon, to look at the pop-up
veloguard-voice off
```

**Your own voice:** any local TTS can speak the answers instead of Piper:
`VELOGUARD_TTS=cmd` and a command template in `VELOGUARD_TTS_CMD`. It's split
like a shell would split it but never run through one: `{text}` is the answer
(always one argument), `{wav}` a file for engines that write instead of play
(VeloGuard plays it), and with no `{text}` the answer goes on stdin. Put both in
the listener's environment, then restart it:

```bash
systemctl --user edit veloguard-voice    # [Service]
#   Environment=VELOGUARD_TTS=cmd
#   Environment="VELOGUARD_TTS_CMD=my-tts --voice af_bella --text {text}"       # plays it itself
#   Environment="VELOGUARD_TTS_CMD=piper --model /path/voice.onnx --output_file {wav}"   # text on stdin
systemctl --user restart veloguard-voice
```

## Virtualization layer — run uncertain apps in a "digital layer"

When the AI or you are unsure about a program but you still want to run it, the
guard launches it **isolated**: the real filesystem is read-only and every write
goes to RAM (tmpfs), inside Linux namespaces. It runs from disk but its writable
world is ephemeral — on exit it evaporates. Setup is milliseconds.

```bash
veloguard run-safe ./sketchy.AppImage        # AI rates risk → picks the tier
veloguard run-safe --tier light --apply foo  # force a tier and actually run it
veloguard "run /usr/bin/xterm in a sandbox"  # also via natural language
```

Tiered by risk (degrades to the strongest tier installed — `install-sandbox.sh`):

| Tier | Tech | Isolation | When |
|------|------|-----------|------|
| **light** (default) | bubblewrap + RAM tmpfs, no network | namespaces, ephemeral writes | low risk / installed apps |
| **strong** | gVisor `runsc` | userspace syscall kernel | medium risk |
| **vm** | Firecracker micro-VM (Firecracker's guest kernel, read-only Ubuntu root, no NIC) | separate kernel | high risk / downloaded binaries — `veloguard detonate` |

The AI assesses run-risk (`rust/src/vlayer.rs` — local high-end models reason
deepest, per the [model bonus](#the-bonus-for-the-tech-community-depth-scales-with-your-model));
no-model falls back to a heuristic (downloaded/`.AppImage` → high). **Verified
live**: a write to `~/vproof.txt` inside the layer was readable *inside* and
**absent on the real host** — it stayed in RAM and vanished.

## Updating — `veloguard-update`

One updater for the whole system: VeloGuard itself, from its git repository;
Arch underneath (`pacman -Syu`); and the kernel — without touching anyone's
data. **Every VeloGuard update is verified against a pinned key before anything
touches disk, and it fails closed** (no key, no openssl, a bad or missing
signature all mean "do not apply").

```bash
veloguard-update check [--json]     # what's new — read-only; what the update agent polls
veloguard-update status             # which VeloGuard this system runs, the last update
sudo veloguard-update apply         # what's new, then asks; --apply --yes: no questions
sudo veloguard-update apply --domain system|veloguard|kernel
sudo veloguard-update rollback      # put back the files the last VeloGuard update changed
```

Without a terminal (an agent, a script) `apply` only previews until it gets
`--apply`, and asks nobody: add `--yes`.

- **veloguard — which release**: the commit the signed manifest names
  (`veloguard.commit`, see [`keys/SIGNING.md`](keys/SIGNING.md)); the commit's
  hash pins every file. It never moves to a commit that doesn't descend from the
  one installed (`--allow-downgrade` to go back on purpose). A development
  machine may follow a branch, or a checkout of its own, unsigned — and has to
  say so: `--allow-unsigned [--branch main]`, `--source DIR`, or once in
  `/etc/veloguard/upgrade.conf` (`REPO_URL=`, `BRANCH=`, `ALLOW_UNSIGNED=yes`).
  Agents can't use those, nor `rollback`: the command guard refuses them.
- **The same layout as a fresh install**: the release is staged by its own
  `iso/install-tree.sh` — the script the ISO is built with — minus what only
  the live session has.
- **Nobody's data or choices** (`veloguard sysdeploy`, pacman's rules):
  `/home`, `/root`, the guard's state and voice models are never
  written; a config file you edited stays as it is and the new one lands beside
  it as `.vgnew` (`veloguard update status` keeps listing it, and your agent sees
  it in `system_state`, until you merge it or delete the `.vgnew`); VeloGuard's
  own code you edited is replaced, your copy kept in the backup; units are
  enabled only when they are new, and what you enabled or disabled stays so; a
  file a release drops is removed only if untouched.
- **The guard's self-check keeps up** (`veloguard integrity`, every 6 h): an
  update re-seals its baseline for what the update explains — a guard file that
  is now exactly the release's, our `.vgnew` beside your edited config, a file
  the release took away (after `rollback`: what it put back). Any other change
  keeps the old expectation and is still reported, so an update never blesses an
  edit nobody made through it. After an update by an older updater (one that
  didn't re-seal yet): `sudo veloguard integrity reseal` seals what is exactly
  the deployed release's, nothing else. To accept changes of your own:
  `sudo veloguard integrity check` (what differs), then
  `sudo veloguard integrity update` — yours to run: agents are refused it.
- **From the Python guard**: an older system's `/opt/veloguard/.venv` is unused
  now and can be deleted by hand (updates never touch it). Voice engines set up
  before then: run `sudo /opt/veloguard/provision/install-voice.sh` again.
- **system — `pacman -Syu` first** (a new VeloGuard may need new packages), with
  VeloGuard's own packages (the Hyprland fork, Albert) as a repository for that
  transaction: when Arch moves a library they link, a release's rebuild goes in
  alongside instead of blocking the upgrade (maintainers rebuild with
  `sudo iso/pkgs-src/rebuild.sh hyprland-multicursor`: a clean, current Arch
  root, a library check, `repo-add`). If pacman refuses, VeloGuard's files are
  left as they are. Looking (`check`, the preview) asks a copy of pacman's
  databases, so it never half-syncs the system.
- **kernel** — retired 2026-12-06: the signed manifest offers no VeloGuard
  kernel, and `check` says the distribution's kernel stays (a machine still on
  `linux-veloguard` is told to go back to `linux`). The machinery — a signed
  prebuilt `linux-veloguard` staged for a restart you confirm, or `--build` in
  a kernel tree — is still here if a kernel channel ever returns.
- **A system installed before this updater** (its `veloguard-update` can't fetch
  from git yet) takes it once from a checkout: `git clone
  https://github.com/NodeVortexGit/veloguard-os && mkdir vg && tar --zstd -xf
  veloguard-os/rust/prebuilt/$(uname -m).tar.zst -C vg && sudo
  vg/veloguard update apply --source veloguard-os`.

`check` emits JSON so the "keep VeloGuardOS updated" agent can poll, decide, and
call `apply` (which re-verifies + audits). A systemd timer
(`provision/veloguard-update.timer`) runs `check` every 12 h and stages a signed
kernel — **VeloGuard and the system are only ever updated deliberately**.
Verified: a valid signature passes; a tampered manifest, a missing key and an
older commit are all refused.

## `speedtest` — Ookla's Speedtest CLI

`speedtest` in any terminal is Ookla's official CLI (`speedtest -L`, `-s ID`,
`-f json`, …). Ookla's licence is for personal use and does not allow
VeloGuard to ship the binary, so `veloguard-speedtest` fetches Ookla's own
release from install.speedtest.net and keeps it only if it matches the sha256
pinned in the launcher (tarball and binary, x86_64 and aarch64). Every run
checks the kept binary again, and refuses a changed one. The first online boot
fetches it for everyone (`veloguard-speedtest-fetch.service`); before that, the
first run fetches a copy for you. The first test asks you to accept Ookla's
licence — VeloGuard never accepts it for you.

## 🇧🇬 Bulgarian Mode (easter egg — UI only, no kernel)

A toggle button for fellow Bulgarians. ON: the wallpaper becomes a **random
slideshow** of `Bulgarian_Mode/wallpapers/` and `Bulgarian_Mode/Music/` plays on
**shuffle** — both loop **until you turn it off**, which stops the music and
restores your original wallpaper.

```bash
veloguard-bulgarian-mode on | off | toggle | status
```

Ships as a **"Bulgarian Mode" launcher** (`ui/bulgarian-mode.desktop`) that
appears as a button in the app grid and toggles the mode. Purely userspace —
`gsettings` for the wallpaper, `mpv`/`ffplay` for the music. Assets install to
`/usr/share/veloguard/Bulgarian_Mode` (override with `$VELOGUARD_BG_DIR`).
Честито! 🎉
