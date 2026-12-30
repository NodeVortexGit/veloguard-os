# owner/ — your own additions to VeloGuardOS

Anything you put here becomes part of every VeloGuardOS you build or update.
Every ISO build lays it out, and every `veloguard-update` deploys it the same
way as the rest of the system (`iso/install-tree.sh`). Commit it, and the next
update brings it to every machine: the sound switcher today, whatever comes next.

| put it in              | it lands in                            | for                                   |
|------------------------|----------------------------------------|---------------------------------------|
| `bin/NAME`             | `/usr/local/bin/NAME` (executable)     | scripts and programs (the sound switcher) |
| `applications/*.desktop` | `/usr/share/applications/`           | launcher entries (Albert, app grids)  |
| `hypr/*.lua`           | loaded by Hyprland after VeloGuard's defaults, before your `~/.config/hypr` | key bindings, autostart, window rules |
| `systemd-user/*.service` / `*.timer` | `/etc/systemd/user/` | user services (enable one in a `hypr/*.lua` with `systemctl --user enable --now …`, or by hand) |

A `hypr/*.lua` file uses the same Lua API as `desktop/defaults/hypr/`, e.g. a
key for the sound switcher:

```lua
hl.bind("SUPER + F8", hl.dsp.exec_cmd("sound-switcher"), { description = "Switch the sound output" })
```

Rules: one file per thing, a short comment at its top saying what it is, no
secrets (this repository is public). The guard's command checks apply to these
files like any others, and its integrity baseline covers them once installed.
