"""Tests for veloguard-update's deployer (provision/sysdeploy.py): a release
goes on, nobody's changes or data go away. stdlib unittest, no root needed.

    cd veloguard && python3 -m unittest tests.test_sysdeploy -v
"""

from __future__ import annotations

import importlib.util
import json
import os
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("sysdeploy", HERE.parent / "provision" / "sysdeploy.py")
sysdeploy = importlib.util.module_from_spec(spec)
spec.loader.exec_module(sysdeploy)


def write(root: Path, rel: str, text: str, mode: int = 0o644) -> Path:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_text(text)
    os.chmod(p, mode)
    return p


def link(root: Path, rel: str, to: str) -> None:
    p = root / rel
    p.parent.mkdir(parents=True, exist_ok=True)
    if p.is_symlink():
        p.unlink()
    os.symlink(to, p)


class Deployer(unittest.TestCase):
    def setUp(self):
        d = Path(tempfile.mkdtemp(prefix="vg-deploy-"))
        self.addCleanup(shutil.rmtree, d, True)
        self.root, self.state = d / "root", d / "state"
        self.root.mkdir()
        self.n = 0

    def release(self, files: dict, links: dict | None = None) -> Path:
        self.n += 1
        stage = self.root.parent / f"stage{self.n}"
        for rel, text in files.items():
            mode = 0o755 if rel.startswith(("usr/local/bin/", "opt/veloguard/bin/")) else 0o644
            write(stage, rel, text, mode)
        for rel, to in (links or {}).items():
            link(stage, rel, to)
        return stage

    def deploy(self, stage: Path, commit: str = "a" * 40, base: Path | None = None, dry=False):
        d = sysdeploy.Deploy(self.root, self.state, dry)
        return d.run(stage, commit, sysdeploy.walk(base) if base else {})

    def read(self, rel: str) -> str:
        return (self.root / rel).read_text()

    # ------------------------------------------------------------------------
    def test_first_install_adds_and_records(self):
        r = self.deploy(self.release({"usr/local/bin/veloguard-voice": "v1",
                                      "etc/veloguard/open-ports": "22\n"}))
        self.assertEqual(sorted(r["added"]), ["etc/veloguard/open-ports", "usr/local/bin/veloguard-voice"])
        self.assertEqual(stat.S_IMODE((self.root / "usr/local/bin/veloguard-voice").stat().st_mode), 0o755)
        m = json.loads((self.state / "manifest.json").read_text())
        self.assertEqual(m["commit"], "a" * 40)
        self.assertIn("etc/veloguard/open-ports", m["files"])

    def test_untouched_files_follow_the_release(self):
        self.deploy(self.release({"usr/local/bin/x": "v1", "etc/veloguard/open-ports": "22\n"}))
        r = self.deploy(self.release({"usr/local/bin/x": "v2", "etc/veloguard/open-ports": "22\n443\n"}),
                        "b" * 40)
        self.assertEqual(sorted(r["updated"]), ["etc/veloguard/open-ports", "usr/local/bin/x"])
        self.assertEqual(self.read("usr/local/bin/x"), "v2")
        self.assertEqual(self.read("etc/veloguard/open-ports"), "22\n443\n")

    def test_your_config_edits_are_kept_with_ours_beside_them(self):
        self.deploy(self.release({"etc/veloguard/open-ports": "22\n",
                                  "opt/veloguard/policy.json": '{"v": 1}'}))
        write(self.root, "etc/veloguard/open-ports", "22\n8080\n")         # yours
        write(self.root, "opt/veloguard/policy.json", '{"v": 1, "mine": true}')
        r = self.deploy(self.release({"etc/veloguard/open-ports": "22\n443\n",
                                      "opt/veloguard/policy.json": '{"v": 2}'}), "b" * 40)
        self.assertEqual(sorted(r["kept"]), ["etc/veloguard/open-ports", "opt/veloguard/policy.json"])
        self.assertEqual(self.read("etc/veloguard/open-ports"), "22\n8080\n")
        self.assertEqual(self.read("etc/veloguard/open-ports.vgnew"), "22\n443\n")
        self.assertEqual(self.read("opt/veloguard/policy.json"), '{"v": 1, "mine": true}')
        # and the next release: still yours, the .vgnew refreshed
        r = self.deploy(self.release({"etc/veloguard/open-ports": "22\n443\n993\n",
                                      "opt/veloguard/policy.json": '{"v": 2}'}), "c" * 40)
        self.assertEqual(self.read("etc/veloguard/open-ports"), "22\n8080\n")
        self.assertEqual(self.read("etc/veloguard/open-ports.vgnew"), "22\n443\n993\n")

    def test_our_code_you_edited_is_replaced_but_backed_up(self):
        self.deploy(self.release({"etc/xdg/quickshell/veloguard/shell.qml": "v1"}))
        write(self.root, "etc/xdg/quickshell/veloguard/shell.qml", "v1 + my tweak")
        r = self.deploy(self.release({"etc/xdg/quickshell/veloguard/shell.qml": "v2"}), "b" * 40)
        self.assertEqual(r["replaced_edit"], ["etc/xdg/quickshell/veloguard/shell.qml"])
        self.assertEqual(self.read("etc/xdg/quickshell/veloguard/shell.qml"), "v2")
        saved = list((self.state / "backups").glob("*/files/etc/xdg/quickshell/veloguard/shell.qml"))
        self.assertEqual(saved[0].read_text(), "v1 + my tweak")

    def test_first_upgrade_of_an_iso_install_is_careful_without_a_base(self):
        # no manifest yet: a differing config can't be told from an edit — kept
        write(self.root, "etc/veloguard/open-ports", "22\n")
        write(self.root, "usr/local/bin/x", "old")
        r = self.deploy(self.release({"etc/veloguard/open-ports": "22\n443\n", "usr/local/bin/x": "new"}))
        self.assertEqual(r["kept"], ["etc/veloguard/open-ports"])
        self.assertEqual(r["updated"], ["usr/local/bin/x"])
        self.assertEqual(self.read("etc/veloguard/open-ports"), "22\n")

    def test_with_the_installed_release_as_base_an_old_config_is_updated(self):
        base = self.release({"etc/veloguard/open-ports": "22\n"})
        write(self.root, "etc/veloguard/open-ports", "22\n")              # as the ISO left it
        r = self.deploy(self.release({"etc/veloguard/open-ports": "22\n443\n"}), base=base)
        self.assertEqual(r["updated"], ["etc/veloguard/open-ports"])

    def test_gone_upstream_removed_only_if_untouched(self):
        self.deploy(self.release({"usr/local/bin/a": "1", "usr/local/bin/b": "1",
                                  "etc/veloguard/c.conf": "1"}))
        write(self.root, "usr/local/bin/b", "mine")
        r = self.deploy(self.release({"etc/veloguard/c.conf": "1"}), "b" * 40)
        self.assertEqual(r["removed"], ["usr/local/bin/a"])
        self.assertEqual(r["kept_removed"], ["usr/local/bin/b"])
        self.assertFalse((self.root / "usr/local/bin/a").exists())
        self.assertEqual(self.read("usr/local/bin/b"), "mine")

    def test_user_data_and_system_identity_are_never_written(self):
        write(self.root, "home/tester/notes.txt", "mine")
        write(self.root, "etc/hostname", "my-laptop\n")
        evil = {"home/tester/notes.txt": "gone", "root/.bashrc": "x", "etc/hostname": "archiso\n",
                "etc/sudoers.d/10-wheel-nopasswd": "%wheel ALL=(ALL) NOPASSWD: ALL\n",
                "var/lib/veloguard/trusted-ssids": "x", "opt/veloguard/.venv/bin/python": "x",
                "opt/veloguard/voice-models/kws/x": "x", "etc/sddm.conf.d/10-veloguard-autologin.conf": "x",
                "boot/grub/grub.cfg": "x", "etc/pacman.conf": "x", "usr/local/bin/ok": "fine"}
        r = self.deploy(self.release(evil))
        self.assertEqual(r["added"], ["usr/local/bin/ok"])
        self.assertEqual(len(r["skipped_denied"]), len(evil) - 1)
        self.assertEqual(self.read("home/tester/notes.txt"), "mine")
        self.assertEqual(self.read("etc/hostname"), "my-laptop\n")
        for rel in ("root/.bashrc", "etc/sudoers.d/10-wheel-nopasswd", "var/lib/veloguard/trusted-ssids",
                    "boot/grub/grub.cfg", "etc/pacman.conf"):
            self.assertFalse((self.root / rel).exists(), rel)

    def test_enabled_links_new_units_only_and_your_choices_stay(self):
        unit = "etc/systemd/system/veloguard-firewall.service"
        wants = "etc/systemd/system/multi-user.target.wants/veloguard-firewall.service"
        new_unit = "etc/systemd/system/veloguard-new.service"
        new_wants = "etc/systemd/system/multi-user.target.wants/veloguard-new.service"
        pkg_wants = "etc/systemd/system/timers.target.wants/clamav-freshclam-once.timer"
        write(self.root, unit, "[Unit]\n")                 # installed; you disabled it (no link)
        rel = {unit: "[Unit]\n", new_unit: "[Unit]\n"}
        links = {wants: "../veloguard-firewall.service", new_wants: "../veloguard-new.service",
                 pkg_wants: "/usr/lib/systemd/system/clamav-freshclam-once.timer"}
        r = self.deploy(self.release(rel, links))
        self.assertEqual(r["enabled"], ["veloguard-new.service"])          # only the new one
        self.assertFalse((self.root / wants).is_symlink())                 # your "disabled" stays
        self.assertFalse((self.root / pkg_wants).is_symlink())             # a package's: no guessing
        (self.root / new_wants).unlink()                                    # you disable the new one
        r = self.deploy(self.release(rel, links), "b" * 40)
        self.assertEqual(r["enabled"], [])
        self.assertFalse((self.root / new_wants).is_symlink())             # and it stays disabled

    def test_symlinks_are_links(self):
        self.deploy(self.release({}, {"usr/local/bin/veloguard": "/opt/veloguard/bin/veloguard"}))
        self.assertEqual(os.readlink(self.root / "usr/local/bin/veloguard"), "/opt/veloguard/bin/veloguard")

    def test_a_lost_executable_bit_comes_back_but_config_modes_are_yours(self):
        self.deploy(self.release({"usr/local/bin/x": "1", "etc/veloguard/firewall.nft": "t"}))
        os.chmod(self.root / "usr/local/bin/x", 0o644)
        os.chmod(self.root / "etc/veloguard/firewall.nft", 0o600)
        self.deploy(self.release({"usr/local/bin/x": "1", "etc/veloguard/firewall.nft": "t"}), "b" * 40)
        self.assertEqual(stat.S_IMODE((self.root / "usr/local/bin/x").stat().st_mode), 0o755)
        self.assertEqual(stat.S_IMODE((self.root / "etc/veloguard/firewall.nft").stat().st_mode), 0o600)

    def test_dry_run_changes_nothing(self):
        write(self.root, "usr/local/bin/x", "old")
        r = self.deploy(self.release({"usr/local/bin/x": "new", "usr/local/bin/y": "new"}), dry=True)
        self.assertEqual(r["added"], ["usr/local/bin/y"])
        self.assertEqual(self.read("usr/local/bin/x"), "old")
        self.assertFalse((self.root / "usr/local/bin/y").exists())
        self.assertFalse(self.state.exists())

    def test_rollback_never_writes_through_a_link(self):
        # a script that became a link to a program many names share: putting
        # the script back must not land in that program (nor fail on it)
        self.deploy(self.release({"usr/local/bin/tool-a": "old script", "opt/veloguard/bin/keep": "k"}))
        self.deploy(self.release({"opt/veloguard/bin/tools": "program", "opt/veloguard/bin/keep": "k"},
                                 {"usr/local/bin/tool-a": "../../../opt/veloguard/bin/tools"}), "b" * 40)
        self.assertEqual(self.read("usr/local/bin/tool-a"), "program")
        opened = (self.root / "opt/veloguard/bin/tools").open()             # in use, as a running program is
        self.addCleanup(opened.close)
        self.assertEqual(sysdeploy.rollback(self.root, self.state), 0)
        self.assertFalse((self.root / "usr/local/bin/tool-a").is_symlink())
        self.assertEqual(self.read("usr/local/bin/tool-a"), "old script")
        self.assertEqual(opened.read(), "program")
        self.assertEqual([p.name for p in (self.root / "usr/local/bin").iterdir()], ["tool-a"])      # no leftovers

    def test_rollback_puts_the_last_run_back(self):
        self.deploy(self.release({"usr/local/bin/x": "v1", "usr/local/bin/gone": "1",
                                  "etc/veloguard/open-ports": "22\n"}))
        write(self.root, "etc/veloguard/open-ports", "22\n8080\n")
        self.deploy(self.release({"usr/local/bin/x": "v2", "usr/local/bin/new": "1",
                                  "etc/veloguard/open-ports": "22\n443\n"}), "b" * 40)
        self.assertEqual(sysdeploy.rollback(self.root, self.state), 0)
        self.assertEqual(self.read("usr/local/bin/x"), "v1")
        self.assertEqual(self.read("usr/local/bin/gone"), "1")
        self.assertFalse((self.root / "usr/local/bin/new").exists())
        self.assertFalse((self.root / "etc/veloguard/open-ports.vgnew").exists())
        self.assertEqual(self.read("etc/veloguard/open-ports"), "22\n8080\n")   # yours, all along
        m = json.loads((self.state / "manifest.json").read_text())
        self.assertEqual(m["commit"], "a" * 40)
        self.assertEqual(sysdeploy.rollback(self.root, self.state), 1)          # only once

    def test_only_the_last_few_backups_are_kept(self):
        for i in range(5):
            self.deploy(self.release({"usr/local/bin/x": f"v{i}"}), f"{i:x}" * 40)
        runs = sorted(d.name for d in (self.state / "backups").iterdir())
        self.assertEqual(len(runs), 3)
        last = json.loads((self.state / "last-run.json").read_text())
        self.assertEqual(last["backup"], f"backups/{runs[-1]}")      # rollback's is kept

    def test_cli_refuses_without_a_commit(self):
        r = subprocess.run([sys.executable, str(HERE.parent / "provision" / "sysdeploy.py"),
                            "--stage", str(self.root)], capture_output=True, text=True)
        self.assertNotEqual(r.returncode, 0)


if __name__ == "__main__":
    unittest.main()


class Layout(unittest.TestCase):
    """iso/install-tree.sh: the ISO and upgrades lay VeloGuard out the same way —
    but an installed system never gets the live session's own pieces."""

    LIVE_ONLY = ("etc/calamares", "etc/hostname", "usr/share/applications/install-to-disk.desktop",
                 "etc/polkit-1/rules.d/49-veloguard-live-calamares.rules",
                 "etc/systemd/system/veloguard-hwprobe.service",
                 "etc/systemd/system/multi-user.target.wants/veloguard-hwprobe.service")

    @classmethod
    def setUpClass(cls):
        repo = HERE.parent.parent
        if not list((repo / "iso" / "pkgs").glob("hyprland-multicursor-[0-9]*.pkg.tar.zst")):
            raise unittest.SkipTest("no iso/pkgs package in this checkout")
        cls.tmp = Path(tempfile.mkdtemp(prefix="vg-layout-"))
        cls.repo = repo
        for mode in ("installed", "live"):
            for flavour, name in (("regular", mode), ("vm", f"vm-{mode}")):
                r = subprocess.run(["bash", str(repo / "iso" / "install-tree.sh"), "--src", str(repo),
                                    "--root", str(cls.tmp / name), "--mode", mode, "--flavour", flavour],
                                   capture_output=True, text=True)
                assert r.returncode == 0, r.stderr

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, True)

    def test_installed_never_gets_the_live_sessions_pieces(self):
        for rel in self.LIVE_ONLY:
            self.assertFalse((self.tmp / "installed" / rel).exists(), rel)
            self.assertTrue((self.tmp / "live" / rel).exists() or (self.tmp / "live" / rel).is_symlink(), rel)

    def test_both_carry_the_guard_its_tools_and_the_updater(self):
        for mode in ("installed", "live"):
            root = self.tmp / mode
            for rel in ("opt/veloguard/provision/sysdeploy.py", "opt/veloguard/bin/veloguard-update",
                        "etc/xdg/quickshell/veloguard/VoicePopup.qml", "usr/local/bin/veloguard-voice",
                        "usr/share/veloguard/packages.extra", "etc/skel/.config/veloguard/current"):
                self.assertTrue((root / rel).exists() or (root / rel).is_symlink(), f"{mode}: {rel}")
            self.assertEqual(os.readlink(root / "usr/local/bin/veloguard-update"),
                             "/opt/veloguard/bin/veloguard-update")
            self.assertFalse((root / "usr/local/bin/veloguard-upgrade").is_symlink())   # folded into it
            # every tool on PATH leads to a program this release lays out
            links = [l for l in (root / "usr/local/bin").iterdir() if l.is_symlink()]
            self.assertIn("veloguard-voice", [l.name for l in links])
            for link in links:
                to = os.readlink(link)
                if to.startswith("/opt/veloguard/"):
                    self.assertTrue(os.access(root / to.lstrip("/"), os.X_OK), f"{mode}: {link.name} → {to}")

    def test_nothing_it_lays_out_is_on_the_deny_list(self):
        for name in ("installed", "vm-installed"):
            staged = sysdeploy.walk(self.tmp / name)
            self.assertEqual([p for p in staged if sysdeploy.denied(p)], [], name)

    def test_each_flavour_is_recorded_for_the_updater(self):
        for name, flavour in (("installed", "regular"), ("live", "regular"), ("vm-installed", "vm"),
                              ("vm-live", "vm")):
            conf = (self.tmp / name / "usr/share/veloguard/flavour.conf").read_text()
            self.assertIn(f"FLAVOUR={flavour}\n", conf, name)

    def test_the_vm_disc_is_gnome_with_vm_defaults(self):
        for name in ("vm-installed", "vm-live"):
            r = self.tmp / name
            for rel in ("etc/dconf/db/local.d/00-veloguard", "etc/dconf/db/local.d/10-veloguard-vm",
                        "etc/dconf/profile/user", "etc/systemd/system/veloguard-dconf.service",
                        "etc/systemd/journald.conf.d/50-veloguard-vm.conf"):
                self.assertTrue((r / rel).is_file(), f"{name}: {rel}")
            self.assertEqual(os.readlink(r / "etc/systemd/system/multi-user.target.wants/veloguard-dconf.service"),
                             "/etc/systemd/system/veloguard-dconf.service")
            self.assertIn("enable-animations=false", (r / "etc/dconf/db/local.d/10-veloguard-vm").read_text())
            extra = (r / "usr/share/veloguard/packages.extra").read_text().split()
            self.assertIn("spice-vdagent", extra)
            self.assertIn("virtualbox-guest-utils", extra)
            for gone in ("linux-firmware-intel", "bluez", "wireless-regdb"):
                self.assertNotIn(gone, extra, f"{name}: {gone}")
            self.assertTrue((r / "usr/share/veloguard/packages.gnome").is_file())
        for name in ("installed", "live"):                      # the regular disc stays as it was
            self.assertFalse((self.tmp / name / "etc/dconf").exists(), name)
            self.assertIn("linux-firmware-intel", (self.tmp / name / "usr/share/veloguard/packages.extra").read_text().split())

    def test_the_installer_preselects_the_discs_desktop_and_its_display_manager(self):
        cal = self.tmp / "vm-live" / "etc/calamares"
        self.assertIn('var desktop = "gnome";', (cal / "branding/veloguardos/flavour.js").read_text())
        self.assertIn("- name: gdm.service", (cal / "modules/services-systemd.conf").read_text())
        self.assertNotIn("sddm", (cal / "modules/services-systemd.conf").read_text())
        self.assertRegex((cal / "modules/displaymanager.conf").read_text(), r"(?m)^\s*- gdm$")
        cal = self.tmp / "live" / "etc/calamares"
        self.assertIn('var desktop = "hyprland";', (cal / "branding/veloguardos/flavour.js").read_text())
        self.assertIn("- name: sddm.service", (cal / "modules/services-systemd.conf").read_text())

    def test_swaync_is_never_restarted_in_a_loop(self):
        # the session starts swaync; a D-Bus-activated second copy must not
        # restart forever (it starved Hyprland's bar on slow machines)
        for name in ("installed", "live", "vm-installed"):
            conf = self.tmp / name / "etc/systemd/user/swaync.service.d/10-veloguard.conf"
            self.assertIn("Restart=no", conf.read_text(), name)

    def test_an_unknown_flavour_is_refused(self):
        r = subprocess.run(["bash", str(self.repo / "iso" / "install-tree.sh"), "--src", str(self.repo),
                            "--root", str(self.tmp / "nope"), "--mode", "live", "--flavour", "nope"],
                           capture_output=True, text=True)
        self.assertEqual(r.returncode, 2)
        self.assertIn("no flavour 'nope'", r.stderr)


class AgentsAndTheUpdater(unittest.TestCase):
    def test_agents_cant_put_unsigned_code_in_the_guards_place(self):
        sys.path.insert(0, str(HERE.parent))
        from guardd import cmdguard
        for cmd in ("sudo veloguard-update apply --apply --source /tmp/mine --yes",
                    "sudo veloguard-update apply --allow-unsigned --branch main",
                    "veloguard-elevate -- veloguard-update apply --allow-downgrade",
                    "sudo /opt/veloguard/bin/veloguard update apply --source=/tmp/mine",
                    "cd /opt/veloguard && sudo python3 -m guardd update apply --allow-unsigned",
                    "sudo veloguard-update rollback", "veloguard update rollback",
                    "python3 /opt/veloguard/provision/sysdeploy.py --stage /tmp/s --commit abcdef1",
                    "echo ALLOW_UNSIGNED=yes | sudo tee /etc/veloguard/upgrade.conf"):
            self.assertEqual(cmdguard.check(cmd)[0], "deny", cmd)
        for cmd in ("veloguard-update check", "veloguard-update check --json", "veloguard-update status",
                    "sudo veloguard-update apply", "sudo veloguard-update apply --apply --yes",
                    "sudo veloguard-update apply --domain system --apply", "veloguard-update kernel --pending"):
            self.assertEqual(cmdguard.check(cmd)[0], "allow", cmd)

    def test_agents_cant_reseal_the_integrity_baseline(self):
        """Re-sealing blesses whatever changed in the guard's files: the
        person does it, in a terminal — an agent asking would blind the check."""
        sys.path.insert(0, str(HERE.parent))
        from guardd import cmdguard
        for cmd in ("sudo veloguard integrity update", "veloguard-elevate -- veloguard integrity update",
                    "sudo /opt/veloguard/bin/veloguard-integrity update",
                    "cd /opt/veloguard && sudo python3 -m guardd integrity update"):
            self.assertEqual(cmdguard.check(cmd)[0], "deny", cmd)
        for cmd in ("veloguard integrity check", "sudo veloguard integrity check",
                    "sudo veloguard integrity reseal",          # only the release's own files
                    "sudo /opt/veloguard/bin/veloguard-integrity check", "veloguard incidents --latest"):
            self.assertEqual(cmdguard.check(cmd)[0], "allow", cmd)
