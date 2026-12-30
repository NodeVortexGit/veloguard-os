#!/usr/bin/env python3
"""sysdeploy — put a staged VeloGuard release onto a system without losing
anyone's changes. veloguard-update stages the release (iso/install-tree.sh
--mode installed) and hands it here — this script from the release itself,
so its command line is a contract: an older updater calls a newer copy. The rules, pacman-style:

  a new file                                  installed
  unchanged since VeloGuard put it there      replaced
  a config file you edited (/etc, the guard's config.json and policy.json)
                                              kept exactly as you have it; the
                                              new one lands beside it as
                                              <file>.vgnew, to merge when you like
  VeloGuard's own code you edited (scripts, the pop-up, units…)
                                              replaced — your copy is in the backup
  gone from the new release                   removed if untouched, else kept
  a unit's "enabled" link                     made only for a unit that is new
                                              to this system; never removed
                                              (what you enabled or disabled stays)

Never written, whatever a staged tree holds: /home, /root, the guard's state
(/var/lib/veloguard), the AI venv, the voice models, the driver depot, the
hostname, sudoers, the display manager's config, the bootloader, pacman's
own config and database. Everything replaced or removed is backed up first;
`--rollback` puts the last run back.

  sysdeploy.py --stage DIR --root / --state /var/lib/veloguard/upgrade --commit SHA
               [--base DIR] [--dry-run] [--json]
  sysdeploy.py --rollback --root / --state /var/lib/veloguard/upgrade
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import stat
import sys
import time
from pathlib import Path

# never touched, whatever a staged tree holds (relative to the root)
DENY = ("home/", "root/", "var/lib/veloguard/", "var/lib/pacman/", "var/log/",
        "opt/veloguard/.venv/", "opt/veloguard/voice-models/", "opt/veloguard/drivers/",
        "etc/hostname", "etc/hosts", "etc/sudoers", "etc/sddm.conf", "etc/gdm/",
        "etc/lightdm/", "etc/calamares/", "etc/pacman.conf", "etc/pacman.d/mirrorlist",
        "etc/pacman.d/gnupg/", "etc/fstab", "etc/crypttab", "etc/passwd", "etc/shadow",
        "etc/group", "etc/gshadow", "etc/machine-id", "etc/localtime", "etc/locale.conf",
        "etc/vconsole.conf", "etc/mkinitcpio", "etc/default/grub", "etc/os-release",
        "boot/", "efi/", "dev/", "proc/", "sys/", "run/", "tmp/", "usr/lib/", "usr/bin/",
        "usr/sbin/", "usr/include/", "var/cache/pacman/")

# config files: an edit is kept (.vgnew beside it), pacman's backup=() rule
CONFIG_FILES = ("opt/veloguard/config.json", "opt/veloguard/policy.json")
# under /etc, everything is config EXCEPT VeloGuard's own machinery:
MANAGED_ETC = ("etc/xdg/quickshell/", "etc/xdg/autostart/veloguard-", "etc/systemd/system/",
               "etc/systemd/user/", "etc/pacman.d/hooks/", "etc/NetworkManager/dispatcher.d/",
               "etc/skel/")
ENABLE_LINK = re.compile(r"^etc/systemd/(system|user)/[^/]+\.(wants|requires)/([^/]+)$")


def denied(p: str) -> bool:
    return any(p == d.rstrip("/") or p.startswith(d) for d in DENY)


def is_config(p: str) -> bool:
    if p in CONFIG_FILES:
        return True
    return p.startswith("etc/") and not p.startswith(MANAGED_ETC)


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(1 << 16), b""):
            h.update(chunk)
    return h.hexdigest()


def describe(path: Path) -> dict | None:
    """What's at `path`: {"t": "f", "h", "m"} | {"t": "l", "to"} | {"t": "d"} | None."""
    try:
        st = path.lstat()
    except FileNotFoundError:
        return None
    if stat.S_ISLNK(st.st_mode):
        return {"t": "l", "to": os.readlink(path)}
    if stat.S_ISREG(st.st_mode):
        return {"t": "f", "h": sha256(path), "m": oct(stat.S_IMODE(st.st_mode))}
    if stat.S_ISDIR(st.st_mode):
        return {"t": "d"}
    return {"t": "?"}


def same(a: dict | None, b: dict | None) -> bool:
    """Same content (a file's mode is the release's business, not an edit)."""
    if a is None or b is None:
        return a is b
    if a["t"] != b["t"]:
        return False
    if a["t"] == "f":
        return a["h"] == b["h"]
    if a["t"] == "l":
        return a["to"] == b["to"]
    return True


def walk(stage: Path) -> dict[str, dict]:
    out = {}
    for dirpath, dirnames, filenames in os.walk(stage):
        d = Path(dirpath)
        for name in filenames + [n for n in dirnames if (d / n).is_symlink()]:
            p = d / name
            rel = p.relative_to(stage).as_posix()
            e = describe(p)
            if e and e["t"] in ("f", "l"):
                out[rel] = e
        dirnames[:] = [n for n in dirnames if not (d / n).is_symlink()]
    return out


class Deploy:
    def __init__(self, root: Path, state: Path, dry: bool):
        self.root, self.state, self.dry = root, state, dry
        now = time.time()                                  # sortable, unique per run
        self.stamp = time.strftime("%Y%m%dT%H%M%S", time.localtime(now)) + f".{int(now * 1e6) % 1000000:06d}"
        self.backup = state / "backups" / self.stamp
        self.actions: list[dict] = []
        self.report: dict[str, list] = {k: [] for k in
                                        ("added", "updated", "kept", "replaced_edit", "removed",
                                         "kept_removed", "enabled", "skipped_denied")}

    # --- writes (all go through here; nothing happens in a dry run) -----------
    def _save_backup(self, rel: str) -> None:
        src = self.root / rel
        dst = self.backup / "files" / rel
        dst.parent.mkdir(parents=True, exist_ok=True)
        if src.is_symlink():
            os.symlink(os.readlink(src), dst)
        else:
            shutil.copy2(src, dst)

    def _put(self, rel: str, staged: Path, entry: dict, dest: str | None = None) -> None:
        target = self.root / (dest or rel)
        if target.is_dir() and not target.is_symlink():
            raise OSError(f"{target} is a directory")
        target.parent.mkdir(parents=True, exist_ok=True)
        tmp = target.with_name(f".{target.name}.vg-{os.getpid()}")
        if entry["t"] == "l":
            os.symlink(entry["to"], tmp)
        else:
            shutil.copyfile(staged, tmp)
            os.chmod(tmp, int(entry["m"], 8) & 0o777)      # never setuid/setgid
        if os.geteuid() == 0:
            os.lchown(tmp, 0, 0)
        os.replace(tmp, target)

    def _remove(self, rel: str) -> None:
        (self.root / rel).unlink()

    # --- the plan -------------------------------------------------------------
    def run(self, stage: Path, commit: str, base: dict[str, dict]) -> dict:
        prev = self._load(self.state / "manifest.json") or {}
        known = prev.get("files", {})
        first = not known
        staged = walk(stage)
        # which unit files exist before we touch anything (for "enabled" links)
        units_before = {p for p in staged if p.startswith("etc/systemd/") and (self.root / p).exists()}
        if not self.dry:
            self.backup.mkdir(parents=True, exist_ok=True)
            if prev:
                (self.backup / "manifest.json").write_text(json.dumps(prev))

        for rel in sorted(staged):
            new = staged[rel]
            if denied(rel):
                self.report["skipped_denied"].append(rel)
                continue
            cur = describe(self.root / rel)
            m = ENABLE_LINK.match(rel)
            if m:
                self._enable_link(rel, m, new, cur, stage, known, first, units_before)
                continue
            if same(cur, new):
                # (a script that lost its +x gets it back; your config's mode is yours)
                if new["t"] == "f" and cur.get("m") != new["m"] and not is_config(rel) and not self.dry:
                    os.chmod(self.root / rel, int(new["m"], 8) & 0o777)
                continue
            if cur is None:
                self._act("add", rel, stage, new)
                self.report["added"].append(rel)
                continue
            if cur["t"] == "d":
                self.report["kept"].append(f"{rel} (a directory is there)")
                continue
            was = known.get(rel) or base.get(rel)
            if was is not None and same(cur, was):         # untouched since we put it there
                self._act("replace", rel, stage, new)
                self.report["updated"].append(rel)
            elif is_config(rel):                           # yours: keep it, ours beside it
                self._act("vgnew", rel, stage, new)
                self.report["kept"].append(rel)
            else:                                          # our code: replace, yours backed up
                self._act("replace", rel, stage, new)
                self.report["replaced_edit" if was is not None else "updated"].append(rel)

        # gone from the release: what we put there and nobody changed
        gone_from = known if known else base
        for rel in sorted(set(gone_from) - set(staged)):
            if denied(rel) or ENABLE_LINK.match(rel):
                continue
            cur = describe(self.root / rel)
            if cur is None:
                continue
            if same(cur, gone_from[rel]):
                self._act("remove", rel, stage, None)
                self.report["removed"].append(rel)
            else:
                self.report["kept_removed"].append(rel)

        manifest = {"commit": commit, "time": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
                    "files": {r: e for r, e in staged.items() if not denied(r)}}
        if not self.dry:
            self._write(self.state / "manifest.json", manifest)
            self._write(self.state / "last-run.json", {
                "commit": commit, "previous": prev.get("commit"), "time": manifest["time"],
                "backup": str(self.backup.relative_to(self.state)), "actions": self.actions})
            self._prune(keep=3)
        return self.report

    def _prune(self, keep: int) -> None:
        """Our own backups: the last few runs (rollback uses the latest)."""
        runs = sorted(d for d in (self.state / "backups").iterdir() if d.is_dir())
        for old in runs[:-keep]:
            shutil.rmtree(old, ignore_errors=True)

    def _enable_link(self, rel, m, new, cur, stage, known, first, units_before) -> None:
        """Enable a unit only when it's new to this system; never undo a choice."""
        if cur is not None or rel in known:
            return
        unit = m.group(3)
        ours = f"etc/systemd/{m.group(1)}/{unit}"
        if ours in units_before:                       # it was here: its state is the owner's
            return
        if not (stage / ours).exists() and first:      # a package's unit, first run: don't guess
            return
        self._act("add", rel, stage, new)
        self.report["enabled"].append(unit)

    def _act(self, op: str, rel: str, stage: Path, new: dict | None) -> None:
        self.actions.append({"op": op, "path": rel, "new": new})
        if self.dry:
            return
        if op in ("replace", "remove"):
            self._save_backup(rel)
        if op in ("add", "replace"):
            self._put(rel, stage / rel, new)
        elif op == "vgnew":
            self._put(rel, stage / rel, new, dest=rel + ".vgnew")
        elif op == "remove":
            self._remove(rel)

    @staticmethod
    def _load(path: Path) -> dict | None:
        try:
            return json.loads(path.read_text())
        except (OSError, ValueError):
            return None

    @staticmethod
    def _write(path: Path, data: dict) -> None:
        path.parent.mkdir(parents=True, exist_ok=True)
        tmp = path.with_name(path.name + ".tmp")
        tmp.write_text(json.dumps(data, indent=1, sort_keys=True))
        os.replace(tmp, path)


def rollback(root: Path, state: Path) -> int:
    run = Deploy._load(state / "last-run.json")
    if not run:
        print("nothing to roll back (no upgrade recorded, or it was already rolled back)")
        return 1
    backup = state / run["backup"]
    undone, skipped = 0, []
    for a in reversed(run["actions"]):
        rel, op = a["path"], a["op"]
        target = root / rel
        cur = describe(target)
        if op == "add":
            if same(cur, a["new"]):
                target.unlink()
                undone += 1
            elif cur is not None:
                skipped.append(f"{rel} (changed since)")
        elif op == "vgnew":
            v = Path(str(target) + ".vgnew")
            if same(describe(v), a["new"]):
                v.unlink()
                undone += 1
        elif op in ("replace", "remove"):
            if op == "replace" and not same(cur, a["new"]):
                skipped.append(f"{rel} (changed since)")
                continue
            if op == "remove" and cur is not None:
                skipped.append(f"{rel} (something is there now)")
                continue
            saved = backup / "files" / rel
            target.parent.mkdir(parents=True, exist_ok=True)
            # beside it, then moved over it: never written THROUGH the target —
            # where the release put a link (a tool that became a link to
            # veloguard-tools), that would overwrite what the link points to
            tmp = target.with_name(f".{target.name}.vg-{os.getpid()}")
            if saved.is_symlink():
                os.symlink(os.readlink(saved), tmp)
            else:
                shutil.copy2(saved, tmp)
            if os.geteuid() == 0:
                st = saved.lstat()
                os.lchown(tmp, st.st_uid, st.st_gid)
            os.replace(tmp, target)
            undone += 1
    prev_manifest = backup / "manifest.json"
    if prev_manifest.exists():
        shutil.copy2(prev_manifest, state / "manifest.json")
    else:
        (state / "manifest.json").unlink(missing_ok=True)
    os.replace(state / "last-run.json", state / f"rolled-back-{time.strftime('%Y%m%dT%H%M%S')}.json")
    print(f"rolled back {undone} change(s) from the upgrade to {run['commit'][:12]}")
    for s in skipped:
        print(f"  left as it is: {s}")
    return 0


def main(argv: list[str]) -> int:
    ap = argparse.ArgumentParser(prog="sysdeploy.py", description=__doc__.split("\n\n")[0])
    ap.add_argument("--stage", type=Path)
    ap.add_argument("--root", type=Path, default=Path("/"))
    ap.add_argument("--state", type=Path, default=Path("/var/lib/veloguard/upgrade"))
    ap.add_argument("--commit", default="")
    ap.add_argument("--base", type=Path, help="the release the system was installed from, staged "
                    "(tells edits from old versions on a first upgrade)")
    ap.add_argument("--dry-run", action="store_true")
    ap.add_argument("--json", action="store_true")
    ap.add_argument("--rollback", action="store_true")
    a = ap.parse_args(argv)
    if a.rollback:
        return rollback(a.root, a.state)
    if not a.stage or not a.stage.is_dir() or not re.fullmatch(r"[0-9a-f]{7,64}", a.commit):
        ap.error("--stage DIR and --commit SHA are required")
    base = walk(a.base) if a.base and a.base.is_dir() else {}
    d = Deploy(a.root, a.state, a.dry_run)
    report = d.run(a.stage, a.commit, base)
    if a.json:
        print(json.dumps(report))
        return 0
    words = {"added": "new", "updated": "updated", "kept": "kept your edits (new version beside "
             "it as .vgnew)", "replaced_edit": "replaced your edit (your copy is in the backup)",
             "removed": "removed (gone from the release)", "kept_removed": "gone from the release "
             "but you changed it — kept", "enabled": "enabled (new units)", "skipped_denied":
             "refused (never touched by updates)"}
    print(("[dry run] " if a.dry_run else "") + ", ".join(
        f"{len(v)} {k}" for k, v in (("new", report["added"]), ("updated", report["updated"]),
                                     ("kept", report["kept"]), ("removed", report["removed"]))))
    for k in ("kept", "replaced_edit", "kept_removed", "enabled", "removed", "skipped_denied"):
        if report[k]:
            print(f"  {words[k]}:")
            for p in report[k][:40]:
                print(f"    /{p}" if not p.endswith(")") and k != "enabled" else f"    {p}")
            if len(report[k]) > 40:
                print(f"    … and {len(report[k]) - 40} more")
    if not a.dry_run:
        print(f"  backup: {d.backup}")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
