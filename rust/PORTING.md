# VeloGuard: Python → Rust

The decision (2026-11-21): all of the guard moves to Rust, module by module.
A Rust module replaces its Python one only once it passes the same tests
(ported to Rust, or run against the Rust binary from `veloguard/tests`), and
the Python one is deleted in the same change. Until then both stay, and the
MCP server hands not-yet-ported guard actions to Python (`src/bridge.rs`).

Build and test:

    cd rust && cargo build --release && cargo test --release
    cd ../veloguard && python3 -m unittest discover -s tests   # includes RustMCPServer

How they reach a machine: `rust/build-static.sh` builds the programs static
(musl), for x86_64 and aarch64, into `rust/prebuilt/ARCH.tar.zst` — committed
with the source they come from. `iso/install-tree.sh` lays them out in
`/opt/veloguard/bin`, so a disc and every `veloguard-update` bring them with
everything else, whatever library versions the machine has. After changing Rust:

    rust/build-static.sh && git add rust/prebuilt     # ~30-70 s

A stale archive fails the tests (`test_prebuilt.py`) and the disc build; CI
builds them again and compares byte for byte (`build-static.sh --check`).
Not in there: the approval dialog (`veloguard-ask`) and the installer's window
link GTK, so the disc's own build makes those.

The small tools are one program under many names (`rust/tools`,
`veloguard-tools`): to port one, add its file and its line in `main.rs`, its
name in `install-tree.sh` (section 6a), and delete the Python.

The launchers still prefer the Rust ones over their Python fallbacks where
both exist: `veloguard-mcp` → `veloguard-mcp-rs` (`VELOGUARD_MCP_PYTHON=1`
falls back), `veloguard integrity` → `veloguard-integrity`, `check-command` →
`veloguard-check` (`VELOGUARD_PYTHON_CMDGUARD=1`), each only when root-owned
and not group/world-writable.

## Status

| Python (veloguard/…)                    | Rust (rust/…)            | State |
|-----------------------------------------|--------------------------|-------|
| guardd/mcp_server.py                    | src/mcp.rs               | **ported** — threaded calls, instructions, client identity |
| guardd/tools.py (registry)              | src/tools.rs             | **ported** |
| guardd/agentid.py                       | src/agentid.rs           | **ported** (Python kept: the root helper still uses it) |
| guardd/procs.py, osstate.py, elevation.py | src/procs.rs, osstate.rs, elevation.rs | **ported** (Python kept as the fallback server's) |
| guardd/approve.py                       | src/approve.rs           | **ported** (Python kept: the agent hooks use it) |
| guardd/audit.py (write side)            | src/audit.rs + pyjson.rs | **ported** — same hash chain, verified by the Python verifier in tests |
| zenity (dialogs)                        | ask/ (veloguard-ask)     | **new** — Esc = Deny, Ctrl+Enter = Approve |
| (new) the hardware plan                 | hw/ (veloguard-hwplan)   | **new** — which driver/firmware packages this machine needs, offline (devices → modules.alias → modinfo firmware → pacman's file lists; plan.toml rules); the installer drops the rest |
| guardd/cmdguard.py                      | src/cmdguard.rs (bin veloguard-check) | **ported** — `check-command` (every agent hook) and MCP service_control; RustCmdGuard compares stdout + exit code with Python over ~2,000 commands/paths; ~3 ms vs ~63 ms a call. Python kept: the root helper and guard_hook.py import it in-process |
| bin/veloguard-netid, desktop/bin/veloguard-bar, -ai-usage, -kimi-usage | tools/ (veloguard-tools) | **ported, Python deleted** — 132 runs compared with the Python on a made-up machine before it went |
| desktop/bin/veloguard-voice, -hypr-migrate, provision/veloguard-clean-config-buttons | tools/ | **ported, Python deleted** — 29 migrated files, the quick panel and 14 voice runs compared with the Python first |
| Python inside shell scripts (veloguard-theme, -wifi-menu, -session, -close-workspace, -agent-connect, the staged kernel) | tools/ (theme-colors), jq, awk | **gone** — 21 comparisons with the old scripts on made-up data, plus the agents' configs from several starting states |
| provision/sysdeploy.py                  | —                        | with the updater: older updaters call it by this path (`python3 -I …/sysdeploy.py`), so a stub stays there for a while |
| bin/veloguard-elevate-root              | src/elevate.rs (bin veloguard-elevate-root) | **ported, Python deleted** — 19 runs compared with the Python (words, exit codes, decision lines, audit entries) |
| agent hooks: guard_hook.py, Hermes's    | src/hook.rs (bin veloguard-hook) | **ported** — Codex, Kimi Code and Agent Plugins hosts run it directly (root-owned: no agent can edit its own check); Hermes's plugin must be Python, and asks it. guard_hook.py is a stub that hands over, for configs written before |
| dispatch, actions, policy, authchan, executor | —                  | then: the guard actions (off the bridge) |
| guardd/integrity.py                     | src/integrity.rs (bin veloguard-integrity) | **ported** — also covers hidden plugin files (.mcp.json); a finding is audited first, never lost; Python kept as fallback until the ISO builds Rust |
| guardd/incident.py (save, announce)     | src/incident.rs          | **ported** — as root always the system store /var/lib/veloguard/incidents |
| incident (read side), memory, netclass, updater, state | —        | then |
| watch, honeypot, microvm, vlayer        | —                        | then |
| ai_adapter, analyst, agent, snn, voice, agent_plugins | —          | last (the AI plane) |
| __main__.py (the `veloguard` CLI)       | —                        | last, as subcommands of one binary |
