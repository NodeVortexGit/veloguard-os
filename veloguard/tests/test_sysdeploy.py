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

    # files where a desktop's own go, which are some package's on a real system
    PACKAGES_OWN = ("etc/xdg/systemd/a-package", "etc/skel/.bashrc", "usr/share/applications/a-package.desktop",
                    "usr/share/backgrounds/a-package")

    @classmethod
    def setUpClass(cls):
        repo = HERE.parent.parent
        if not list((repo / "iso" / "pkgs").glob("hyprland-multicursor-[0-9]*.pkg.tar.zst")):
            raise unittest.SkipTest("no iso/pkgs package in this checkout")
        cls.tmp = Path(tempfile.mkdtemp(prefix="vg-layout-"))
        cls.repo = repo
        for name, mode, flavour in (("installed", "installed", "regular"), ("live", "live", "regular"),
                                    ("vm-installed", "installed", "vm"), ("vm-live", "live", "vm"),
                                    ("gaming-installed", "installed", "gaming"), ("theater-installed", "installed", "theater"),
                                    ("arm-installed", "installed", "regular")):
            r = subprocess.run(["bash", str(repo / "iso" / "install-tree.sh"), "--src", str(repo),
                                "--root", str(cls.tmp / name), "--mode", mode, "--flavour", flavour],
                               capture_output=True, text=True,
                               env={**os.environ, "VELOGUARD_ARCH": "aarch64" if name.startswith("arm-") else "x86_64"})
            assert r.returncode == 0, r.stderr
        # the server (a Pi's card image): laid into a root that has the packages'
        # own files already, as iso/build-pi.sh does it
        for rel in cls.PACKAGES_OWN:
            own = cls.tmp / "server-installed" / rel
            own.parent.mkdir(parents=True, exist_ok=True)
            own.write_text("a package's\n")
        r = subprocess.run(["bash", str(repo / "iso" / "install-tree.sh"), "--src", str(repo), "--root",
                            str(cls.tmp / "server-installed"), "--mode", "installed", "--flavour", "server"],
                           capture_output=True, text=True, env={**os.environ, "VELOGUARD_ARCH": "aarch64"})
        assert r.returncode == 0, r.stderr

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, True)

    def test_installed_never_gets_the_live_sessions_pieces(self):
        for rel in self.LIVE_ONLY:
            self.assertFalse((self.tmp / "installed" / rel).exists(), rel)
            self.assertTrue((self.tmp / "live" / rel).exists() or (self.tmp / "live" / rel).is_symlink(), rel)

    def test_both_carry_the_guard_its_tools_and_the_updater(self):
        for mode in ("installed", "live", "arm-installed"):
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

    def test_ours_stand_in_only_where_the_real_one_is_for_x86(self):
        # our Albert is an x86_64 package, and Arch's Tor launcher fetches the x86_64
        # browser: on ARM the launcher's keys and the Tor Browser did nothing
        for name, ours in (("albert", "veloguard-albert"), ("torbrowser-launcher", "veloguard-tor-browser")):
            for tree in ("installed", "live", "vm-installed", "server-installed"):
                self.assertFalse((self.tmp / tree / "usr/local/bin" / name).is_symlink(), f"{tree}: {name}")
            self.assertEqual(os.readlink(self.tmp / "arm-installed/usr/local/bin" / name), f"/opt/veloguard/bin/{ours}")

    def test_nothing_it_lays_out_is_on_the_deny_list(self):
        for name in ("installed", "vm-installed", "server-installed"):
            empty = self.tmp / f"empty-{name}"
            empty.mkdir()
            r = subprocess.run([program("veloguard"), "sysdeploy", "--stage", str(self.tmp / name), "--root", str(empty),
                                "--state", str(empty / "state"), "--commit", "abcdef1", "--dry-run", "--json"],
                               capture_output=True, text=True, timeout=120)
            self.assertEqual(r.returncode, 0, r.stderr)
            report = json.loads(r.stdout)
            self.assertTrue(report["added"], name)
            # (the server image's initramfs settings: an update never writes a machine's)
            own = ["etc/mkinitcpio.conf.d/10-veloguard.conf"] if name == "server-installed" else []
            self.assertEqual(report["skipped_denied"], own, name)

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

    def test_the_way_back_from_the_desktop_is_only_where_one_started_elsewhere(self):
        for name, back in (("installed", []), ("live", []), ("vm-installed", []),
                           ("gaming-installed", ["veloguard-return-to-gaming.desktop"]),
                           ("theater-installed", ["veloguard-return-to-tv.desktop"])):
            entries = (self.tmp / name / "usr/share/applications").glob("veloguard-return-to-*")
            self.assertEqual([e.name for e in entries], back, name)

    def test_the_server_has_no_desktop_and_keeps_the_guard(self):
        r = self.tmp / "server-installed"
        here = lambda rel: (r / rel).exists() or (r / rel).is_symlink()
        for rel in ("opt/Bulgarian_Mode", "usr/share/veloguard/repo", "usr/share/veloguard/desktop",
                    "usr/share/veloguard/themes", "usr/share/veloguard/packages.desktop",
                    "usr/share/veloguard/packages.gnome", "usr/share/veloguard/owner", "usr/share/gnome-shell",
                    "usr/share/sddm", "usr/share/wayland-sessions", "usr/share/pixmaps", "etc/skel/.config",
                    "etc/sddm.conf.d", "etc/xdg/quickshell", "etc/xdg/autostart", "etc/systemd/user/swaync.service.d",
                    "etc/systemd/user/blueman-applet.service", "etc/systemd/system/cups.service.d",
                    "etc/systemd/system/proton.VPN.service.d", "etc/pacman.d/hooks/90-veloguard-hyprland-lua.hook",
                    "etc/pacman.d/hooks/zz-veloguard-fc-cache.hook", "usr/share/applications/bulgarian-mode.desktop",
                    "etc/polkit-1/rules.d/49-veloguard-session-switch.rules", "etc/calamares",
                    "etc/systemd/system/veloguard-hwprobe.service"):
            self.assertFalse(here(rel), rel)
        for rel in self.PACKAGES_OWN:
            self.assertEqual((r / rel).read_text(), "a package's\n", rel)
        for rel in ("opt/veloguard/bin/veloguard", "usr/share/veloguard/hardware", "usr/share/veloguard/agents",
                    "usr/local/bin/veloguard-update", "usr/local/bin/veloguard-wifi-trust", "etc/veloguard/firewall.nft",
                    "etc/sysctl.d/90-veloguard-hardening.conf", "etc/NetworkManager/conf.d/90-veloguard-privacy.conf",
                    "etc/systemd/system/veloguard-integrity.timer", "etc/systemd/system/veloguard-update.timer",
                    "etc/systemd/system/multi-user.target.wants/veloguard-firewall.service",
                    "etc/systemd/system/multi-user.target.wants/veloguard-honeypot.service"):
            self.assertTrue(here(rel), rel)
        conf = (r / "usr/share/veloguard/flavour.conf").read_text()
        for line in ("FLAVOUR=server\n", "IMAGE=raspberrypi\n", "DESKTOP=none\n"):
            self.assertIn(line, conf)

    def test_the_servers_package_list_is_its_whole_list(self):
        listed = (self.tmp / "server-installed/usr/share/veloguard/packages.extra").read_text()
        self.assertEqual(listed, (self.repo / "iso/flavours/server/packages.list").read_text())
        names = [l.split("#")[0].strip() for l in listed.splitlines()]
        for need in ("base", "linux-rpi", "archlinuxarm-keyring", "networkmanager", "openssh", "nftables", "docker"):
            self.assertIn(need, names)
        for never in ("linux", "hyprland", "gtk4", "grub"):
            self.assertNotIn(never, names)

    def test_the_servers_first_start_and_network(self):
        r = self.tmp / "server-installed"
        unit = (r / "etc/systemd/system/veloguard-server-setup.service").read_text()
        for line in ("ConditionPathExists=!/var/lib/veloguard/server-ready", "Before=getty@tty1.service",
                     "ExecStart=/usr/local/bin/veloguard-server-setup", "TimeoutStartSec=infinity"):
            self.assertIn(line + "\n", unit)
        tools = (self.repo / "rust/tools/src/provision/mod.rs").read_text()
        self.assertIn('links: &["/usr/local/bin/veloguard-server-setup"]', tools)
        self.assertIn("MulticastDNS=yes", (r / "etc/systemd/resolved.conf.d/95-veloguard-server.conf").read_text())
        self.assertNotIn("autodetect ", (r / "etc/mkinitcpio.conf.d/10-veloguard.conf").read_text())
        ha = (r / "etc/systemd/system/veloguard-home-assistant.service").read_text()
        self.assertNotIn("--privileged", ha)
        self.assertIn("--network host", ha)
        self.assertFalse((r / "etc/systemd/system/multi-user.target.wants/veloguard-home-assistant.service").is_symlink())
        template = (self.repo / "iso/flavours/server/boot/veloguard.txt").read_text()
        keys = [l.split("=")[0].strip() for l in template.splitlines() if "=" in l and not l.startswith("#")]
        setup = (self.repo / "rust/tools/src/provision/server_setup.rs").read_text()
        for key in keys:
            self.assertIn(f'("{key}", ', setup, key)
        self.assertEqual(len(keys), 13)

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
