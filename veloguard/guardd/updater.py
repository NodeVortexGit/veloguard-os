"""Built-in updater — VeloGuard from its signed release, Arch underneath, and
the kernel, without touching anyone's data.

Three streams:
  veloguard — our userspace (guard, desktop, scripts, units): the git COMMIT a
              SIGNED release manifest names, laid out by its own
              iso/install-tree.sh (the script the ISO is built with, so an
              updated system matches a fresh install) and put on the system by
              its own provision/sysdeploy.py — your edits kept, everything it
              replaces backed up, `rollback` puts the last update back.
  system    — Arch underneath: pacman -Syu, with the release's own packages
              (iso/pkgs) as a repository for that one transaction.
  kernel    — linux-veloguard: a signed prebuilt package staged for the next
              reboot (or, in a kernel tree, re-merged from source).

NON-NEGOTIABLE: every 'veloguard' update is verified against a PINNED public key
before anything touches disk. Unsigned or tampered → refused. The updater fails
CLOSED (missing key / missing openssl / bad signature all mean "do not apply").
An updater that skips this is a malware-delivery service, not a guard. Only the
machine's owner can opt out — a development machine following a branch, or a
checkout of its own — on the command line or in /etc/veloguard/upgrade.conf.

Agent-friendly: `check()` is read-only and JSON-able, so an external "keep it
updated" agent can poll, decide, and call apply (which re-verifies + audits).
"""

from __future__ import annotations

import contextlib
import fcntl
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
from dataclasses import dataclass, field
from pathlib import Path

from . import audit, integrity

VELOGUARD_DIR = Path(__file__).resolve().parent.parent
KERNEL_TREE = VELOGUARD_DIR.parent
VERSION_FILE = VELOGUARD_DIR / "VERSION"
PUBKEY = VELOGUARD_DIR / "keys" / "veloguard-release.pem"
DEFAULT_MANIFEST = "https://raw.githubusercontent.com/NodeVortexGit/veloguard-os/main/manifest.json"

# Prebuilt-kernel offline updates (Fedora-style: download in the background,
# apply on reboot). The staged package lives here; systemd enters
# system-update.target on the next boot iff SYSTEM_UPDATE_FLAG exists.
KERNEL_STAGE = Path("/var/lib/veloguard/staged-kernel")
SYSTEM_UPDATE_FLAG = Path("/system-update")

# VeloGuard itself: its repository, the owner's settings for it
# (/etc/veloguard/upgrade.conf: REPO_URL=, BRANCH=, ALLOW_UNSIGNED=yes|no), and
# where an update keeps what it knows.
REPO_URL = "https://github.com/NodeVortexGit/veloguard-os"
UPGRADE_CONF = Path("/etc/veloguard/upgrade.conf")
UPGRADE_STATE = Path("/var/lib/veloguard/upgrade")    # what's deployed, backups, the last run
UPGRADE_CACHE = Path("/var/cache/veloguard/upgrade")   # the repository, the release in flight
BUILD_STAMP = Path("/etc/veloguard-build")             # the ISO's: build date, then its commit
PACKAGE_LISTS = Path("/usr/share/veloguard")           # the package lists of the installed release
PACMAN_CONF = Path("/etc/pacman.conf")
PACMAN_LOCAL_DB = Path("/var/lib/pacman/local")
ROOT = Path("/")
LOCK = Path("/run/veloguard-update.lock")
SELF_BUILT = ("hyprland-multicursor", "albert")         # iso/pkgs-src: built by us, not by Arch
COMPILED_HELPERS = ("veloguard-check", "veloguard-integrity", "veloguard-mcp-rs", "veloguard-ask")
_SHA_RE = re.compile(r"[0-9a-f]{40}")
_URL_RE = re.compile(r"(https://|file:///|/)[A-Za-z0-9._~:/@%+-]+")
_BRANCH_RE = re.compile(r"[A-Za-z0-9._/-]+")


class UpdateError(Exception):
    pass


class NotOffered(UpdateError):
    """Nothing to install for this stream — no release key pinned yet, or the
    signed manifest names nothing for it. Not a failure."""


# --- versions --------------------------------------------------------------

def local_veloguard_version() -> str:
    try:
        return VERSION_FILE.read_text().strip()
    except OSError:
        return "0.0.0"


KERNEL_PKG = "linux-veloguard"
KERNEL_SUFFIX = "-veloguard"          # CONFIG_LOCALVERSION in the fragments
_PKG_FILE_RE = re.compile(r"^[A-Za-z0-9@._+-]+\.pkg\.tar\.zst$")


def _norm_kver(v: str) -> str:
    """'7.2.0' → '7.2' (mainline tag v7.2 is pkgver 7.2); '7.2.11' stays."""
    parts = v.split(".")
    if len(parts) == 3 and parts[2] == "0":
        parts = parts[:2]
    return ".".join(parts)


def local_kernel_version() -> str:
    """Version of the VeloGuardOS kernel on THIS machine, comparable to the
    manifest's kernel.version (the pkgver, e.g. '7.2.11'):
      1. the installed linux-veloguard package (what the next boot runs),
      2. else the running kernel if it is ours (uname -r = 7.2.11-veloguard),
      3. else a kernel source tree we live in (developer layout),
      4. else 'none' — stock Arch kernel only, nothing of ours installed.
    (This used to read <install dir>/../Makefile, which never exists on an
    installed system — so every timer run re-downloaded the same kernel.)"""
    if shutil.which("pacman"):
        r = subprocess.run(["pacman", "-Q", KERNEL_PKG], capture_output=True, text=True)
        if r.returncode == 0 and r.stdout.split():
            return r.stdout.split()[-1].rsplit("-", 1)[0]       # strip pkgrel
    rel = os.uname().release
    if rel.endswith(KERNEL_SUFFIX):
        return _norm_kver(rel[: -len(KERNEL_SUFFIX)])
    try:
        mk = (KERNEL_TREE / "Makefile").read_text()[:600]
        v = [re.search(rf"^{k} = (\d+)", mk, re.M) for k in
             ("VERSION", "PATCHLEVEL", "SUBLEVEL")]
        if all(v):
            return _norm_kver(".".join(m.group(1) for m in v))
    except OSError:
        pass
    return "none"


def _vercmp(a: str, b: str) -> int:
    """<0 if a<b, 0 if equal, >0 if a>b. pacman's vercmp when present."""
    if shutil.which("vercmp"):
        r = subprocess.run(["vercmp", a, b], capture_output=True, text=True)
        if r.returncode == 0 and r.stdout.strip().lstrip("-").isdigit():
            return int(r.stdout.strip())
    def key(v: str) -> list[int]:
        return [int(x) if x.isdigit() else 0 for x in re.split(r"[.+-]", v)]
    ka, kb = key(a), key(b)
    return (ka > kb) - (ka < kb)


# --- fetch + verify (the trust boundary) -----------------------------------

def _fetch(src: str) -> bytes:
    if src.startswith(("http://", "https://")):
        with urllib.request.urlopen(src, timeout=30) as r:
            return r.read()
    return Path(src).read_bytes()


def verify(data: bytes, sig: bytes) -> bool:
    """True only if `sig` is a valid signature of `data` under the pinned key.
    Any uncertainty (no key, no openssl, bad sig) returns False — fail closed."""
    if not PUBKEY.exists() or shutil.which("openssl") is None:
        return False
    with tempfile.TemporaryDirectory() as d:
        dp, sp = Path(d) / "data", Path(d) / "sig"
        dp.write_bytes(data)
        sp.write_bytes(sig)
        rc = subprocess.run(
            ["openssl", "dgst", "-sha256", "-verify", str(PUBKEY),
             "-signature", str(sp), str(dp)],
            capture_output=True).returncode
        return rc == 0


def load_manifest(source: str | None = None) -> dict:
    """Fetch the manifest and its detached signature; refuse if unverified."""
    source = source or os.environ.get("VELOGUARD_UPDATE_URL", DEFAULT_MANIFEST)
    data = _fetch(source)
    try:
        sig = _fetch(source + ".sig")
    except Exception as e:
        raise UpdateError(f"no signature alongside manifest: {e}") from e
    if not verify(data, sig):
        raise UpdateError(
            f"manifest signature INVALID: {source} isn't signed by the release key this system "
            f"trusts ({PUBKEY}) — it was tampered with, or signed with another key (after a key "
            "change, the manifest signed with the new key has to be published first)")
    return json.loads(data)


def machine() -> str:
    """This machine's architecture, as package names spell it (x86_64, aarch64)."""
    return os.uname().machine


def kernel_block(m: dict) -> dict:
    """The signed manifest's kernel for THIS machine — never another
    architecture's. A manifest names one per architecture,
    {"kernel": {"x86_64": {…}, "aarch64": {…}}}; every manifest from before
    ARM has a single block, the x86_64 kernel, and still reads as that.
    {} when there is none for this machine."""
    k = m.get("kernel") or {}
    if not isinstance(k, dict):
        return {}
    if "version" in k:                                 # the single, pre-ARM block
        return k if machine() == "x86_64" else {}
    b = k.get(machine())
    return b if isinstance(b, dict) else {}


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


# --- check (read-only; safe for the agent to poll) -------------------------

def running_kernel_version() -> str:
    """Numeric version of the kernel that is running, whoever built it
    ('7.3.3-arch1-1' → '7.3.3'); '' when it can't be read."""
    m = re.match(r"\d+(?:\.\d+){1,2}", os.uname().release)
    return _norm_kver(m.group(0)) if m else ""


def _older_than_running(ver: str) -> bool:
    """A fresh install runs the distribution's kernel and has none of ours
    (local_kernel_version() == 'none'), so the installed-version downgrade
    check has nothing to compare against. The floor is then the RUNNING
    kernel: a manifest that still names an older release (not re-signed since
    — it offered 7.0 to machines running 7.3) must not put users on a kernel
    older than the one they boot today."""
    run = running_kernel_version()
    return bool(ver and run) and _vercmp(ver, run) < 0


def check(source: str | None = None, *, system: bool = False) -> dict:
    """What the signed manifest offers against what this system runs. Reads the
    manifest (and, with system=True, a copy of pacman's databases) — changes
    nothing, fetches no release."""
    m = load_manifest(source)
    out = {"verified": True, "domains": {}}
    v = m.get("veloguard") or {}
    commit, lat_v = str(v.get("commit") or ""), v.get("version")
    if _SHA_RE.fullmatch(commit):
        have = installed_commit()
        older = _known_older(commit, have)
        out["domains"]["veloguard"] = {
            "current": have[:12] if have else f"{local_veloguard_version()} (as installed)",
            "latest": f"{lat_v} ({commit[:12]})" if lat_v else commit[:12],
            "commit": commit,
            "update_available": not (have and commit.startswith(have)) and not older}
        if older and not commit.startswith(have):
            out["domains"]["veloguard"]["note"] = "an older release than this system runs — not offered"
    else:
        out["domains"]["veloguard"] = {
            "current": local_veloguard_version(), "latest": lat_v, "update_available": False,
            "note": "the signed manifest names no release commit yet"}
    cur_k, lat_k = local_kernel_version(), kernel_block(m).get("version")
    out["domains"]["kernel"] = {
        "current": cur_k, "latest": lat_k,
        "update_available": bool(lat_k) and (
            not _older_than_running(str(lat_k)) if cur_k == "none"
            else _vercmp(str(lat_k), cur_k) > 0)}
    if not lat_k and m.get("kernel"):
        out["domains"]["kernel"]["note"] = f"the signed manifest has no VeloGuard kernel for {machine()}"
    if not m.get("kernel"):
        # No kernel in the signed manifest at all: the VeloGuard kernel channel
        # is retired (2026-12-06) and the distribution's kernel is the one to
        # run. Say that, instead of "none → None".
        retired = {"latest": "not offered", "update_available": False}
        if cur_k == "none":
            retired.update(current=running_kernel_version() or "unknown",
                           note="no VeloGuard kernel is offered — the distribution's kernel stays")
        else:
            retired.update(current=cur_k,
                           note=(f"the VeloGuard kernel channel is retired — {cur_k} gets no more "
                                 "fixes: boot the distribution's kernel (linux) and remove linux-veloguard"))
        out["domains"]["kernel"] = retired
    if system:
        try:
            n = len(pending_packages())
            out["domains"]["system"] = {"current": "", "latest": f"{n} package{'s' * (n != 1)} to upgrade",
                                        "packages": n, "update_available": n > 0}
        except UpdateError as e:
            out["domains"]["system"] = {"current": "", "latest": "", "update_available": None,
                                        "error": str(e)}
    return out


def _known_older(commit: str, have: str) -> bool:
    """True when the repository this machine already fetched shows `commit` is
    older than `have` (a stale or replayed manifest). Looks, doesn't fetch."""
    repo = UPGRADE_CACHE / "repo.git"
    if not have or not (repo / "objects").is_dir() or shutil.which("git") is None:
        return False
    return subprocess.run(["git", "-C", str(repo), "merge-base", "--is-ancestor", commit, have],
                          capture_output=True).returncode == 0


# --- veloguard: the signed release's git commit, put on the system ----------
#
# The manifest names a release by its git COMMIT, and the commit's hash pins
# every file in it: signed manifest → commit → files, one chain of trust. The
# release is laid out by its own iso/install-tree.sh and put on the system by
# its own provision/sysdeploy.py, so a release's layout and rules are the ones
# that install it. (Their command lines are a contract: an older updater calls
# a newer release's scripts.)

def settings() -> dict:
    """/etc/veloguard/upgrade.conf — REPO_URL=, BRANCH=, ALLOW_UNSIGNED=yes|no.
    Read, never sourced; a value that isn't plainly valid is ignored."""
    s = {"REPO_URL": REPO_URL, "BRANCH": "main", "ALLOW_UNSIGNED": "no"}
    try:
        lines = UPGRADE_CONF.read_text().splitlines()
    except OSError:
        return s
    valid = {"REPO_URL": _URL_RE.fullmatch, "BRANCH": _BRANCH_RE.fullmatch,
             "ALLOW_UNSIGNED": lambda v: v in ("yes", "no")}
    for line in lines:
        k, _, v = line.strip().partition("=")
        v = v.strip().strip('"')
        if k in valid and valid[k](v):
            s[k] = v
    return s


def deployed_commit() -> str:
    """The commit the last update put on this system ('' when none has)."""
    try:
        c = json.loads((UPGRADE_STATE / "manifest.json").read_text())["commit"]
    except (OSError, ValueError, KeyError, TypeError):
        return ""
    return c if isinstance(c, str) and re.fullmatch(r"[0-9a-f]{7,64}", c) else ""


def built_commit() -> str:
    """The commit this system's ISO was built from, when the build recorded it
    (git rev-parse --short: maybe abbreviated); '' otherwise."""
    try:
        c = BUILD_STAMP.read_text().splitlines()[1].strip()
    except (OSError, IndexError):
        return ""
    return c if re.fullmatch(r"[0-9a-f]{7,40}", c) else ""


def installed_commit() -> str:
    """The VeloGuard this system runs: the last update's, else its ISO's."""
    return deployed_commit() or built_commit()


def flavour() -> str:
    """Which disc this system came from — regular or vm (iso/flavours/) — as
    the layout recorded it in /usr/share/veloguard/flavour.conf. An update lays
    the same flavour out again; a system from before flavours is regular."""
    try:
        for line in (PACKAGE_LISTS / "flavour.conf").read_text().splitlines():
            k, _, v = line.partition("=")
            v = v.strip().strip('"')
            if k.strip() == "FLAVOUR" and re.fullmatch(r"[a-z0-9][a-z0-9-]*", v):
                return v
    except OSError:
        pass
    return "regular"


def _layout_args() -> list[str]:
    # (only when it isn't the regular one: a release from before flavours
    # takes no --flavour, and its one layout is the regular one)
    f = flavour()
    return [] if f == "regular" else ["--flavour", f]


def _git(repo: Path, *args: str, check: bool = True) -> subprocess.CompletedProcess:
    r = subprocess.run(["git", "-C", str(repo), "-c", "transfer.fsckObjects=true",
                        "-c", "fetch.fsckObjects=true", *args],
                       capture_output=True, encoding="utf-8", errors="surrogateescape")
    if check and r.returncode != 0:
        raise UpdateError(f"git {args[0]}: {(r.stderr or r.stdout).strip()[-300:]}")
    return r


def _fetch_from(repo: Path, url: str, *args: str) -> None:
    r = _git(repo, "fetch", "-q", *args, check=False)
    if r.returncode != 0:
        raise UpdateError(f"couldn't fetch {url} — offline? Nothing was changed. "
                          f"({r.stderr.strip()[-200:]})")


def _export(repo: Path, commit: str, dest: Path) -> bool:
    """The commit's files as a checkout has them (tar.umask=022: 644/755 —
    git archive's default leaves them group-writable)."""
    dest.mkdir(parents=True, exist_ok=True)
    arc = subprocess.Popen(["git", "-C", str(repo), "-c", "tar.umask=022", "archive", commit],
                           stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    untar = subprocess.run(["tar", "-xf", "-", "-C", str(dest)], stdin=arc.stdout,
                           stderr=subprocess.DEVNULL)
    arc.stdout.close()
    return arc.wait() == 0 and untar.returncode == 0


def _copy_checkout(src: Path, dest: Path) -> None:
    """A checkout's tracked and new files as they are (what .gitignore ignores
    stays out), with the modes git would give them."""
    listing = _git(src, "ls-files", "-z", "--cached", "--others", "--exclude-standard").stdout
    for rel in filter(None, listing.split("\0")):
        a, b = src / rel, dest / rel
        if a.is_symlink():
            b.parent.mkdir(parents=True, exist_ok=True)
            os.symlink(os.readlink(a), b)
        elif a.is_file():                          # (deleted in the checkout: gone)
            b.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(a, b)
            os.chmod(b, 0o755 if a.stat().st_mode & 0o111 else 0o644)


@dataclass
class Release:
    commit: str
    how: str                                       # where it came from, in words
    tree: Path                                     # its files (verified)
    installed: str = ""                            # the commit this system runs ('' unknown)
    log: list[str] = field(default_factory=list)   # what's new: git log installed..commit
    notes: list[str] = field(default_factory=list)
    current: bool = False                          # VeloGuard has nothing new
    base: Path | None = None                       # the release it was installed from, laid out
    staged: Path | None = None                     # this release, laid out


def fetch_release(manifest_src: str | None = None, *, allow_unsigned: bool = False,
                  branch: str | None = None, source: str | None = None,
                  allow_downgrade: bool = False) -> Release:
    """The release to install, verified and exported to UPGRADE_CACHE/work.
    Signed by default: the commit the manifest names. A development machine may
    follow a branch (allow_unsigned) or a checkout of its own (source)."""
    cfg = settings()
    url, branch = cfg["REPO_URL"], branch or cfg["BRANCH"]
    if not _BRANCH_RE.fullmatch(branch):
        raise UpdateError(f"bad branch name {branch!r}")
    unsigned = allow_unsigned or cfg["ALLOW_UNSIGNED"] == "yes"
    if not source and not unsigned and not PUBKEY.exists():
        raise NotOffered(f"no release key pinned yet ({PUBKEY}) — see keys/SIGNING.md")
    if shutil.which("git") is None:
        raise UpdateError("git is missing (pacman -S git)")
    # root writes it, anyone may read it (it's the public release): pacman
    # reads the release's own packages as its unprivileged download user
    UPGRADE_CACHE.mkdir(parents=True, exist_ok=True)
    os.chmod(UPGRADE_CACHE, 0o755)
    work = UPGRADE_CACHE / "work"
    shutil.rmtree(work, ignore_errors=True)
    tree = work / "tree"
    tree.mkdir(parents=True)
    notes: list[str] = []

    if source:
        repo = Path(source).expanduser().resolve()
        if not (repo / ".git").exists():
            raise UpdateError(f"{repo} isn't a git checkout")
        commit = _git(repo, "rev-parse", "HEAD").stdout.strip()
        _copy_checkout(repo, tree)
        how = f"the checkout at {repo}, unsigned (your choice)"
        if _git(repo, "status", "--porcelain", check=False).stdout.strip():
            notes.append(f"{repo} has changes that aren't committed — they go in too")
    else:
        repo = UPGRADE_CACHE / "repo.git"
        if not (repo / "objects").is_dir():
            shutil.rmtree(repo, ignore_errors=True)
            _git(UPGRADE_CACHE, "init", "-q", "--bare", str(repo))
        if _git(repo, "remote", "get-url", "origin", check=False).returncode == 0:
            _git(repo, "remote", "set-url", "origin", url)
        else:
            _git(repo, "remote", "add", "origin", url)
        heads = f"+refs/heads/{branch}:refs/remotes/origin/{branch}"
        if unsigned:
            _fetch_from(repo, url, "--prune", "origin", heads)
            commit = _git(repo, "rev-parse", "-q", "--verify", f"refs/remotes/origin/{branch}^{{commit}}",
                          check=False).stdout.strip()
            if not commit:
                raise UpdateError(f"{url} has no branch {branch}")
            how = f"branch {branch} of {url}, UNSIGNED (your choice)"
            notes.append(f"no signature check: whoever can push to {branch} gets root on this machine")
        else:
            m = load_manifest(manifest_src)                # verified, or it raises
            v = m.get("veloguard") or {}
            commit = str(v.get("commit") or "")
            if not _SHA_RE.fullmatch(commit):
                raise NotOffered("the signed manifest names no release commit yet (veloguard.commit "
                                 "— keys/SIGNING.md)")
            if _git(repo, "fetch", "-q", "origin", commit, check=False).returncode != 0:
                _fetch_from(repo, url, "--prune", "origin", heads)
            if _git(repo, "cat-file", "-e", f"{commit}^{{commit}}", check=False).returncode != 0:
                raise UpdateError(f"the signed release names {commit[:12]}, which {url} doesn't have")
            how = "the signed release" + (f" {v['version']}" if v.get("version") else "")
        if not _export(repo, commit, tree):
            raise UpdateError(f"couldn't export {commit[:12]}")
    if not ((tree / "iso/install-tree.sh").is_file()
            and (tree / "veloguard/provision/sysdeploy.py").is_file()):
        raise UpdateError(f"{commit[:12]} predates this updater (it has no iso/install-tree.sh) — refused")

    rel = Release(commit, how, tree, notes=notes)
    floor = installed_commit()

    def known(c: str) -> str:
        return _git(repo, "rev-parse", "-q", "--verify", f"{c}^{{commit}}", check=False).stdout.strip()

    full = known(floor) if floor else ""
    if floor and not full and not source:
        # fetched by its hash, an older release brings no newer history along:
        # learn the branch too, so "older" is told apart from "unknown"
        _git(repo, "fetch", "-q", "--prune", "origin", heads, check=False)
        full = known(floor)
    rel.installed = full or floor
    where = "this checkout" if source else url
    if floor and not full:                         # never backwards — and unknown might be
        if not (source or allow_downgrade):
            raise UpdateError(f"{where} doesn't know the installed {floor[:12]}, so there's no telling "
                              f"whether {commit[:12]} is newer. Refused (--allow-downgrade if you mean it)")
        rel.notes.append(f"{where} doesn't know the installed {floor[:12]}: can't tell newer from older")
    elif full and full != commit:
        if _git(repo, "merge-base", "--is-ancestor", full, commit, check=False).returncode == 0:
            rel.log = _git(repo, "log", "--oneline", "--no-decorate", f"{full}..{commit}",
                           check=False).stdout.splitlines()
        elif not allow_downgrade:
            older = _git(repo, "merge-base", "--is-ancestor", commit, full, check=False).returncode == 0
            raise UpdateError(
                f"{commit[:12]} is {'older than' if older else 'not a descendant of'} the installed "
                f"{full[:12]} — {'a downgrade' if older else 'another line of history'}. "
                "Refused (--allow-downgrade if you mean it)")
        else:
            rel.notes.append(f"{commit[:12]} doesn't descend from the installed {full[:12]} "
                             "(--allow-downgrade)")
    # a checkout can differ from its commit: it's always laid down
    rel.current = full == commit and not source
    # The first update of an ISO install: the release it was built from, laid
    # out, tells your edits apart from files that are merely old.
    if not deployed_commit() and full and not rel.current:
        rel.base = _layout_base(rel, repo, full)
    return rel


def _layout_base(rel: Release, repo: Path, commit: str) -> Path | None:
    src, base = rel.tree.parent / "base-src", rel.tree.parent / "base"
    try:
        if not _export(repo, commit, src):
            return None
        r = subprocess.run(["bash", str(rel.tree / "iso/install-tree.sh"), "--src", str(src),
                            "--root", str(base), "--mode", "installed", "--lenient", *_layout_args()],
                           capture_output=True)
        if r.returncode != 0:
            shutil.rmtree(base, ignore_errors=True)
            return None
        return base
    finally:
        shutil.rmtree(src, ignore_errors=True)


def _stage(rel: Release) -> Path:
    """The release laid out as an installed system has it (once a run)."""
    if rel.staged is None:
        stage = rel.tree.parent / "stage"
        shutil.rmtree(stage, ignore_errors=True)
        r = subprocess.run(["bash", str(rel.tree / "iso/install-tree.sh"), "--src", str(rel.tree),
                            "--root", str(stage), "--mode", "installed", *_layout_args()],
                           capture_output=True, text=True)
        if r.returncode != 0:
            raise UpdateError(f"couldn't lay out {rel.commit[:12]} — nothing on the system was "
                              f"changed. ({(r.stderr or r.stdout).strip()[-300:]})")
        rel.staged = stage
    return rel.staged


def apply_veloguard(rel: Release, dry_run: bool = True) -> str:
    """Put the release on the system, keeping everyone's changes — the rules
    are the release's own sysdeploy.py's (see it)."""
    if rel.current:
        return f"veloguard: up to date ({rel.commit[:12]})"
    args = [sys.executable, "-I", str(rel.tree / "veloguard/provision/sysdeploy.py"),
            "--stage", str(_stage(rel)), "--root", str(ROOT), "--state", str(UPGRADE_STATE),
            "--commit", rel.commit]
    if rel.base:
        args += ["--base", str(rel.base)]
    if dry_run:
        args.append("--dry-run")
    else:
        UPGRADE_STATE.mkdir(parents=True, exist_ok=True)
    # the release's files before this one (an ISO install: the ISO's release)
    before = set(_release_files()) or (_paths_in(rel.base) if rel.base else set())
    r = subprocess.run(args, capture_output=True, text=True)
    if r.returncode != 0:
        raise UpdateError(f"the deploy stopped: {(r.stderr or r.stdout).strip()[-400:]}" + (
            "" if dry_run else " — what it did so far is undone by: veloguard-update rollback"))
    out = [f"veloguard → {rel.commit[:12]}: {r.stdout.strip()}"]
    if not dry_run:
        out += _after_deploy()
        out += _reseal_integrity(before)
        _log(f"VeloGuard updated to {rel.commit} ({rel.how})")
    return "\n".join(out)


def _release_files() -> dict[str, dict]:
    """What the deployed release put where (sysdeploy's record), by path under ROOT."""
    try:
        files = json.loads((UPGRADE_STATE / "manifest.json").read_text())["files"]
    except (OSError, ValueError, KeyError, TypeError):
        return {}
    return files if isinstance(files, dict) else {}


def _paths_in(tree: Path) -> set[str]:
    out = set()
    for d, dirs, names in os.walk(tree):
        for n in names + [x for x in dirs if os.path.islink(os.path.join(d, x))]:
            out.add(Path(d, n).relative_to(tree).as_posix())
    return out


def _as_digest(entry: object) -> str | None:
    """A sysdeploy entry in the integrity baseline's terms."""
    if isinstance(entry, dict) and entry.get("t") == "f":
        return entry.get("h")
    if isinstance(entry, dict) and entry.get("t") == "l":
        return f"link:{entry.get('to')}"
    return None


def reseal_to_release() -> list[str]:
    """`veloguard integrity reseal`: re-seal the guard's files that are exactly
    what the deployed release put there — after an update by an updater from
    before re-sealing, say. Anything else stays reported."""
    files = _release_files()
    if not files:
        return ["no VeloGuard update on record — nothing to compare the guard's files with"]
    if integrity.baseline() is None:
        return ["no baseline yet — the next check takes one"]
    out = _reseal_integrity(set(files), keep=False)
    if not any(line.lstrip().startswith("integrity: re-sealed") for line in out):
        out.insert(0, "the baseline already expects the deployed release's files")
    return out


def _reseal_integrity(before: set[str], rollback: dict | None = None, *, keep: bool = True) -> list[str]:
    """The guard's integrity baseline after a deploy or a rollback. Sealed as
    they are now: a guard file that is exactly what the deployed release put
    there (whichever update put it there), our own .vgnew beside an edited
    config, a file the release took away. Every other difference keeps the old
    expectation, so a change no update explains is still an incident at the
    next check: an update never blesses an edit nobody made through it. A
    deploy keeps the baseline it replaces in its backup; rolling it back puts
    those expectations back for the files the rollback restored, so update +
    rollback doesn't bless a copy it put back either. `before`: the release's
    paths before this run; `rollback`: {path: expectation} from the backup."""
    after = _release_files()

    def explained(path: str, now: str | None) -> bool:
        try:
            rel = Path(path).relative_to(ROOT).as_posix()
        except ValueError:
            return False
        base = rel[:-len(".vgnew")] if rel.endswith(".vgnew") else ""
        if now is not None:
            return now == _as_digest(after.get(rel) or (after.get(base) if base else None))
        if base:                                     # our .vgnew, merged and deleted
            return base in after or base in before
        return rel in before and rel not in after    # gone from the release, and gone

    try:
        if keep and rollback is None and integrity.BASELINE.is_file():   # what a rollback puts back
            run = json.loads((UPGRADE_STATE / "last-run.json").read_text())
            kept = UPGRADE_STATE / run["backup"] / "integrity.json"
            shutil.copyfile(integrity.BASELINE, kept)
            os.chmod(kept, 0o600)
        res = integrity.reseal(explained, rollback)
    except (OSError, ValueError, KeyError, TypeError, subprocess.SubprocessError) as e:
        return [(f"  ! integrity: couldn't re-seal its baseline ({e}) — the next check reports "
                 "this update's files: look, then sudo veloguard integrity update")]
    if res is None:                                  # no baseline yet: the first check takes one
        return []
    if res["sealed"]:
        audit.record({"control": "integrity", "action": "reseal", "by": "veloguard-update",
                      "rollback": rollback is not None, "sealed": res["sealed"][:500],
                      "still": res["still"][:500], "result": "ok"})
    out = []
    if res["sealed"]:
        what = ("what the rollback put back" if rollback is not None else
                "what the update put there" if keep else "exactly the deployed release's")
        out.append(f"  integrity: re-sealed {len(res['sealed'])} guard file(s) — {what}")
    if res["still"]:
        out.append(f"  ! integrity: {len(res['still'])} guard file(s) differ from the baseline and no "
                   "update explains them — still reported. Look: sudo veloguard integrity check "
                   "(your own changes? then: sudo veloguard integrity update)")
    return out


def _key(rel: str) -> str:
    """A path under ROOT the way the integrity baseline names it."""
    p = ROOT / rel
    return str(p) if p.is_symlink() else os.path.realpath(p)


def _digest_or_none(path: Path) -> str | None:
    try:
        return integrity.digest(str(path)) if path.is_symlink() or path.is_file() else None
    except OSError:
        return None


def _rollback_restores(run: dict) -> dict[str, str | None]:
    """What rolling back `run` puts at each path it touched (None: nothing)."""
    backup = UPGRADE_STATE / str(run.get("backup") or "")
    out: dict[str, str | None] = {}
    for a in run.get("actions") or []:
        rel, op = a.get("path"), a.get("op")
        if not isinstance(rel, str):
            continue
        if op == "add":
            out[rel] = None
        elif op == "vgnew":
            out[rel + ".vgnew"] = None
        elif op in ("replace", "remove"):
            out[rel] = _digest_or_none(backup / "files" / rel)
    return out


def _expectations_put_back(run: dict, restores: dict[str, str | None]) -> dict[str, str | None]:
    """For each file the rollback did put back: what the baseline expected
    before the update ({} when that update kept no baseline)."""
    try:
        pre = json.loads((UPGRADE_STATE / str(run.get("backup") or "") / "integrity.json").read_text())["files"]
    except (OSError, ValueError, KeyError, TypeError):
        return {}
    if not isinstance(pre, dict):
        return {}
    return {_key(rel): pre.get(_key(rel)) for rel, want in restores.items()
            if _digest_or_none(ROOT / rel) == want}


def _booted() -> bool:
    """A running system (not an image, not a chroot)?"""
    return Path("/run/systemd/system").is_dir() and subprocess.run(
        ["systemd-detect-virt", "-q", "--chroot"], capture_output=True).returncode != 0


def _after_deploy() -> list[str]:
    """Make the running system see the new files, and say what's left to do."""
    try:
        actions = json.loads((UPGRADE_STATE / "last-run.json").read_text())["actions"]
    except (OSError, ValueError, KeyError):
        return []
    changed = [a["path"] for a in actions if a["op"] != "vgnew"]
    kept = [a["path"] for a in actions if a["op"] == "vgnew"]

    def has(prefix: str) -> bool:
        return any(p.startswith(prefix) for p in changed)

    def run(*cmd: str) -> None:
        subprocess.run(cmd, capture_output=True)

    notes = []
    if _booted():
        if has("etc/systemd/system/"):
            run("systemctl", "daemon-reload")
            for unit in ("veloguard-firewall.service", "veloguard-honeypot.service"):
                if f"etc/systemd/system/{unit}" in changed:
                    run("systemctl", "try-restart", unit)
        if has("etc/systemd/user/") or has("usr/share/veloguard/agents/"):   # everyone's user manager
            users = subprocess.run(["loginctl", "list-users", "--no-legend"], capture_output=True,
                                   text=True).stdout
            for who in sorted({line.split()[1] for line in users.splitlines() if len(line.split()) > 1}):
                if has("etc/systemd/user/"):
                    run("systemctl", "--user", "-M", f"{who}@", "daemon-reload")
                # their agents keep a copy of the plugin: the new one, now (not at next login)
                if has("usr/share/veloguard/agents/"):
                    run("systemctl", "--user", "-M", f"{who}@", "start", "--no-block",
                        "veloguard-agent-refresh.service")
        if has("etc/tmpfiles.d/"):
            run("systemd-tmpfiles", "--create")
        if has("etc/udev/rules.d/"):
            run("udevadm", "control", "--reload")
        if has("etc/sysctl.d/"):
            run("sysctl", "--system")
    else:
        notes.append("  (not a running system: services pick the changes up at the next boot)")
    if has("usr/share/gnome-shell/extensions/veloguard@"):
        notes.append("  GNOME: log out and back in to load the new VeloGuard extension")
    if has("etc/dconf/") and shutil.which("dconf"):   # GNOME's defaults, compiled
        run("dconf", "update", str(ROOT / "etc/dconf/db"))
    if has("etc/NetworkManager/conf.d/"):
        notes.append("  NetworkManager's settings changed: they apply after systemctl reload NetworkManager")
    if kept:
        notes.append("  your edits are kept; the new versions are beside them — compare when you like:")
        notes += [f"    diff -u /{p} /{p}.vgnew" for p in kept]
    # helpers compiled from rust/ by hand aren't in the release: they keep
    # answering with the rules they were built with
    built = [b for b in COMPILED_HELPERS if (ROOT / "opt/veloguard/bin" / b).is_file()]
    notes += [f"  ! /opt/veloguard/bin/{b} was compiled from an earlier release and still uses its "
              "rules — rebuild it from this one (rust/PORTING.md), or remove it and Python answers"
              for b in built]
    return notes


def rollback_veloguard() -> str:
    """Put back what the last VeloGuard update changed (files: pacman has no undo)."""
    try:
        run = json.loads((UPGRADE_STATE / "last-run.json").read_text())
    except (OSError, ValueError):
        raise UpdateError("nothing to roll back — no VeloGuard update on record "
                          "(or it was rolled back already)") from None
    run = run if isinstance(run, dict) else {}
    before = set(_release_files())
    restores = _rollback_restores(run)
    r = subprocess.run([sys.executable, "-I", str(VELOGUARD_DIR / "provision/sysdeploy.py"),
                        "--rollback", "--root", str(ROOT), "--state", str(UPGRADE_STATE)],
                       capture_output=True, text=True)
    if r.returncode != 0:
        raise UpdateError(f"rollback: {(r.stdout + r.stderr).strip()}")
    if _booted():
        subprocess.run(["systemctl", "daemon-reload"], capture_output=True)
    _log(f"VeloGuard rolled back: {r.stdout.strip().splitlines()[0] if r.stdout.strip() else 'done'}")
    return "\n".join([r.stdout.strip(), *_reseal_integrity(before, _expectations_put_back(run, restores)),
                      "(packages pacman upgraded stay upgraded — pacman has no undo)"])


def pending_merges() -> list[str]:
    """Your config files that an update left its own version beside (.vgnew,
    pacman's rule), not merged yet: kept on the list until they are — a
    release's policy you never take in is worth more than the deploy's one
    note. From the deployed release's own file list: nothing is scanned."""
    try:
        files = json.loads((UPGRADE_STATE / "manifest.json").read_text())["files"]
    except (OSError, ValueError, KeyError, TypeError):
        return []
    return sorted(f"/{rel}" for rel in files if (ROOT / f"{rel}.vgnew").is_file())


def update_status() -> str:
    """What this system runs: VeloGuard's commit and last update, a staged kernel."""
    lines = []
    try:
        m = json.loads((UPGRADE_STATE / "manifest.json").read_text())
        lines.append(f"veloguard: {m['commit'][:12]}, updated {m['time']} ({len(m['files'])} files)")
    except (OSError, ValueError, KeyError, TypeError):
        try:
            built = BUILD_STAMP.read_text().splitlines()[0].strip()
        except (OSError, IndexError):
            built = ""
        c = built_commit()
        lines.append("veloguard: as installed" + (f" from an ISO built {built}" if built else "")
                     + (f" ({c})" if c else "") + " — never updated")
    try:
        run = json.loads((UPGRADE_STATE / "last-run.json").read_text())
        ops = [a["op"] for a in run["actions"]]
        lines.append(f"  last update: {ops.count('add')} new, {ops.count('replace')} replaced, "
                     f"{ops.count('vgnew')} kept (.vgnew), {ops.count('remove')} removed — "
                     "undo: veloguard-update rollback")
    except (OSError, ValueError, KeyError, TypeError):
        pass
    waiting = pending_merges()
    if waiting:
        lines.append(f"  {len(waiting)} of your config file(s) have an update waiting beside them — "
                     "compare, take what you want, then delete the .vgnew:")
        lines += [f"    diff -u {p} {p}.vgnew" for p in waiting]
    if flavour() != "regular":
        lines.append(f"  the {flavour()} flavour (iso/flavours/{flavour()}): updates keep it")
    cfg = settings()
    if cfg["ALLOW_UNSIGNED"] == "yes":
        lines.append(f"  follows {cfg['BRANCH']} of {cfg['REPO_URL']} UNSIGNED ({UPGRADE_CONF})")
    elif cfg["REPO_URL"] != REPO_URL:
        lines.append(f"  fetches from {cfg['REPO_URL']} ({UPGRADE_CONF})")
    p, k = kernel_update_pending(), local_kernel_version()
    lines.append(f"kernel: {k if k != 'none' else 'the distribution’s, ' + os.uname().release}" + (
        f"; v{p['version']} staged — installs at a restart you confirm" if p else ""))
    return "\n".join(lines)


def cleanup() -> None:
    """The release in flight (the repository stays: the next fetch is small)."""
    shutil.rmtree(UPGRADE_CACHE / "work", ignore_errors=True)


def _log(msg: str) -> None:
    if shutil.which("logger"):
        subprocess.run(["logger", "-t", "veloguard-update", msg], capture_output=True)


class Lock:
    """One update at a time."""

    def __enter__(self) -> "Lock":
        self._f = open(LOCK, "w")
        try:
            fcntl.flock(self._f, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            self._f.close()
            raise UpdateError("another update is running") from None
        return self

    def __exit__(self, *exc: object) -> None:
        self._f.close()


# --- system: Arch underneath -------------------------------------------------

def _need_pacman() -> None:
    if shutil.which("pacman") is None or not PACMAN_CONF.is_file():
        raise NotOffered("there's no pacman here (not an Arch system)")


@contextlib.contextmanager
def _pacman_conf(rel: Release | None):
    """This run's pacman.conf: the system's, plus the release's own packages
    (iso/pkgs: the Hyprland fork, Albert) as a repository — so when Arch moves a
    library they link, the release's rebuild goes in the same transaction
    instead of blocking it. (Trusted as the release is: its commit pins them.)"""
    text = PACMAN_CONF.read_text()
    if rel and not re.search(r"^\[veloguard\]", text, re.M) and any((rel.tree / "iso/pkgs").glob("*.db*")):
        text += f"\n[veloguard]\nSigLevel = Optional TrustAll\nServer = file://{rel.tree}/iso/pkgs\n"
    fd, path = tempfile.mkstemp(prefix="veloguard-pacman.", suffix=".conf")
    try:
        with os.fdopen(fd, "w") as f:
            f.write(text)
        yield path
    finally:
        os.unlink(path)


def _new_packages(rel: Release | None) -> list[str]:
    """Packages the release newly lists — never one you removed: only names new
    since the lists of the release this system has (in /usr/share/veloguard),
    as this system's flavour has them (the release laid out: its own lists),
    and a desktop's stack only where that desktop is."""
    if rel is None:
        return []
    try:
        staged = _stage(rel) / "usr/share/veloguard"
    except UpdateError:
        staged = None                              # (the source lists, then)

    def names(f: Path) -> set[str]:
        return {w for line in f.read_text().splitlines() for w in line.split("#")[0].split()}

    new: set[str] = set()
    for name, path, where in (("packages.desktop", "desktop/packages.desktop", "hyprland"),
                              ("packages.gnome", "desktop/packages.gnome", "gnome-shell"),
                              ("packages.extra", "iso/packages.extra", None)):
        old = PACKAGE_LISTS / name
        cur = staged / name if staged and (staged / name).is_file() else rel.tree / path
        if not (old.is_file() and cur.is_file()):
            continue
        if where and subprocess.run(["pacman", "-T", where], capture_output=True).returncode != 0:
            continue
        new |= names(cur) - names(old)
    return sorted(p for p in new if subprocess.run(["pacman", "-Qq", p], capture_output=True).returncode != 0)


def pending_packages(rel: Release | None = None) -> list[str]:
    """What pacman -Syu would upgrade ("name old -> new"), asked of a COPY of the
    sync databases, the way checkupdates does: refreshing the system's own
    without upgrading is how partial upgrades start. Needs root."""
    _need_pacman()
    if os.geteuid() != 0:
        raise UpdateError("root is needed to look at package updates")
    with _pacman_conf(rel) as conf:
        db = Path(tempfile.mkdtemp(prefix="veloguard-db."))
        try:
            os.chmod(db, 0o755)                        # pacman downloads as its own user
            (db / "local").symlink_to(PACMAN_LOCAL_DB)
            r = subprocess.run(["pacman", "--config", conf, "--dbpath", str(db), "--logfile", "/dev/null",
                                "-Sy"], capture_output=True, text=True)
            if r.returncode != 0:
                raise UpdateError("couldn't refresh a copy of the package databases (offline?) "
                                  f"{(r.stderr or r.stdout).strip()[-200:]}")
            r = subprocess.run(["pacman", "--config", conf, "--dbpath", str(db), "-Qu"],
                               capture_output=True, text=True)
            return [ln for ln in r.stdout.splitlines() if ln.strip() and "[ignored]" not in ln]
        finally:
            (db / "local").unlink(missing_ok=True)
            shutil.rmtree(db, ignore_errors=True)


def upgrade_system(rel: Release | None, *, yes: bool = False, dry_run: bool = True) -> str:
    """pacman -Syu (and the packages this release newly lists), on the terminal:
    pacman shows what it does and, without --yes, asks."""
    _need_pacman()
    new = _new_packages(rel)
    adds = f"; this release adds {' '.join(new)}" if new else ""
    if dry_run:
        try:
            n = len(pending_packages(rel))
            what = f"{n} package{'s' * (n != 1)} to upgrade" if n else "nothing to upgrade"
        except UpdateError as e:
            what = f"can't tell what's new ({e})"
        return f"system: {what}{adds} (pacman -Syu)"
    started = time.time()
    sys.stdout.flush()                                 # pacman writes straight to the terminal
    sys.stderr.flush()
    with _pacman_conf(rel) as conf:
        args = ["pacman", "--config", conf, "-Syu", *(["--noconfirm"] if yes else []),
                *(["--needed", *new] if new else [])]
        if subprocess.run(args).returncode != 0:
            raise UpdateError(_why_pacman_stopped(conf, rel))
    out = ["system: up to date (pacman -Syu)" + (f", added {' '.join(new)}" if new else "")]
    pacnew = _pacnew_since(started)
    if pacnew:
        out.append("  pacman left new versions of config you changed (.pacnew) — merge when you like:")
        out += [f"    {p}" for p in pacnew]
    _log("system upgraded (pacman -Syu)")
    return "\n".join(out)


def _why_pacman_stopped(conf: str, rel: Release | None) -> str:
    # what blocked it? pacman prints a broken dependency on stdout: ask again,
    # changing nothing, and read both streams
    r = subprocess.run(["pacman", "--config", conf, "-Su", "--print"], capture_output=True, text=True)
    held = sorted({p for p in SELF_BUILT if f"required by {p}" in r.stdout + r.stderr})
    if held and rel is None:
        return (f"Arch moved a library that VeloGuard's own build of {', '.join(held)} links. A "
                "VeloGuard release carrying the rebuild goes in alongside, but none could be "
                "fetched this time (above), so pacman refused rather than break your desktop. "
                "Nothing was changed.")
    if held:
        return (f"Arch moved a library that VeloGuard's own build of {', '.join(held)} links, and "
                "this release has no rebuild of it yet — pacman refused rather than break your "
                "desktop. Nothing was changed. VeloGuard alone: --domain veloguard; the system once "
                f"a release carries the rebuild (maintainers: iso/pkgs-src/rebuild.sh {held[0]})")
    return ("pacman -Syu didn't finish (above) — VeloGuard's files weren't touched. Fix what pacman "
            "says and run it again (or VeloGuard alone: --domain veloguard)")


def _pacnew_since(t: float) -> list[str]:
    """Config pacman left beside yours this run (by ctime: a package keeps its
    own mtimes)."""
    found = []
    for d, _, files in os.walk(ROOT / "etc"):
        for f in files:
            if f.endswith(".pacnew"):
                p = os.path.join(d, f)
                with contextlib.suppress(OSError):
                    if os.lstat(p).st_ctime >= t:
                        found.append(p)
    return sorted(found)


# --- kernel: re-merged from source (the developer layout: a kernel tree) --

def apply_kernel(source: str | None = None, build: bool = False,
                 dry_run: bool = True) -> str:
    """Fetch the target upstream tag, re-merge our fragments, olddefconfig, build.
    Upstream integrity comes from git (and optionally `git verify-tag`)."""
    m = load_manifest(source)
    k = kernel_block(m)
    tag = k.get("tag") or k.get("base_tag")      # build-recipe emits base_tag
    if not tag:
        raise UpdateError("manifest has no kernel tag")
    if not (KERNEL_TREE / "Makefile").exists() or not (KERNEL_TREE / "Kconfig").exists():
        raise UpdateError(f"{KERNEL_TREE} is not a kernel source tree — the "
                          "source-build path is for the developer layout; installed "
                          "systems use the prebuilt package: veloguard-update kernel --apply")
    frags = [f"veloguard/kernel/veloguardos-{x}.config"
             for x in ("base", "desktop", "hardware")]
    steps = [
        ["git", "-C", str(KERNEL_TREE), "fetch", "--depth", "1", "origin", "tag", tag],
        ["git", "-C", str(KERNEL_TREE), "checkout", tag],
        ["scripts/kconfig/merge_config.sh", "-m",
         "arch/x86/configs/x86_64_defconfig", *frags],
        ["make", "olddefconfig"],
    ]
    if build:
        steps.append(["make", "-j", str(os.cpu_count() or 4)])
    if dry_run:
        return "[dry-run] kernel update steps:\n  " + "\n  ".join(
            " ".join(s) for s in steps)
    out = []
    for s in steps:
        cwd = str(KERNEL_TREE) if s[0] in ("scripts/kconfig/merge_config.sh", "make") else None
        r = subprocess.run(s, cwd=cwd, capture_output=True, text=True)
        if r.returncode != 0:
            raise UpdateError(f"kernel step failed: {' '.join(s)}\n{r.stderr[-400:]}")
        out.append(" ".join(s))
    return "kernel updated to " + tag + ":\n  " + "\n  ".join(out)


# --- kernel: prebuilt, offline, apply-on-reboot (the shippable path) --------
# Users don't compile. CI builds linux-veloguard once; the updater downloads the
# SIGNED, hash-pinned package in the background and stages it. Applying happens
# on the next reboot — and only if the user ticked the box on the restart dialog.

def kernel_update_pending() -> dict | None:
    """If a verified kernel package is staged, return {'version','package'};
    else None. Read-only — safe for the restart UI / agent to poll."""
    try:
        return json.loads((KERNEL_STAGE / "pending.json").read_text())
    except (OSError, json.JSONDecodeError):
        return None


def _kernel_artifacts(k: dict) -> list[dict]:
    """[{package, artifact, sha256}] for the kernel and (if published) its
    headers. Package names come from the signed manifest but still become
    filenames under KERNEL_STAGE — basename-only, pacman package names."""
    items = [{"package": k.get("package"), "artifact": k.get("artifact"),
              "sha256": k.get("sha256")}]
    h = k.get("headers")
    if isinstance(h, dict) and h.get("package"):
        items.append({"package": h.get("package"), "artifact": h.get("artifact"),
                      "sha256": h.get("sha256")})
    for it in items:
        built_for = re.search(r"-(x86_64|aarch64|any)\.pkg\.tar", str(it["package"] or ""))
        if built_for and built_for.group(1) not in (machine(), "any"):
            raise NotOffered(f"{it['package']} is a {built_for.group(1)} package and this machine is "
                             f"{machine()} — refused (a manifest filed under the wrong architecture)")
        if not (it["package"] and it["artifact"] and it["sha256"]):
            raise NotOffered("manifest kernel block has no prebuilt artifact/sha256/"
                              "package — the prebuilt channel isn't published yet")
        if not _PKG_FILE_RE.fullmatch(it["package"]):
            raise UpdateError(f"refusing odd package name {it['package']!r}")
        if not re.fullmatch(r"[0-9a-f]{64}", str(it["sha256"])):
            raise UpdateError(f"manifest sha256 for {it['package']} is malformed")
    return items


def stage_kernel(source: str | None = None, dry_run: bool = True) -> str:
    """Download + verify the prebuilt kernel (and its headers, so DKMS drivers
    like nvidia rebuild for it) named in the SIGNED manifest, and stage them.
    Does NOT arm the reboot — that's the user's opt-in at restart (the
    checkbox → arm_reboot_update())."""
    m = load_manifest(source)                       # verifies the signature first
    k = kernel_block(m)
    if not k:
        if not dry_run:       # nothing offered (any more): never install a stale stage
            (KERNEL_STAGE / "pending.json").unlink(missing_ok=True)
        raise NotOffered(f"the signed manifest has no VeloGuard kernel for {machine()}")
    ver = str(k.get("version") or "")
    items = _kernel_artifacts(k)
    cur = local_kernel_version()
    if ver and cur != "none":
        c = _vercmp(ver, cur)
        if c == 0:
            return f"kernel already at {ver} — nothing to stage"
        if c < 0:
            # A validly-signed but OLD manifest (replayed, or a stale mirror)
            # must not walk users back onto a kernel with fixed CVEs.
            raise UpdateError(f"manifest offers {ver} but {cur} is installed — "
                              "downgrade refused")
    if cur == "none" and _older_than_running(ver):
        (KERNEL_STAGE / "pending.json").unlink(missing_ok=True)   # un-offer a stale stage
        return (f"manifest offers kernel {ver}, older than the running "
                f"{running_kernel_version()} — not staged")
    pending = kernel_update_pending()
    if pending and pending.get("version") == ver and all(
            (KERNEL_STAGE / it["package"]).is_file() for it in items):
        return f"kernel v{ver} already staged — confirm at restart to install"
    if dry_run:
        return (f"[dry-run] would fetch {', '.join(it['package'] for it in items)}, "
                f"verify sha256, stage to {KERNEL_STAGE}, mark pending v{ver}")

    KERNEL_STAGE.mkdir(parents=True, exist_ok=True)
    KERNEL_STAGE.chmod(0o755)
    (KERNEL_STAGE / "pending.json").unlink(missing_ok=True)   # not pending mid-download
    keep = {it["package"] for it in items}
    for old in KERNEL_STAGE.glob("*.pkg.tar.zst"):               # drop stale stages
        if old.name not in keep:
            old.unlink(missing_ok=True)
    for it in items:
        dest = KERNEL_STAGE / it["package"]
        part = dest.with_name(dest.name + ".part")
        part.write_bytes(_fetch(it["artifact"]))
        got = sha256(part)
        if got != it["sha256"]:                      # manifest signed → trust chain
            part.unlink(missing_ok=True)
            raise UpdateError(f"{it['package']} sha256 mismatch (got {got[:12]}…) — refused")
        part.replace(dest)                           # atomic: never a half file
    (KERNEL_STAGE / "pending.json").write_text(json.dumps({
        "version": ver,
        "package": items[0]["package"],              # back-compat key
        "packages": [{"file": it["package"], "sha256": it["sha256"]} for it in items],
    }))
    return (f"staged kernel v{ver} ({', '.join(sorted(keep))}) — "
            "confirm at restart to install")


def arm_reboot_update() -> str:
    """Opt-in confirmed: flip systemd into offline-update mode for the next boot
    (it installs the staged package, then reboots normally)."""
    if kernel_update_pending() is None:
        raise UpdateError("nothing staged to apply")
    if SYSTEM_UPDATE_FLAG.is_symlink() or SYSTEM_UPDATE_FLAG.exists():
        SYSTEM_UPDATE_FLAG.unlink()
    SYSTEM_UPDATE_FLAG.symlink_to(KERNEL_STAGE)      # systemd.offline-updates(7)
    return "armed — VeloGuardOS will install the kernel on the next reboot"


def disarm_reboot_update() -> str:
    """Opt-out: keep the package staged but don't apply it on reboot."""
    if SYSTEM_UPDATE_FLAG.is_symlink() or SYSTEM_UPDATE_FLAG.exists():
        SYSTEM_UPDATE_FLAG.unlink()
    return "disarmed — staged kernel will not be applied on reboot"
