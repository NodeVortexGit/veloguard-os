"""rust/prebuilt: the programs a release ships are built from its own source,
static, for both architectures; and the small tools behave. stdlib unittest."""
from __future__ import annotations

import json
import os
import re
import shutil
import struct
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

from tests.programs import REPO, program

PROGRAMS = {"veloguard", "veloguard-tools", "veloguard-check", "veloguard-integrity", "veloguard-mcp", "veloguard-hwplan", "veloguard-fleet",
            "veloguard-hook", "veloguard-elevate-root", "veloguard-voiced",
            # programs of their own because a polkit rule names them
            "veloguard-vpn", "veloguard-wifi-trust", "veloguard-arm-offline-update", "veloguard-session-switch"}


class Prebuilt(unittest.TestCase):
    def test_built_from_this_source_static_and_for_the_right_machine(self):
        want = subprocess.run(["bash", str(REPO / "rust/build-static.sh"), "--source-hash"], capture_output=True,
                              text=True, check=True).stdout.strip()
        self.assertRegex(want, r"^[0-9a-f]{64}$")
        for arch, machine in (("x86_64", 62), ("aarch64", 183)):
            with tempfile.TemporaryDirectory() as d:
                subprocess.run(["tar", "--zstd", "-xf", str(REPO / f"rust/prebuilt/{arch}.tar.zst"), "-C", d], check=True)
                self.assertEqual((Path(d) / "SOURCE").read_text().strip(), want,
                                 f"{arch}: stale — run rust/build-static.sh and commit rust/prebuilt")
                self.assertEqual({p.name for p in Path(d).iterdir()} - {"SOURCE", "LINKS"}, PROGRAMS)
                for p in PROGRAMS:
                    b = (Path(d) / p).read_bytes()
                    self.assertEqual((b[:4], struct.unpack_from("<H", b, 18)[0]), (b"\x7fELF", machine), p)
                    off, size, n = struct.unpack_from("<Q", b, 32)[0], *struct.unpack_from("<HH", b, 54)
                    kinds = [struct.unpack_from("<I", b, off + i * size)[0] for i in range(n)]
                    if p == "veloguard-voiced":             # (it loads the speech library: the one that can't be static)
                        glibc = {tuple(map(int, v.split(b"."))) for v in re.findall(rb"\0GLIBC_([0-9.]+)", b)}
                        self.assertTrue(3 in kinds and glibc and max(glibc) <= (2, 28), f"{p}: {max(glibc, default=None)}")
                    else:
                        self.assertNotIn(3, kinds, f"{p} wants a dynamic loader (PT_INTERP)")

    def test_a_release_lays_them_out_under_every_name(self):
        listed = subprocess.run([program("veloguard-tools"), "--links"], capture_output=True, text=True, check=True).stdout
        for arch in ("x86_64", "aarch64"):
            self.assertEqual(subprocess.run(["tar", "--zstd", "-xOf", str(REPO / f"rust/prebuilt/{arch}.tar.zst"), "./LINKS"],
                                            capture_output=True, text=True, check=True).stdout, listed)
        with tempfile.TemporaryDirectory() as d:
            subprocess.run(["bash", str(REPO / "iso/install-tree.sh"), "--src", str(REPO), "--root", d, "--mode", "installed"],
                           capture_output=True, check=True)
            for line in listed.splitlines():
                name, *links = line.split()
                real = Path(d) / "opt/veloguard/bin" / name
                self.assertTrue(name in PROGRAMS if not real.is_symlink() else os.readlink(real) == "veloguard-tools", name)
                for at in links:
                    self.assertEqual(os.readlink(d + at), f"/opt/veloguard/bin/{name}", at)


class HyprMigrate(unittest.TestCase):
    """An account from before Hyprland read only Lua."""

    def test_keeps_the_persons_settings_and_files(self):
        with tempfile.TemporaryDirectory() as d:
            h = Path(d) / ".config/hypr"; h.mkdir(parents=True)
            (h / "hyprland.conf").write_text("source = /usr/share/veloguard/desktop/hypr/envs.conf\nbind = SUPER, Z, exec, zed\n")
            (h / "input.conf").write_text("input {\n  kb_layout = us,bg\n}\nwindowrule = float, x\n")
            run = lambda: subprocess.run([program("veloguard-hypr-migrate"), "--dir", d, str(REPO / "desktop/skel/.config/hypr"),
                                          str(REPO / "desktop/defaults/hypr/legacy-skel")], capture_output=True, text=True, check=True).stdout
            self.assertIn("1 file(s) need a look", run())
            self.assertIn('kb_layout = "us,bg"', (h / "input.lua").read_text())
            self.assertIn("-- windowrule = float, x", (h / "input.lua").read_text())
            self.assertIn('hl.bind("SUPER + Z", hl.dsp.exec_cmd("zed"))', (h / "hyprland.lua").read_text())
            self.assertIn("kb_layout = us,bg", (h / "input.conf").read_text())        # the original stays
            self.assertIn("left alone", run())                                        # once


class KimiUsage(unittest.TestCase):
    """Against a stand-in Kimi Code with a local server of its own."""

    KIMI = r"""#!/usr/bin/env python3
import http.server, json, os, sys
port = int(sys.argv[sys.argv.index("--port") + 1])
assert sys.argv[1:3] == ["web", "--no-open"]
class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        ok = self.headers.get("Authorization") == "Bearer s3cret" and self.path == "/api/v1/oauth/usage"
        body = json.dumps(json.loads(os.environ["VG_REPLY"]) if ok else {}).encode()
        self.send_response(200 if ok else 401); self.end_headers(); self.wfile.write(body)
    def log_message(self, *a): pass
s = http.server.HTTPServer(("127.0.0.1", port), H)
open(os.environ["VG_PID"], "w").write(str(os.getpid()))
print("Kimi web\n  Token:   s3cret\n", flush=True); s.serve_forever()
"""

    def usage(self, reply):
        d = Path(tempfile.mkdtemp()); self.addCleanup(shutil.rmtree, d, True)
        (d / "kimi").write_text(self.KIMI); (d / "kimi").chmod(0o755)
        env = {"HOME": str(d), "PATH": f"{d}:/usr/bin:/bin", "VG_REPLY": json.dumps(reply), "VG_PID": str(d / "pid")}
        r = subprocess.run([program("veloguard-kimi-usage"), "--print"], capture_output=True, text=True, env=env, timeout=40)
        out = d / ".cache/veloguard/usage/kimi.json"
        self.assertEqual(oct(out.stat().st_mode & 0o777), "0o600")
        self.assertEqual(json.loads(r.stdout), json.loads(out.read_text()))
        pid = int((d / "pid").read_text())
        for _ in range(50):
            if not Path(f"/proc/{pid}").exists(): break
            time.sleep(0.05)
        self.assertFalse(Path(f"/proc/{pid}").exists(), "Kimi's server was left running")
        self.assertNotIn("s3cret", out.read_text())
        return json.loads(out.read_text())

    def test_the_quota(self):
        got = self.usage({"data": {"x": {"usages": {"limit5h": {"usedRatio": 0.4, "resetAt": "2026-12-30T20:00:00Z", "more": 1}}}}})
        self.assertEqual(got["usages"], {"limit5h": {"usedRatio": 0.4, "resetAt": "2026-12-30T20:00:00Z"}})

    def test_signed_out(self):
        got = self.usage({"data": {"kind": "error", "message": "Please login first"}})
        self.assertEqual((got["error"], got["auth"]), ("not signed in — run: kimi login", True))


class AiUsage(unittest.TestCase):
    def test_counts_each_response_once_and_only_today(self):
        with tempfile.TemporaryDirectory() as d:
            now = time.time()
            iso = lambda t: time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(t))
            use = lambda i, o: {"usage": {"input_tokens": i, "output_tokens": o}}
            rows = [{"timestamp": iso(now), "requestId": "r1", "message": {"id": "m1", **use(100, 20)}}] * 2
            rows += [{"timestamp": iso(now - 30 * 3600), "requestId": "r0", "message": {"id": "m0", **use(9999, 9)}}]
            p = Path(d) / ".claude/projects/x/s.jsonl"; p.parent.mkdir(parents=True)
            p.write_text("\n".join(map(json.dumps, rows)) + "\n{half a line")
            env = {"HOME": d, "PATH": "/usr/bin:/bin"}
            out = json.loads(subprocess.run([program("veloguard-ai-usage"), "--json"], capture_output=True, text=True, env=env, check=True).stdout)
            claude = next(r for r in out if r["name"] == "claude-code")
            self.assertEqual((claude["input"], claude["output"], claude["total"]), (100, 20, 120))
            bar = json.loads(subprocess.run([program("veloguard-ai-usage"), "--waybar"], capture_output=True, text=True, env=env, check=True).stdout)
            self.assertEqual(set(bar), {"text", "tooltip", "class"})


if __name__ == "__main__":
    unittest.main()
