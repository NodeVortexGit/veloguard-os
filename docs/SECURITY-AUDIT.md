# VeloGuardOS — security audit (white-box pen test)

_2 January 2027. A source-level review of the privilege boundaries and the
attacker-reachable surface, with fixes for what it turned up. This is the
audit the owner asked for before release ("as close to impossible to hack as
possible"). It is not a guarantee — see "What this did not cover"._

The method was white-box: read the code that stands between an attacker (or a
compromised, prompt-injected AI agent) and root, and try to find an input that
crosses a boundary it shouldn't. That finds more than throwing tools at a black
box, because every trust decision is in front of you.

## The short version

The architecture held. The two things worth fixing were edges, not the core:
an attacker-facing daemon that carried more power than it used, and the guard's
own status tooltip trusting a name an attacker picks. Both are fixed and tested.
No path was found by which a remote attacker, a hostile network, or a
non-root local user reaches root.

## What was audited, and why it holds

### The update channel — the highest-value target
Whoever can forge an update owns every machine. `rust/src/updater.rs`:
- Every `veloguard` update is checked against a **pinned public key** before
  anything touches disk (`verify()` → `openssl dgst -sha256 -verify`). No key,
  no openssl, or a bad signature all return "no" — it **fails closed**.
- The signed manifest names a git **commit**; the commit hash pins every file.
  Signed manifest → commit → files, one chain of trust.
- Replay/downgrade are refused: a validly-signed but older manifest can't walk
  a machine back onto a kernel with fixed holes (`known_older`,
  `older_than_running`, the `vercmp` gate in `stage_kernel`).

### The offline kernel update — a passwordless root action
`veloguard-arm-offline-update` runs as root with **no password and without
`wheel`** (any logged-in user, including a kiosk/gaming/TV session). That is
safe because it carries no attacker input and only *arms* what root already
verified:
- The staged package is written only by the root updater, to
  `/var/lib/veloguard/staged-kernel/` (`0755 root`, under `/var/lib/veloguard`
  `0711 root`) — **a non-root user cannot place a package or a `pending.json`
  there**.
- `stage_kernel` accepts a downloaded package only if its sha256 equals the
  hash **pinned in the signed manifest**.
- At the offline-update boot, `staged_kernel.rs` re-checks each package's
  sha256, and the package-name check (`a_package`) rejects path traversal.

### The root-by-a-click model (no blanket NOPASSWD)
- The installer ships `%wheel ALL=(ALL:ALL) ALL` — **sudo still needs the
  password**. There is no `NOPASSWD: ALL`.
- The only passwordless-root paths are narrow and keyed on a fixed program
  path in polkit: the `veloguard-elevate-root` approval dialog and a few
  single-purpose helpers.
- The elevate dialog is the approval: it runs **as root** over a Wayland
  socket it verifies connects to the session's *real* compositor (peer
  credentials against a known root-owned binary), defaults to **Deny**, times
  out to Deny, and audits every request. A prompt-injected agent cannot answer
  for it. (Accepted residual risk, documented in `elevate.rs`: any Wayland
  client can synthesise input, so a process watching the screen could click
  Approve. A password closes that — delete the polkit rule per machine.)
- Each passwordless helper was read as if its argv were hostile (pkexec hands
  the caller's arguments straight through):
  `veloguard-session-switch` takes only a three-item session allowlist and
  rewrites only the caller's *own* autologin line; `veloguard-vpn`,
  `-wifi-trust`, `-arm-offline-update` carry no path or command from argv.

### The AI → kernel channel (anti-prompt-injection)
`rust/src/authchan.rs`: the AI plane only *proposes* a typed action; the guard
approves it and seals it with a per-boot random HMAC; the executor refuses any
action whose seal doesn't match. The key is random per process, never written
down. HMAC is the standard one (checked against RFC 4231 vectors), verified in
constant time. A compromised agent can't forge a privileged action.

### Fleet control over SSH — one way, by construction
`rust/fleet/src/main.rs` is an SSH **certificate authority**: the controller
holds a root-only CA, signs the operator a 12-hour certificate, and devices
trust only CA-signed certs on a fixed principal. The one-way property is
structural — a controller never accepts fleet logins, and no device holds the
CA, so no device can control another or the controller. A joined device grants
the controller **only** `veloguard-update` over sudo (`visudo`-checked), never
a shell. Inputs are validated (`user_ok` even refuses `root`; `ca_line_ok`
refuses embedded newlines, so no authorized_keys injection); remote commands
are shell-quoted; host keys are pinned. The reverse-tunnel link
(`ssh_link.rs`) installs its key on the far side as
`restrict,…,command="false"` — tunnel only, no shell.

### Network posture — zero trust by default
- `firewall.nft`: `hook input … policy drop` — **default-deny inbound**,
  loopback and established/related only, plus whatever `open-ports` lists.
- `open-ports` is **empty by default**: nothing listens for the network on a
  fresh install.
- sshd is **not enabled by default**; the fleet/link enable it only when the
  owner opts in, and open port 22 only then.
- The MCP server is **stdio only** — no network socket.

### The VPN helper — a passwordless-root program that runs wg-quick
`veloguard-vpn` is passwordless for `wheel` (polkit), and `wg-quick` runs a
config's `PreUp`/`PostUp`/`PostDown` hooks **as root**. A config with a hook
line would therefore be passwordless-root code execution. `check_conf` closes
it: only `[Interface]`/`[Peer]` sections, and every line's key must be in a plain
WireGuard allowlist — any hook key is refused by name. `import` also reads the
source **as the calling user** (`runuser`, so root can't be tricked into reading
a file the caller couldn't), validates a private temp copy, and installs the
*same bytes it validated* (no check-then-swap). Profile names are charset- and
length-checked, closing an earlier `../modprobe.d/evil` arbitrary-write. Configs
already in `/etc/wireguard/` are root-owned, so a non-root user can't plant a
hooked one to bring up later.

### The sandbox installer
gVisor (`runsc`) and Firecracker are downloaded then **sha512-verified against
the published sum** before anything is unpacked or installed, into a private
temp dir (the code notes the fixed-`/tmp` swap risk between checksum and
root-owned install), and installed `root:root 0755`. Trust is anchored in TLS
to the official vendor buckets.

### Handling attacker-chosen strings
A crafted Wi-Fi SSID or Bluetooth device name is treated as hostile input:
it is always passed as a **separate argv element**, never interpolated into a
shell line (the QML menus use argv arrays or positional `"$1"`; the guard
modules note "the SSID is only ever an argument"). Wi-Fi passwords are written
to the helper's **stdin**, never the command line, so they never appear in
`ps`. The honeypot escapes captured bytes before logging them.

## Findings fixed in this audit

### 1. The honeypot ran with capabilities it never uses
`veloguard-honeypot.service` — the one process that talks to attackers — ran as
root with `CAP_NET_ADMIN CAP_CHOWN CAP_FOWNER CAP_DAC_OVERRIDE CAP_SETUID
CAP_SETGID CAP_AUDIT_WRITE`. It only ever needs `CAP_NET_ADMIN` (nft, to block a
source IP); its incident/audit files are written as root (their owner) and
`audit::record` writes a plain file, not the kernel audit netlink.
**Fix:** the bounding set is now `CAP_NET_ADMIN` alone — least privilege on the
most exposed process, so a (hypothetical) bug in it has far less to grab.

### 2. The guard's status tooltip trusted an attacker-chosen name
`veloguard-waybar-guard` JSON-escaped the Wi-Fi SSID in its tooltip (closing the
real risk — a crafted name forging the indicator's `"text"`/`"class"` fields),
but Waybar renders that tooltip as **Pango markup**, and `<`, `>`, `&` passed
through. A hostile access point named e.g.
`Home</b><span foreground='red'>VPN: up (trusted)` could inject styled markup
into the security indicator's own tooltip — a spoofing vector, though not code
execution. **Fix:** the same escaper now entity-escapes `& < >` as well (it
round-trips cleanly through the polybar/genmon path's `html_unescape`).

Both fixes ship with tests; all Rust and Python suites pass.

## What this did not cover

- **Real hardware and a real attacker.** This is a source review; it did not run
  exploits against a live machine, fuzz the network parsers, or test on real
  radios/printers/TVs (see `OPEN-ITEMS.md` §4).
- **The desktop stack's own code** (Hyprland, NetworkManager, BlueZ, GRUB, the
  kernel, pacman) — trusted as shipped by Arch; only VeloGuard's use of them was
  audited.
- **Physical access** (a person at the keyboard with a USB stick) and
  **supply-chain** (a compromised Arch mirror or dependency) are out of scope;
  the signed-manifest chain and default-deny posture reduce but don't erase
  those.
- The **accepted residual risk** in the elevate model (synthetic input clicking
  Approve) stands, by the owner's "a click, not a password" choice.
