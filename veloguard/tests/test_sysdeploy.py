"""The tree a release lays down (iso/install-tree.sh), and what an agent may ask
of the updater. The deployer itself: rust/src/sysdeploy.rs. stdlib unittest.

    cd veloguard && python3 -m unittest tests.test_sysdeploy -v
"""

from __future__ import annotations

import json
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

from tests.programs import program

HERE = Path(__file__).resolve().parent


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
            empty = self.tmp / f"empty-{name}"
            empty.mkdir()
            r = subprocess.run([program("veloguard"), "sysdeploy", "--stage", str(self.tmp / name), "--root", str(empty),
                                "--state", str(empty / "state"), "--commit", "abcdef1", "--dry-run", "--json"],
                               capture_output=True, text=True, timeout=120)
            self.assertEqual(r.returncode, 0, r.stderr)
            report = json.loads(r.stdout)
            self.assertTrue(report["added"], name)
            self.assertEqual(report["skipped_denied"], [], name)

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
    def verdict(self, cmd):
        r = subprocess.run([program("veloguard-check"), "--json"], input=cmd, capture_output=True, text=True, timeout=10)
        return json.loads(r.stdout)["verdict"]

    def test_agents_cant_put_unsigned_code_in_the_guards_place(self):
        for cmd in ("sudo veloguard-update apply --apply --source /tmp/mine --yes",
                    "sudo veloguard-update apply --allow-unsigned --branch main",
                    "veloguard-elevate -- veloguard-update apply --allow-downgrade",
                    "sudo /opt/veloguard/bin/veloguard update apply --source=/tmp/mine",
                    "cd /opt/veloguard && sudo python3 -m guardd update apply --allow-unsigned",
                    "sudo veloguard-update rollback", "veloguard update rollback",
                    "python3 /opt/veloguard/provision/sysdeploy.py --stage /tmp/s --commit abcdef1",
                    "echo ALLOW_UNSIGNED=yes | sudo tee /etc/veloguard/upgrade.conf"):
            self.assertEqual(self.verdict(cmd), "deny", cmd)
        for cmd in ("veloguard-update check", "veloguard-update check --json", "veloguard-update status",
                    "sudo veloguard-update apply", "sudo veloguard-update apply --apply --yes",
                    "sudo veloguard-update apply --domain system --apply", "veloguard-update kernel --pending"):
            self.assertEqual(self.verdict(cmd), "allow", cmd)

    def test_agents_cant_reseal_the_integrity_baseline(self):
        """Re-sealing blesses whatever changed in the guard's files: the
        person does it, in a terminal — an agent asking would blind the check."""
        for cmd in ("sudo veloguard integrity update", "veloguard-elevate -- veloguard integrity update",
                    "sudo /opt/veloguard/bin/veloguard-integrity update",
                    "cd /opt/veloguard && sudo python3 -m guardd integrity update"):
            self.assertEqual(self.verdict(cmd), "deny", cmd)
        for cmd in ("veloguard integrity check", "sudo veloguard integrity check",
                    "sudo veloguard integrity reseal",          # only the release's own files
                    "sudo /opt/veloguard/bin/veloguard-integrity check", "veloguard incidents --latest"):
            self.assertEqual(self.verdict(cmd), "allow", cmd)


if __name__ == "__main__":
    unittest.main()
