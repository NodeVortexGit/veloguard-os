# VeloGuard's Rust: how it is laid out, built and shipped

Layout (one workspace):

| Crate | What it builds |
|-------|----------------|
| `rust/` (`src/`) | the guard: `veloguard` (the command, `src/cli.rs`), `veloguard-mcp`, `veloguard-check` (the command guard), `veloguard-hook` (agents' hooks), `veloguard-integrity`, `veloguard-elevate-root` |
| `voice/` | `veloguard-voiced`, the "Hey Guard" daemon |
| `tools/` | `veloguard-tools`: every small helper, one program under many names, in groups (`guard/`, `desktop/`, `session/`, `system/`, `provision/`). A new one: its file and its line in the group's `TOOLS` (name, the links that lead to it, what it does); `iso/install-tree.sh` reads the links from the archive. One that a polkit rule lets run as root without a password goes into `src/bin/` and `ALONE` instead: polkit sees the program a link leads to, so a rule for the shared one would open them all |
| `hw/` | `veloguard-hwplan`: which driver and firmware packages this machine needs |
| `fleet/` | `veloguard-fleet` |
| `ask/`, `installer-gui/` | `veloguard-ask` (the approval dialog) and the installer's window, both GTK 4 |
| `installer/` | `veloguard-installer` |

Build and test:

    cd rust && cargo build --release && cargo test --release
    cd ../veloguard && python3 -m unittest discover -s tests   # scripts and layout

How they reach a machine: `rust/build-static.sh` builds the programs for x86_64
and aarch64 into `rust/prebuilt/ARCH.tar.zst`, committed with the source they
come from. `iso/install-tree.sh` unpacks that into `/opt/veloguard/bin`, so a
disc and every `veloguard-update` bring them with everything else. After
changing Rust:

    rust/build-static.sh && git add rust/prebuilt     # ~30-70 s

A stale archive fails the tests (`test_prebuilt.py`) and the disc build; CI
builds them again and compares byte for byte (`build-static.sh --check`).

- **Static (musl)**: everything in the archive but the voice daemon, so it runs
  whatever library versions a machine has.
- **`veloguard-voiced`**: loads the speech library as it runs, which takes the C
  library's own loader, so it links glibc (2.28 or later). A pinned zig is the
  linker (`voice/zig-link.sh`): it knows that interface for both architectures.
- **Not in the archive**: `veloguard-ask` and the installer's window link GTK,
  the system's libraries, so the disc's build makes them (`iso/build.sh`), with
  the installer.
