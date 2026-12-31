//! The updater — VeloGuard from its signed release, Arch underneath, and the
//! kernel, without touching anyone's data.
//!
//! Three streams:
//!   veloguard — our userspace (guard, desktop, scripts, units): the git COMMIT
//!               a SIGNED release manifest names, laid out by its own
//!               iso/install-tree.sh (the script the ISO is built with, so an
//!               updated system matches a fresh install) and put on the system
//!               by its own sysdeploy — your edits kept, everything it replaces
//!               backed up, `rollback` puts the last update back.
//!   system    — Arch underneath: pacman -Syu, with the release's own packages
//!               (iso/pkgs) as a repository for that one transaction.
//!   kernel    — linux-veloguard: a signed prebuilt package staged for the next
//!               reboot (or, in a kernel tree, re-merged from source).
//!
//! NON-NEGOTIABLE: every 'veloguard' update is verified against a PINNED public
//! key before anything touches disk. Unsigned or tampered → refused. The updater
//! fails CLOSED (missing key / missing openssl / bad signature all mean "do not
//! apply"). An updater that skips this is a malware-delivery service, not a
//! guard. Only the machine's owner can opt out — a development machine following
//! a branch, or a checkout of its own — on the command line or in
//! /etc/veloguard/upgrade.conf.
//!
//! The manifest names a release by its git COMMIT, and the commit's hash pins
//! every file in it: signed manifest → commit → files, one chain of trust. A
//! release's own scripts lay it out and install it, so its layout and rules are
//! the ones that apply. (Their command lines are a contract: an older updater
//! calls a newer release's.)

use crate::integrity::{self, Resealed};
use crate::sys::{self, Done};
use crate::sysdeploy::{self, Entry, Tree};
use crate::{audit, http};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

pub const MANIFEST: &str = "https://raw.githubusercontent.com/NodeVortexGit/veloguard-os/main/manifest.json";
pub const REPO_URL: &str = "https://github.com/NodeVortexGit/veloguard-os";
/// iso/pkgs-src: built by us, not by Arch.
const SELF_BUILT: &[&str] = &["hyprland-multicursor", "albert"];
const KERNEL_PKG: &str = "linux-veloguard";
const KERNEL_SUFFIX: &str = "-veloguard"; // CONFIG_LOCALVERSION in the fragments

/// Why there's no update.
#[derive(Debug, PartialEq)]
pub enum Fault {
    /// Nothing to install for this stream — no release key pinned yet, or the
    /// signed manifest names nothing for it. Not a failure.
    NotOffered(String),
    /// Refused, or it didn't work.
    Refused(String),
}

impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let (Fault::NotOffered(m) | Fault::Refused(m)) = self;
        f.write_str(m)
    }
}

impl From<std::io::Error> for Fault {
    fn from(e: std::io::Error) -> Self { Fault::Refused(e.to_string()) }
}

type Res<T> = Result<T, Fault>;

fn refused<T>(m: impl Into<String>) -> Res<T> { Err(Fault::Refused(m.into())) }
fn not_offered<T>(m: impl Into<String>) -> Res<T> { Err(Fault::NotOffered(m.into())) }

/// Whose update, from where, onto what. `system()` is this machine; the tests
/// use a folder of their own.
pub struct Updater {
    /// The guard's install dir: VERSION, keys/, bin/.
    pub home: PathBuf,
    pub root: PathBuf,
    pub pubkey: PathBuf,
    pub manifest: String,
    pub repo_url: String,
    /// The owner's settings: REPO_URL=, BRANCH=, ALLOW_UNSIGNED=yes|no.
    pub conf: PathBuf,
    /// What's deployed, backups, the last run.
    pub state: PathBuf,
    /// The repository, the release in flight.
    pub cache: PathBuf,
    /// The ISO's: build date, then its commit.
    pub build_stamp: PathBuf,
    /// The package lists of the installed release, and flavour.conf.
    pub lists: PathBuf,
    pub pacman_conf: PathBuf,
    pub pacman_db: PathBuf,
    /// The program (the tests have one of their own).
    pub pacman: String,
    /// The kernel package that waits for a reboot (Fedora-style: downloaded in
    /// the background, installed at a restart), and the flag that makes systemd
    /// enter system-update.target there.
    pub kernel_stage: PathBuf,
    pub update_flag: PathBuf,
    pub lock: PathBuf,
    pub baseline: PathBuf,
    pub release: String,
    pub machine: String,
    /// Tests: what the integrity check covers, our kernel's version, root or
    /// not, and no telling the running system or its journal.
    pub covered: Option<Vec<String>>,
    pub our_kernel: Option<String>,
    pub as_root: bool,
    pub quiet: bool,
}

/// What to install: the signed release, unless its owner says otherwise.
#[derive(Default, Clone)]
pub struct Wanted {
    pub manifest: Option<String>,
    pub allow_unsigned: bool,
    pub branch: Option<String>,
    pub source: Option<String>,
    pub allow_downgrade: bool,
}

/// A release, verified and exported.
#[derive(Debug)]
pub struct Release {
    pub commit: String,
    /// Where it came from, in words.
    pub how: String,
    /// Its files.
    pub tree: PathBuf,
    /// The commit this system runs ("" unknown).
    pub installed: String,
    /// What's new: git log installed..commit.
    pub log: Vec<String>,
    pub notes: Vec<String>,
    /// VeloGuard has nothing new.
    pub current: bool,
    /// The release it was installed from, laid out.
    pub base: Option<PathBuf>,
    staged: std::cell::OnceCell<PathBuf>,
}

pub struct Settings { pub repo_url: String, pub branch: String, pub allow_unsigned: bool }

// --- small things ---------------------------------------------------------------------

fn hex(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn sha(s: &str) -> bool { hex(s, 40, 40) }

fn short(c: &str) -> &str { sys::head(c, 12) }

fn read(p: &Path) -> Option<String> { std::fs::read_to_string(p).ok() }

fn read_json(p: &Path) -> Option<Value> { serde_json::from_str(&read(p)?).ok() }

fn plural(n: usize) -> &'static str { if n == 1 { "" } else { "s" } }

/// `KEY=value` or `KEY="value"` lines.
fn assignments(text: &str) -> impl Iterator<Item = (&str, &str)> {
    text.lines().filter_map(|l| l.trim().split_once('=')).map(|(k, v)| (k.trim(), v.trim().trim_matches('"')))
}

fn have(name: &str) -> bool { sys::which(name).is_some() }

/// Run it to its end, both outputs kept.
fn run<S: AsRef<std::ffi::OsStr>>(argv: &[S]) -> Res<Done> {
    sys::capture(&mut sys::command(argv), None, None)
        .map_err(|e| Fault::Refused(format!("{}: {e}", argv.first().map(|a| a.as_ref().to_string_lossy().into_owned()).unwrap_or_default())))
}

fn git_done(repo: &Path, args: &[&str]) -> Res<Done> {
    let mut c = sys::command(&["git", "-C"]);
    c.arg(repo).args(["-c", "transfer.fsckObjects=true", "-c", "fetch.fsckObjects=true"]).args(args);
    sys::capture(&mut c, None, None).map_err(|e| Fault::Refused(format!("git: {e}")))
}

fn git(repo: &Path, args: &[&str]) -> Res<String> {
    let d = git_done(repo, args)?;
    if !d.ok() { return refused(format!("git {}: {}", args.first().unwrap_or(&""), sys::tail(&d.complaint(), 300))); }
    Ok(d.text().trim().to_string())
}

/// git's answer, "" when it has none.
fn git_try(repo: &Path, args: &[&str]) -> String {
    git_done(repo, args).ok().filter(Done::ok).map(|d| d.text().trim().to_string()).unwrap_or_default()
}

fn git_ok(repo: &Path, args: &[&str]) -> bool { git_done(repo, args).is_ok_and(|d| d.ok()) }

fn git_fetch(repo: &Path, url: &str, args: &[&str]) -> Res<()> {
    let d = git_done(repo, &[&["fetch", "-q"], args].concat())?;
    if d.ok() { return Ok(()); }
    refused(format!("couldn't fetch {url} — offline? Nothing was changed. ({})", sys::tail(d.err_text().trim(), 200)))
}

/// The commit's files as a checkout has them (tar.umask=022: 644/755 — git
/// archive's default leaves them group-writable).
fn export(repo: &Path, commit: &str, dest: &Path) -> Res<()> {
    std::fs::create_dir_all(dest)?;
    let bad = || Fault::Refused(format!("couldn't export {}", short(commit)));
    let mut arc = sys::command(&["git", "-C"]).arg(repo).args(["-c", "tar.umask=022", "archive", commit])
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().map_err(|_| bad())?;
    let out = arc.stdout.take().ok_or_else(bad)?;
    let untar = sys::command(&["tar", "-xf", "-", "-C"]).arg(dest).stdin(out).stderr(Stdio::null()).status().map_err(|_| bad());
    if arc.wait()?.success() && untar?.success() { Ok(()) } else { Err(bad()) }
}

/// A checkout's tracked and new files as they are (what .gitignore ignores
/// stays out), with the modes git would give them.
fn copy_checkout(src: &Path, dest: &Path) -> Res<()> {
    use std::os::unix::ffi::OsStrExt;
    let listing = git_done(src, &["ls-files", "-z", "--cached", "--others", "--exclude-standard"])?;
    if !listing.ok() { return refused(format!("git ls-files: {}", sys::tail(&listing.complaint(), 300))); }
    for rel in listing.out.split(|b| *b == 0).filter(|r| !r.is_empty()) {
        let rel = Path::new(std::ffi::OsStr::from_bytes(rel));
        let (a, b) = (src.join(rel), dest.join(rel));
        let Ok(md) = std::fs::symlink_metadata(&a) else { continue }; // (deleted in the checkout: gone)
        if let Some(d) = b.parent() { std::fs::create_dir_all(d)?; }
        if md.file_type().is_symlink() {
            symlink(std::fs::read_link(&a)?, &b)?;
        } else if md.is_file() {
            std::fs::copy(&a, &b)?;
            let mode = if md.permissions().mode() & 0o111 != 0 { 0o755 } else { 0o644 };
            std::fs::set_permissions(&b, std::fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

/// '7.2.0' → '7.2' (mainline tag v7.2 is pkgver 7.2); '7.2.11' stays.
fn norm_kver(v: &str) -> String {
    let p: Vec<&str> = v.split('.').collect();
    if p.len() == 3 && p[2] == "0" { p[..2].join(".") } else { v.to_string() }
}

/// Which is newer? pacman's vercmp when present.
fn vercmp(a: &str, b: &str) -> std::cmp::Ordering {
    if let Some(n) = sys::capture(&mut sys::command(&["vercmp", a, b]), None, Some(Duration::from_secs(5))).ok()
        .filter(Done::ok).and_then(|d| d.text().trim().parse::<i32>().ok()) {
        return n.cmp(&0);
    }
    let key = |v: &str| v.split(['.', '+', '-']).map(|x| x.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    key(a).cmp(&key(b))
}

/// The numeric version a kernel's release string starts with
/// ('7.3.3-arch1-1' → '7.3.3'); '' when there is none.
fn release_version(release: &str) -> String {
    let end = release.find(|c: char| !c.is_ascii_digit() && c != '.').unwrap_or(release.len());
    let p: Vec<&str> = release[..end].split('.').take_while(|x| !x.is_empty()).take(3).collect();
    if p.len() < 2 { String::new() } else { norm_kver(&p.join(".")) }
}

/// A pacman package file for this machine? Names come from the signed manifest
/// but still become files: a plain name, nothing else.
fn package_name(n: &str) -> bool {
    n.strip_suffix(".pkg.tar.zst").is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"@._+-".contains(&b)))
        && !n.starts_with('.')
}

struct Artifact { package: String, artifact: String, sha256: String }

impl Updater {
    pub fn system() -> Self {
        let mut u = Self::at(Path::new("/"), &crate::guard_home());
        if let Some(m) = std::env::var("VELOGUARD_UPDATE_URL").ok().filter(|m| !m.is_empty()) { u.manifest = m; }
        u
    }

    /// Another root's: an image, a test.
    pub fn at(root: &Path, home: &Path) -> Self {
        let (release, machine) = sys::uname();
        let p = |s: &str| root.join(s);
        Updater {
            home: home.to_path_buf(), root: root.to_path_buf(), pubkey: home.join("keys/veloguard-release.pem"),
            manifest: MANIFEST.into(), repo_url: REPO_URL.into(), conf: p("etc/veloguard/upgrade.conf"),
            state: p("var/lib/veloguard/upgrade"), cache: p("var/cache/veloguard/upgrade"), build_stamp: p("etc/veloguard-build"),
            lists: p("usr/share/veloguard"), pacman_conf: p("etc/pacman.conf"), pacman_db: p("var/lib/pacman/local"),
            pacman: "pacman".into(),
            kernel_stage: p("var/lib/veloguard/staged-kernel"), update_flag: p("system-update"), lock: p("run/veloguard-update.lock"),
            baseline: p("var/lib/veloguard/integrity.json"), release, machine,
            covered: None, our_kernel: None, as_root: sys::euid() == 0, quiet: false,
        }
    }

    // --- versions --------------------------------------------------------------------------

    pub fn version(&self) -> String {
        read(&self.home.join("VERSION")).map(|v| v.trim().to_string()).unwrap_or_else(|| "0.0.0".into())
    }

    /// The VeloGuardOS kernel on THIS machine, comparable to the manifest's
    /// kernel.version (the pkgver, e.g. '7.2.11'): the installed linux-veloguard
    /// package (what the next boot runs), else the running kernel if it is ours
    /// (uname -r = 7.2.11-veloguard), else a kernel source tree we live in
    /// (developer layout), else 'none' — nothing of ours installed.
    pub fn local_kernel(&self) -> String {
        if let Some(v) = &self.our_kernel { return v.clone(); }
        if let Some(v) = sys::capture(&mut sys::command(&[&self.pacman, "-Q", KERNEL_PKG]), None, None).ok().filter(Done::ok)
            .and_then(|d| d.text().split_whitespace().last().map(str::to_string)) {
            return v.rsplit_once('-').map(|(v, _)| v.to_string()).unwrap_or(v); // (strip pkgrel)
        }
        if let Some(v) = self.release.strip_suffix(KERNEL_SUFFIX) { return norm_kver(v); }
        let mk = self.home.parent().and_then(|t| read(&t.join("Makefile"))).unwrap_or_default();
        let v: Vec<&str> = ["VERSION", "PATCHLEVEL", "SUBLEVEL"].iter()
            .filter_map(|k| sys::head(&mk, 600).lines().find_map(|l| l.strip_prefix(k)?.strip_prefix(" = "))).collect();
        if v.len() == 3 { norm_kver(&v.join(".")) } else { "none".into() }
    }

    /// The kernel that is running, whoever built it; '' when it can't be read.
    pub fn running_kernel(&self) -> String { release_version(&self.release) }

    /// A fresh install runs the distribution's kernel and has none of ours, so
    /// the installed-version downgrade check has nothing to compare against. The
    /// floor is then the RUNNING kernel: a manifest that still names an older
    /// release (it offered 7.0 to machines running 7.3) must not put anyone on a
    /// kernel older than the one they boot today.
    fn older_than_running(&self, ver: &str) -> bool {
        let run = self.running_kernel();
        !ver.is_empty() && !run.is_empty() && vercmp(ver, &run).is_lt()
    }

    // --- fetch + verify (the trust boundary) --------------------------------------------------

    /// True only if `sig` is a valid signature of `data` under the pinned key.
    /// Any uncertainty (no key, no openssl, bad sig) is false — fail closed.
    fn verify(&self, data: &[u8], sig: &[u8]) -> bool {
        if !self.pubkey.exists() || !have("openssl") { return false; }
        let Ok(d) = sys::TempDir::new("vg-verify-") else { return false };
        let (dp, sp) = (d.join("data"), d.join("sig"));
        if std::fs::write(&dp, data).is_err() || std::fs::write(&sp, sig).is_err() { return false; }
        let mut c = sys::command(&["openssl", "dgst", "-sha256", "-verify"]);
        c.arg(&self.pubkey).arg("-signature").arg(&sp).arg(&dp);
        sys::capture(&mut c, None, Some(Duration::from_secs(60))).is_ok_and(|r| r.ok())
    }

    /// Fetch the manifest and its detached signature; refuse if unverified.
    pub fn load_manifest(&self, source: Option<&str>) -> Res<Value> {
        let source = source.unwrap_or(&self.manifest);
        let data = http::fetch(source).map_err(|e| Fault::Refused(format!("couldn't fetch the release manifest: {e}")))?;
        let sig = http::fetch(&format!("{source}.sig")).map_err(|e| Fault::Refused(format!("no signature alongside manifest: {e}")))?;
        if !self.verify(&data, &sig) {
            return refused(format!(
                "manifest signature INVALID: {source} isn't signed by the release key this system trusts ({}) — it was \
                 tampered with, or signed with another key (after a key change, the manifest signed with the new key has \
                 to be published first)", self.pubkey.display()));
        }
        serde_json::from_slice::<Value>(&data).ok().filter(Value::is_object)
            .ok_or_else(|| Fault::Refused("the signed manifest isn't valid JSON".into()))
    }

    /// The signed manifest's kernel for THIS machine — never another
    /// architecture's. A manifest names one per architecture, {"kernel":
    /// {"x86_64": {…}, "aarch64": {…}}}; every manifest from before ARM has a
    /// single block, the x86_64 kernel, and still reads as that.
    /// A board that starts the kernel its own firmware loads (a card image's
    /// flavour, the Raspberry Pi) is offered none: it couldn't start ours.
    pub fn kernel_block(&self, m: &Value) -> Option<Map<String, Value>> {
        let flavour = read(&self.lists.join("flavour.conf")).unwrap_or_default();
        if assignments(&flavour).any(|(k, v)| k == "IMAGE" && !v.is_empty()) { return None; }
        let k = m.get("kernel")?.as_object()?;
        if k.contains_key("version") {
            return (self.machine == "x86_64").then(|| k.clone());
        }
        k.get(&self.machine)?.as_object().cloned()
    }

    // --- check (read-only; safe for an agent to poll) -------------------------------------------

    /// What the signed manifest offers against what this system runs. Reads the
    /// manifest (and, with `system`, a copy of pacman's databases) — changes
    /// nothing, fetches no release.
    pub fn check(&self, source: Option<&str>, system: bool) -> Res<Value> {
        let m = self.load_manifest(source)?;
        let mut domains = Map::new();
        let v = &m["veloguard"];
        let (commit, latest) = (v["commit"].as_str().unwrap_or(""), v["version"].as_str());
        domains.insert("veloguard".into(), if sha(commit) {
            let have = self.installed_commit();
            let same = !have.is_empty() && commit.starts_with(&have);
            let older = self.known_older(commit, &have);
            let mut d = json!({
                "current": if have.is_empty() { format!("{} (as installed)", self.version()) } else { short(&have).into() },
                "latest": latest.map_or(short(commit).to_string(), |l| format!("{l} ({})", short(commit))),
                "commit": commit, "update_available": !same && !older});
            if older && !same { d["note"] = json!("an older release than this system runs — not offered"); }
            d
        } else {
            json!({"current": self.version(), "latest": latest, "update_available": false,
                   "note": "the signed manifest names no release commit yet"})
        });
        let ours = self.local_kernel();
        let offers = m.get("kernel").is_some_and(|k| !k.is_null() && *k != json!({}));
        let lat = self.kernel_block(&m).and_then(|k| k.get("version").and_then(Value::as_str).map(str::to_string)).filter(|l| !l.is_empty());
        domains.insert("kernel".into(), if offers {
            let new = lat.as_ref().is_some_and(|l| if ours == "none" { !self.older_than_running(l) } else { vercmp(l, &ours).is_gt() });
            let mut d = json!({"current": ours, "latest": lat, "update_available": new});
            if lat.is_none() { d["note"] = json!(format!("the signed manifest has no VeloGuard kernel for this machine ({})", self.machine)); }
            d
        } else if ours == "none" {
            // No kernel in the signed manifest at all: the VeloGuard kernel channel
            // is retired (2026-12-06) and the distribution's kernel is the one to
            // run. Say that, instead of "none → None".
            let run = self.running_kernel();
            json!({"current": if run.is_empty() { "unknown".into() } else { run }, "latest": "not offered", "update_available": false,
                   "note": "no VeloGuard kernel is offered — the distribution's kernel stays"})
        } else {
            json!({"current": ours, "latest": "not offered", "update_available": false,
                   "note": format!("the VeloGuard kernel channel is retired — {ours} gets no more fixes: boot the \
                                    distribution's kernel (linux) and remove linux-veloguard")})
        });
        if system {
            domains.insert("system".into(), match self.pending_packages(None) {
                Ok(p) => json!({"current": "", "latest": format!("{} package{} to upgrade", p.len(), plural(p.len())),
                                "packages": p.len(), "update_available": !p.is_empty()}),
                Err(e) => json!({"current": "", "latest": "", "update_available": null, "error": e.to_string()}),
            });
        }
        Ok(json!({"verified": true, "domains": domains}))
    }

    /// True when the repository this machine already fetched shows `commit` is
    /// older than `have` (a stale or replayed manifest). Looks, doesn't fetch.
    fn known_older(&self, commit: &str, have: &str) -> bool {
        let repo = self.cache.join("repo.git");
        !have.is_empty() && repo.join("objects").is_dir() && git_ok(&repo, &["merge-base", "--is-ancestor", commit, have])
    }

    // --- veloguard: the signed release's git commit, put on the system ----------------------------

    /// upgrade.conf: read, never sourced; a value that isn't plainly valid is ignored.
    pub fn settings(&self) -> Settings {
        let mut s = Settings { repo_url: self.repo_url.clone(), branch: "main".into(), allow_unsigned: false };
        let plain = |v: &str, more: &[u8]| !v.is_empty() && v.bytes().all(|b| b.is_ascii_alphanumeric() || more.contains(&b));
        for (k, v) in assignments(&read(&self.conf).unwrap_or_default()) {
            match k {
                "REPO_URL" if ["https://", "file:///", "/"].iter().any(|p| v.strip_prefix(p).is_some_and(|r| plain(r, b"._~:/@%+-"))) => s.repo_url = v.into(),
                "BRANCH" if plain(v, b"._/-") && !v.starts_with('-') => s.branch = v.into(),
                "ALLOW_UNSIGNED" if v == "yes" || v == "no" => s.allow_unsigned = v == "yes",
                _ => {}
            }
        }
        s
    }

    fn deployed(&self) -> Option<Value> { read_json(&self.state.join("manifest.json")).filter(Value::is_object) }

    fn last_run(&self) -> Option<Value> { read_json(&self.state.join("last-run.json")).filter(Value::is_object) }

    /// The commit the last update put on this system ('' when none has).
    pub fn deployed_commit(&self) -> String {
        self.deployed().and_then(|m| m["commit"].as_str().filter(|c| hex(c, 7, 64)).map(str::to_string)).unwrap_or_default()
    }

    /// The commit this system's ISO was built from, when the build recorded it
    /// (git rev-parse --short: maybe abbreviated); '' otherwise.
    fn built_commit(&self) -> String {
        read(&self.build_stamp).and_then(|t| t.lines().nth(1).map(|c| c.trim().to_string())).filter(|c| hex(c, 7, 40)).unwrap_or_default()
    }

    /// The VeloGuard this system runs: the last update's, else its ISO's.
    pub fn installed_commit(&self) -> String {
        Some(self.deployed_commit()).filter(|c| !c.is_empty()).unwrap_or_else(|| self.built_commit())
    }

    /// Which disc this system came from (iso/flavours/), as the layout recorded
    /// it. An update lays the same flavour out again; a system from before
    /// flavours is regular.
    pub fn flavour(&self) -> String {
        let text = read(&self.lists.join("flavour.conf")).unwrap_or_default();
        assignments(&text).find(|(k, v)| *k == "FLAVOUR" && !v.starts_with('-') && !v.is_empty()
                                && v.bytes().all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'-')))
            .map_or("regular".into(), |(_, v)| v.to_string())
    }

    /// iso/install-tree.sh of the release, over `src`.
    fn lay_out(&self, rel_tree: &Path, src: &Path, dest: &Path, lenient: bool) -> Res<Done> {
        let mut c = sys::command(&["bash"]);
        c.arg(rel_tree.join("iso/install-tree.sh")).arg("--src").arg(src).arg("--root").arg(dest).args(["--mode", "installed"]);
        if lenient { c.arg("--lenient"); }
        // (only when it isn't the regular one: a release from before flavours
        // takes no --flavour, and its one layout is the regular one)
        let f = self.flavour();
        if f != "regular" { c.args(["--flavour", &f]); }
        sys::capture(&mut c, None, None).map_err(Fault::from)
    }

    /// The release to install, verified and exported to the cache. Signed by
    /// default: the commit the manifest names. A development machine may follow a
    /// branch (allow_unsigned) or a checkout of its own (source).
    pub fn fetch_release(&self, w: &Wanted) -> Res<Release> {
        let cfg = self.settings();
        let (url, branch) = (cfg.repo_url.clone(), w.branch.clone().unwrap_or(cfg.branch));
        if branch.is_empty() || branch.starts_with('-') || !branch.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b)) {
            return refused(format!("bad branch name '{branch}'"));
        }
        let unsigned = w.allow_unsigned || cfg.allow_unsigned;
        if w.source.is_none() && !unsigned && !self.pubkey.exists() {
            return not_offered(format!("no release key pinned yet ({}) — see keys/SIGNING.md", self.pubkey.display()));
        }
        if !have("git") { return refused("git is missing (pacman -S git)"); }
        // root writes it, anyone may read it (it's the public release): pacman
        // reads the release's own packages as its unprivileged download user
        std::fs::create_dir_all(&self.cache)?;
        std::fs::set_permissions(&self.cache, std::fs::Permissions::from_mode(0o755))?;
        let work = self.cache.join("work");
        let _ = std::fs::remove_dir_all(&work);
        let tree = work.join("tree");
        std::fs::create_dir_all(&tree)?;
        let mut notes = Vec::new();
        let heads = format!("+refs/heads/{branch}:refs/remotes/origin/{branch}");
        let (repo, commit, how);

        if let Some(src) = &w.source {
            repo = std::fs::canonicalize(src).unwrap_or_else(|_| PathBuf::from(src));
            if !repo.join(".git").exists() { return refused(format!("{} isn't a git checkout", repo.display())); }
            commit = git(&repo, &["rev-parse", "HEAD"])?;
            copy_checkout(&repo, &tree)?;
            how = format!("the checkout at {}, unsigned (your choice)", repo.display());
            if !git_try(&repo, &["status", "--porcelain"]).is_empty() {
                notes.push(format!("{} has changes that aren't committed — they go in too", repo.display()));
            }
        } else {
            repo = self.cache.join("repo.git");
            if !repo.join("objects").is_dir() {
                let _ = std::fs::remove_dir_all(&repo);
                git(&self.cache, &["init", "-q", "--bare", "repo.git"])?;
            }
            let set = if git_ok(&repo, &["remote", "get-url", "origin"]) { "set-url" } else { "add" };
            git(&repo, &["remote", set, "origin", &url])?;
            if unsigned {
                git_fetch(&repo, &url, &["--prune", "origin", &heads])?;
                commit = git_try(&repo, &["rev-parse", "-q", "--verify", &format!("refs/remotes/origin/{branch}^{{commit}}")]);
                if commit.is_empty() { return refused(format!("{url} has no branch {branch}")); }
                how = format!("branch {branch} of {url}, UNSIGNED (your choice)");
                notes.push(format!("no signature check: whoever can push to {branch} gets root on this machine"));
            } else {
                let m = self.load_manifest(w.manifest.as_deref())?; // verified, or it's an error
                let v = &m["veloguard"];
                commit = v["commit"].as_str().unwrap_or("").to_string();
                if !sha(&commit) {
                    return not_offered("the signed manifest names no release commit yet (veloguard.commit — keys/SIGNING.md)");
                }
                if !git_ok(&repo, &["fetch", "-q", "origin", &commit]) {
                    git_fetch(&repo, &url, &["--prune", "origin", &heads])?;
                }
                if !git_ok(&repo, &["cat-file", "-e", &format!("{commit}^{{commit}}")]) {
                    return refused(format!("the signed release names {}, which {url} doesn't have", short(&commit)));
                }
                how = format!("the signed release{}", v["version"].as_str().map(|v| format!(" {v}")).unwrap_or_default());
            }
            export(&repo, &commit, &tree)?;
        }
        if !tree.join("iso/install-tree.sh").is_file() || deployer(&tree).is_none() {
            return refused(format!("{} predates this updater (it has no iso/install-tree.sh) — refused", short(&commit)));
        }
        let mut rel = Release { commit, how, tree, installed: String::new(), log: vec![], notes, current: false, base: None,
                                staged: Default::default() };
        let floor = self.installed_commit();
        let known = |c: &str| if c.is_empty() { String::new() } else {
            git_try(&repo, &["rev-parse", "-q", "--verify", &format!("{c}^{{commit}}")])
        };
        let mut full = known(&floor);
        if !floor.is_empty() && full.is_empty() && w.source.is_none() {
            // fetched by its hash, an older release brings no newer history along:
            // learn the branch too, so "older" is told apart from "unknown"
            git_ok(&repo, &["fetch", "-q", "--prune", "origin", &heads]);
            full = known(&floor);
        }
        rel.installed = if full.is_empty() { floor.clone() } else { full.clone() };
        let place = if w.source.is_some() { "this checkout" } else { &url };
        if !floor.is_empty() && full.is_empty() { // never backwards — and unknown might be
            if w.source.is_none() && !w.allow_downgrade {
                return refused(format!("{place} doesn't know the installed {}, so there's no telling whether {} is newer. \
                                        Refused (--allow-downgrade if you mean it)", short(&floor), short(&rel.commit)));
            }
            rel.notes.push(format!("{place} doesn't know the installed {}: can't tell newer from older", short(&floor)));
        } else if !full.is_empty() && full != rel.commit {
            if git_ok(&repo, &["merge-base", "--is-ancestor", &full, &rel.commit]) {
                rel.log = git_try(&repo, &["log", "--oneline", "--no-decorate", &format!("{full}..{}", rel.commit)])
                    .lines().map(str::to_string).collect();
            } else if !w.allow_downgrade {
                let older = git_ok(&repo, &["merge-base", "--is-ancestor", &rel.commit, &full]);
                let (is, what) = if older { ("older than", "a downgrade") } else { ("not a descendant of", "another line of history") };
                return refused(format!("{} is {is} the installed {} — {what}. Refused (--allow-downgrade if you mean it)",
                                       short(&rel.commit), short(&full)));
            } else {
                rel.notes.push(format!("{} doesn't descend from the installed {} (--allow-downgrade)", short(&rel.commit), short(&full)));
            }
        }
        // a checkout can differ from its commit: it's always laid down
        rel.current = full == rel.commit && w.source.is_none();
        // The first update of an ISO install: the release it was built from, laid
        // out, tells your edits apart from files that are merely old.
        if self.deployed_commit().is_empty() && !full.is_empty() && !rel.current {
            rel.base = self.lay_out_base(&rel, &repo, &full);
        }
        Ok(rel)
    }

    fn lay_out_base(&self, rel: &Release, repo: &Path, commit: &str) -> Option<PathBuf> {
        let work = rel.tree.parent()?;
        let (src, base) = (work.join("base-src"), work.join("base"));
        let ok = export(repo, commit, &src).is_ok() && self.lay_out(&rel.tree, &src, &base, true).is_ok_and(|d| d.ok());
        let _ = std::fs::remove_dir_all(&src);
        if !ok { let _ = std::fs::remove_dir_all(&base); }
        ok.then_some(base)
    }

    /// The release laid out as an installed system has it (once a run).
    fn stage(&self, rel: &Release) -> Res<PathBuf> {
        if let Some(s) = rel.staged.get() { return Ok(s.clone()); }
        let stage = rel.tree.with_file_name("stage");
        let _ = std::fs::remove_dir_all(&stage);
        let d = self.lay_out(&rel.tree, &rel.tree, &stage, false)?;
        if !d.ok() {
            return refused(format!("couldn't lay out {} — nothing on the system was changed. ({})", short(&rel.commit), sys::tail(&d.complaint(), 300)));
        }
        Ok(rel.staged.get_or_init(|| stage).clone())
    }

    /// Put the release on the system, keeping everyone's changes — the rules are
    /// the release's own sysdeploy's.
    pub fn apply_veloguard(&self, rel: &Release, dry: bool) -> Res<String> {
        if rel.current { return Ok(format!("veloguard: up to date ({})", short(&rel.commit))); }
        let stage = self.stage(rel)?;
        // The deployer is the release's: its compiled guard, as it will be
        // installed — or the script, in a release from before it was compiled.
        let guard = stage.join("opt/veloguard/bin/veloguard");
        let mut c = if compiled(&guard) {
            let mut c = sys::command(&[&guard]);
            c.arg("sysdeploy");
            c
        } else {
            let mut c = sys::command(&["python3", "-I"]);
            c.arg(deployer(&rel.tree).unwrap_or_default());
            c
        };
        c.arg("--stage").arg(&stage).arg("--root").arg(&self.root).arg("--state").arg(&self.state).args(["--commit", &rel.commit]);
        if let Some(b) = &rel.base { c.arg("--base").arg(b); }
        if dry { c.arg("--dry-run"); } else { std::fs::create_dir_all(&self.state)?; }
        // the release's files before this one (an ISO install: the ISO's release)
        let mut before: BTreeSet<String> = self.release_files().into_keys().collect();
        if let (true, Some(b)) = (before.is_empty(), &rel.base) { before = sysdeploy::walk(b)?.into_keys().collect(); }
        let d = sys::capture(&mut c, None, None)?;
        if !d.ok() {
            return refused(format!("the deploy stopped: {}{}", sys::tail(&d.complaint(), 400),
                                   if dry { "" } else { " — what it did so far is undone by: veloguard-update rollback" }));
        }
        let mut out = vec![format!("veloguard → {}: {}", short(&rel.commit), d.text().trim())];
        if !dry {
            out.extend(self.after_deploy());
            out.extend(self.reseal(&before, None, true));
            self.log(&format!("VeloGuard updated to {} ({})", rel.commit, rel.how));
        }
        Ok(out.join("\n"))
    }

    /// What the deployed release put where (sysdeploy's record), by path below the root.
    fn release_files(&self) -> Tree {
        sysdeploy::tree_from(self.deployed().as_ref().and_then(|m| m.get("files")))
    }

    // --- the guard's own integrity baseline ---------------------------------------------------------

    /// The guard's files now, as the check that runs here sees them: the
    /// installed one's view (after a deploy, the new release's: it may cover
    /// other files than this program knows of), asked for a first baseline into
    /// a scratch file — no audit entry, the real baseline untouched.
    fn guard_files(&self) -> BTreeMap<String, String> {
        if let Some(c) = &self.covered { return integrity::snapshot(&c.iter().map(String::as_str).collect::<Vec<_>>()); }
        let asked = || {
            let check = self.home.join("bin/veloguard-integrity");
            let md = std::fs::metadata(&check).ok()?;
            use std::os::unix::fs::MetadataExt;
            if md.uid() != 0 || md.mode() & 0o022 != 0 || !compiled(&check) { return None; }
            let d = sys::TempDir::new("vg-integrity-").ok()?;
            let scratch = d.join("now.json");
            let mut c = sys::command(&[&check]);
            c.arg("check").env("VELOGUARD_BASELINE", &scratch);
            sys::capture(&mut c, None, Some(Duration::from_secs(900))).ok().filter(Done::ok)?;
            integrity::baseline(&scratch)
        };
        asked().unwrap_or_else(|| integrity::snapshot(integrity::COVERED))
    }

    /// `veloguard integrity reseal`: re-seal the guard's files that are exactly
    /// what the deployed release put there. Anything else stays reported.
    pub fn reseal_to_release(&self) -> Vec<String> {
        let files = self.release_files();
        if files.is_empty() { return vec!["no VeloGuard update on record — nothing to compare the guard's files with".into()]; }
        if integrity::baseline(&self.baseline).is_none() { return vec!["no baseline yet — the next check takes one".into()]; }
        let mut out = self.reseal(&files.into_keys().collect(), None, false);
        if !out.iter().any(|l| l.trim_start().starts_with("integrity: re-sealed")) {
            out.insert(0, "the baseline already expects the deployed release's files".into());
        }
        out
    }

    /// The guard's integrity baseline after a deploy or a rollback. Sealed as
    /// they are now: a guard file that is exactly what the deployed release put
    /// there (whichever update put it there), our own .vgnew beside an edited
    /// config, a file the release took away. Every other difference keeps the old
    /// expectation, so a change no update explains is still an incident at the
    /// next check: an update never blesses an edit nobody made through it. A
    /// deploy keeps the baseline it replaces in its backup; rolling it back puts
    /// those expectations back for the files the rollback restored, so update +
    /// rollback doesn't bless a copy it put back either. `before`: the release's
    /// paths before this run; `rollback`: {path: expectation} from the backup.
    fn reseal(&self, before: &BTreeSet<String>, rollback: Option<BTreeMap<String, Option<String>>>, keep: bool) -> Vec<String> {
        let after = self.release_files();
        let explained = |path: &str, now: Option<&str>| {
            let Some(rel) = Path::new(path).strip_prefix(&self.root).ok().map(|r| r.to_string_lossy().into_owned()) else { return false };
            let base = rel.strip_suffix(".vgnew").filter(|b| !b.is_empty());
            match (now, base) {
                (Some(d), _) => after.get(&rel).or_else(|| after.get(base?)).and_then(Entry::digest).as_deref() == Some(d),
                (None, Some(b)) => after.contains_key(b) || before.contains(b), // our .vgnew, merged and deleted
                (None, None) => before.contains(&rel) && !after.contains_key(&rel), // gone from the release, and gone
            }
        };
        let done = (|| -> Result<Option<Resealed>, String> {
            if keep && rollback.is_none() && self.baseline.is_file() { // what a rollback puts back
                let kept = self.backup_of(&self.last_run().ok_or("no record of the last run")?).ok_or("the last run has no backup")?;
                let data = std::fs::read(&self.baseline).map_err(|e| e.to_string())?;
                sys::write_file(&kept.join("integrity.json"), &data, 0o600).map_err(|e| e.to_string())?;
            }
            integrity::reseal(&self.baseline, &self.guard_files(), &explained, rollback.as_ref()).map_err(|e| e.to_string())
        })();
        let r = match done {
            Err(e) => return vec![format!("  ! integrity: couldn't re-seal its baseline ({e}) — the next check reports this update's \
                                           files: look, then sudo veloguard integrity update")],
            Ok(None) => return vec![], // no baseline yet: the first check takes one
            Ok(Some(r)) => r,
        };
        if !r.sealed.is_empty() {
            let some = |v: &[String]| v.iter().take(500).cloned().collect::<Vec<_>>();
            audit::record(json!({"control": "integrity", "action": "reseal", "by": "veloguard-update", "rollback": rollback.is_some(),
                                 "sealed": some(&r.sealed), "still": some(&r.still), "result": "ok"}));
        }
        let mut out = vec![];
        if !r.sealed.is_empty() {
            let what = if rollback.is_some() { "what the rollback put back" } else if keep { "what the update put there" }
                       else { "exactly the deployed release's" };
            out.push(format!("  integrity: re-sealed {} guard file(s) — {what}", r.sealed.len()));
        }
        if !r.still.is_empty() {
            out.push(format!("  ! integrity: {} guard file(s) differ from the baseline and no update explains them — still reported. \
                              Look: sudo veloguard integrity check (your own changes? then: sudo veloguard integrity update)", r.still.len()));
        }
        out
    }

    fn backup_of(&self, run: &Value) -> Option<PathBuf> { sysdeploy::backup_of(&self.state, run).filter(|b| b.is_dir()) }

    /// A path below the root the way the integrity baseline names it.
    fn key(&self, rel: &str) -> String {
        let p = self.root.join(rel);
        let real = if p.is_symlink() { None } else { std::fs::canonicalize(&p).ok() };
        real.unwrap_or(p).to_string_lossy().into_owned()
    }

    /// What rolling back `run` puts at each path it touched (None: nothing).
    fn rollback_restores(&self, run: &Value) -> BTreeMap<String, Option<String>> {
        let backup = self.backup_of(run);
        run["actions"].as_array().into_iter().flatten().filter_map(|a| {
            let rel = a["path"].as_str()?;
            Some(match a["op"].as_str()? {
                "add" => (rel.to_string(), None),
                "vgnew" => (format!("{rel}.vgnew"), None),
                "replace" | "remove" => (rel.to_string(), backup.as_ref().and_then(|b| digest(&b.join("files").join(rel)))),
                _ => return None,
            })
        }).collect()
    }

    /// For each file the rollback did put back: what the baseline expected
    /// before the update (nothing when that update kept no baseline).
    fn expectations_put_back(&self, pre: Option<BTreeMap<String, String>>, restores: &BTreeMap<String, Option<String>>)
        -> BTreeMap<String, Option<String>> {
        let Some(pre) = pre else { return BTreeMap::new() };
        restores.iter().filter(|(rel, want)| digest(&self.root.join(rel)) == **want)
            .map(|(rel, _)| (self.key(rel), pre.get(&self.key(rel)).cloned())).collect()
    }

    // --- after a deploy ----------------------------------------------------------------------------------

    /// A running system (not an image, not a chroot)?
    fn booted(&self) -> bool {
        !self.quiet && self.root == Path::new("/") && Path::new("/run/systemd/system").is_dir()
            && !sys::quiet(&["systemd-detect-virt", "-q", "--chroot"])
    }

    /// Make the running system see the new files, and say what's left to do.
    fn after_deploy(&self) -> Vec<String> {
        let Some(run) = self.last_run() else { return vec![] };
        let (mut changed, mut kept) = (Vec::new(), Vec::new());
        for a in run["actions"].as_array().into_iter().flatten() {
            if let Some(p) = a["path"].as_str() { if a["op"] == "vgnew" { kept.push(p) } else { changed.push(p) } }
        }
        let has = |prefix: &str| changed.iter().any(|p| p.starts_with(prefix));
        let mut notes = vec![];
        if self.booted() {
            if has("etc/systemd/system/") {
                sys::quiet(&["systemctl", "daemon-reload"]);
                for unit in ["veloguard-firewall.service", "veloguard-honeypot.service"] {
                    if changed.iter().any(|p| p.strip_prefix("etc/systemd/system/") == Some(unit)) { sys::quiet(&["systemctl", "try-restart", unit]); }
                }
            }
            if has("etc/systemd/user/") || has("usr/share/veloguard/agents/") { // everyone's user manager
                let users = run_text(&["loginctl", "list-users", "--no-legend"]);
                for who in users.lines().filter_map(|l| l.split_whitespace().nth(1)).collect::<BTreeSet<_>>() {
                    let at = format!("{who}@");
                    if has("etc/systemd/user/") { sys::quiet(&["systemctl", "--user", "-M", &at, "daemon-reload"]); }
                    // their agents keep a copy of the plugin: the new one, now (not at next login)
                    if has("usr/share/veloguard/agents/") {
                        sys::quiet(&["systemctl", "--user", "-M", &at, "start", "--no-block", "veloguard-agent-refresh.service"]);
                    }
                }
            }
            if has("etc/tmpfiles.d/") { sys::quiet(&["systemd-tmpfiles", "--create"]); }
            if has("etc/udev/rules.d/") { sys::quiet(&["udevadm", "control", "--reload"]); }
            if has("etc/sysctl.d/") { sys::quiet(&["sysctl", "--system"]); }
        } else {
            notes.push("  (not a running system: services pick the changes up at the next boot)".into());
        }
        if has("usr/share/gnome-shell/extensions/veloguard@") {
            notes.push("  GNOME: log out and back in to load the new VeloGuard extension".into());
        }
        if has("etc/dconf/") && !self.quiet { // GNOME's defaults, compiled
            sys::quiet(&["dconf", "update", &self.root.join("etc/dconf/db").to_string_lossy()]);
        }
        let schemas = "usr/share/glib-2.0/schemas/";
        if has(schemas) && !self.quiet { // (GNOME's login screen reads ours from here)
            sys::quiet(&["glib-compile-schemas", &self.root.join(schemas).to_string_lossy()]);
        }
        if has("etc/NetworkManager/conf.d/") {
            notes.push("  NetworkManager's settings changed: they apply after systemctl reload NetworkManager".into());
        }
        if !kept.is_empty() {
            notes.push("  your edits are kept; the new versions are beside them — compare when you like:".into());
            notes.extend(kept.iter().map(|p| format!("    diff -u /{p} /{p}.vgnew")));
        }
        notes
    }

    /// Put back what the last VeloGuard update changed (files: pacman has no undo).
    pub fn rollback(&self) -> Res<String> {
        let Some(run) = sysdeploy::undoable(&self.state) else {
            return refused("nothing to roll back — no VeloGuard update that changed something is on record (or it was rolled back already)");
        };
        let before: BTreeSet<String> = self.release_files().into_keys().collect();
        let restores = self.rollback_restores(&run);
        let pre = self.backup_of(&run).and_then(|b| integrity::baseline(&b.join("integrity.json")));
        let said = sysdeploy::rollback(&self.root, &self.state).map_err(|e| Fault::Refused(format!("rollback: {e}")))?;
        if self.booted() { sys::quiet(&["systemctl", "daemon-reload"]); }
        self.log(&format!("VeloGuard rolled back: {}", said.lines().next().unwrap_or("done")));
        let mut out = vec![said.trim().to_string()];
        out.extend(self.reseal(&before, Some(self.expectations_put_back(pre, &restores)), true));
        out.push("(packages pacman upgraded stay upgraded — pacman has no undo)".into());
        Ok(out.join("\n"))
    }

    /// Your config files that an update left its own version beside (.vgnew,
    /// pacman's rule), not merged yet: kept on the list until they are — a
    /// release's policy you never take in is worth more than the deploy's one
    /// note. From the deployed release's own file list: nothing is scanned.
    pub fn pending_merges(&self) -> Vec<String> {
        self.release_files().keys().filter(|r| self.root.join(format!("{r}.vgnew")).is_file()).map(|r| format!("/{r}")).collect()
    }

    /// What this system runs: VeloGuard's commit and last update, a staged kernel.
    pub fn status(&self) -> String {
        let mut out = vec![];
        match self.deployed().filter(|m| m["commit"].is_string()) {
            Some(m) => out.push(format!("veloguard: {}, updated {} ({} files)", short(m["commit"].as_str().unwrap_or("")),
                                        m["time"].as_str().unwrap_or("?"), m["files"].as_object().map_or(0, Map::len))),
            None => {
                let built = read(&self.build_stamp).and_then(|t| t.lines().next().map(|l| l.trim().to_string())).unwrap_or_default();
                let c = self.built_commit();
                out.push(format!("veloguard: as installed{}{} — never updated",
                                 if built.is_empty() { String::new() } else { format!(" from an ISO built {built}") },
                                 if c.is_empty() { String::new() } else { format!(" ({c})") }));
            }
        }
        if let Some(run) = sysdeploy::undoable(&self.state) {
            let n = |op: &str| run["actions"].as_array().into_iter().flatten().filter(|a| a["op"] == op).count();
            out.push(format!("  last update: {} new, {} replaced, {} kept (.vgnew), {} removed — undo: veloguard-update rollback",
                             n("add"), n("replace"), n("vgnew"), n("remove")));
        }
        let waiting = self.pending_merges();
        if !waiting.is_empty() {
            out.push(format!("  {} of your config file(s) have an update waiting beside them — compare, take what you want, then \
                              delete the .vgnew:", waiting.len()));
            out.extend(waiting.iter().map(|p| format!("    diff -u {p} {p}.vgnew")));
        }
        let f = self.flavour();
        if f != "regular" { out.push(format!("  the {f} flavour (iso/flavours/{f}): updates keep it")); }
        let cfg = self.settings();
        if cfg.allow_unsigned {
            out.push(format!("  follows {} of {} UNSIGNED ({})", cfg.branch, cfg.repo_url, self.conf.display()));
        } else if cfg.repo_url != REPO_URL {
            out.push(format!("  fetches from {} ({})", cfg.repo_url, self.conf.display()));
        }
        let k = self.local_kernel();
        let staged = self.kernel_pending().map(|p| format!("; v{} staged — installs at a restart you confirm", p["version"].as_str().unwrap_or("?")));
        out.push(format!("kernel: {}{}", if k == "none" { format!("the distribution’s, {}", self.release) } else { k }, staged.unwrap_or_default()));
        out.join("\n")
    }

    /// The release in flight goes (the repository stays: the next fetch is small).
    pub fn cleanup(&self) { let _ = std::fs::remove_dir_all(self.cache.join("work")); }

    fn log(&self, msg: &str) {
        if !self.quiet { sys::quiet(&["logger", "-t", "veloguard-update", msg]); }
    }

    /// One update at a time: held until the result is dropped.
    pub fn lock(&self) -> Res<Held> {
        let f = std::fs::OpenOptions::new().write(true).create(true).truncate(false).open(&self.lock)
            .map_err(|e| Fault::Refused(format!("{}: {e}", self.lock.display())))?;
        match f.try_lock() {
            Ok(()) => Ok(Held(f)),
            Err(std::fs::TryLockError::WouldBlock) => refused("another update is running"),
            Err(std::fs::TryLockError::Error(e)) => Err(e.into()),
        }
    }

    // --- system: Arch underneath ---------------------------------------------------------------------------

    fn need_pacman(&self) -> Res<()> {
        if have(&self.pacman) && self.pacman_conf.is_file() { Ok(()) } else { not_offered("there's no pacman here (not an Arch system)") }
    }

    /// This run's pacman.conf: the system's, plus the release's own packages
    /// (iso/pkgs: the Hyprland fork, Albert) as a repository — so when Arch moves
    /// a library they link, the release's rebuild goes in the same transaction
    /// instead of blocking it. (Trusted as the release is: its commit pins them.)
    fn with_pacman_conf<T>(&self, rel: Option<&Release>, f: impl FnOnce(&str) -> Res<T>) -> Res<T> {
        let mut text = std::fs::read_to_string(&self.pacman_conf)?;
        if let Some(pkgs) = rel.map(|r| r.tree.join("iso/pkgs")) {
            let db = std::fs::read_dir(&pkgs).into_iter().flatten().flatten().any(|e| e.file_name().to_string_lossy().contains(".db"));
            if db && !text.lines().any(|l| l.starts_with("[veloguard]")) {
                text += &format!("\n[veloguard]\nSigLevel = Optional TrustAll\nServer = file://{}\n", pkgs.display());
            }
        }
        let d = sys::TempDir::new("veloguard-pacman.")?;
        let conf = d.join("pacman.conf");
        std::fs::write(&conf, text)?;
        f(&conf.to_string_lossy())
    }

    /// Packages the release newly lists — never one you removed: only names new
    /// since the lists of the release this system has, as this system's flavour
    /// has them (the release laid out: its own lists), and a desktop's stack only
    /// where that desktop is.
    fn new_packages(&self, rel: Option<&Release>) -> Vec<String> {
        let Some(rel) = rel else { return vec![] };
        let staged = self.stage(rel).ok().map(|s| s.join("usr/share/veloguard")); // (else the source lists)
        let names = |f: &Path| -> Option<BTreeSet<String>> {
            Some(read(f)?.lines().flat_map(|l| l.split('#').next().unwrap_or("").split_whitespace().map(str::to_string).collect::<Vec<_>>()).collect())
        };
        let mut new = BTreeSet::new();
        for (name, path, only_with) in [("packages.desktop", "desktop/packages.desktop", Some("hyprland")),
                                        ("packages.gnome", "desktop/packages.gnome", Some("gnome-shell")),
                                        ("packages.extra", "iso/packages.extra", None)] {
            let Some(old) = names(&self.lists.join(name)) else { continue };
            let Some(cur) = staged.as_ref().and_then(|s| names(&s.join(name))).or_else(|| names(&rel.tree.join(path))) else { continue };
            if only_with.is_some_and(|w| !sys::quiet(&[&self.pacman, "-T", w])) { continue; }
            new.extend(cur.difference(&old).cloned());
        }
        new.into_iter().filter(|p| !sys::quiet(&[self.pacman.as_str(), "-Qq", p])).collect()
    }

    /// What pacman -Syu would upgrade ("name old -> new"), asked of a COPY of the
    /// sync databases, the way checkupdates does: refreshing the system's own
    /// without upgrading is how partial upgrades start. Needs root.
    pub fn pending_packages(&self, rel: Option<&Release>) -> Res<Vec<String>> {
        self.need_pacman()?;
        if !self.as_root { return refused("root is needed to look at package updates"); }
        self.with_pacman_conf(rel, |conf| {
            let db = sys::TempDir::new("veloguard-db.")?;
            std::fs::set_permissions(&db.0, std::fs::Permissions::from_mode(0o755))?; // pacman downloads as its own user
            let local = db.join("local");
            symlink(&self.pacman_db, &local)?;
            let dir = db.0.to_string_lossy();
            let d = run(&[&self.pacman, "--config", conf, "--dbpath", &dir, "--logfile", "/dev/null", "-Sy"]).and_then(|d| {
                if !d.ok() { return refused(format!("couldn't refresh a copy of the package databases (offline?) {}", sys::tail(&d.complaint(), 200))); }
                run(&[&self.pacman, "--config", conf, "--dbpath", &dir, "-Qu"])
            });
            let _ = std::fs::remove_file(&local); // (the link, before the folder goes)
            Ok(d?.text().lines().filter(|l| !l.trim().is_empty() && !l.contains("[ignored]")).map(str::to_string).collect())
        })
    }

    /// pacman -Syu (and the packages this release newly lists), on the terminal:
    /// pacman shows what it does and, without `yes`, asks.
    pub fn upgrade_system(&self, rel: Option<&Release>, yes: bool, dry: bool) -> Res<String> {
        self.need_pacman()?;
        let new = self.new_packages(rel);
        if dry {
            let what = match self.pending_packages(rel) {
                Ok(p) if p.is_empty() => "nothing to upgrade".into(),
                Ok(p) => format!("{} package{} to upgrade", p.len(), plural(p.len())),
                Err(e) => format!("can't tell what's new ({e})"),
            };
            let adds = if new.is_empty() { String::new() } else { format!("; this release adds {}", new.join(" ")) };
            return Ok(format!("system: {what}{adds} (pacman -Syu)"));
        }
        let started = sys::now();
        self.with_pacman_conf(rel, |conf| {
            let mut c = sys::command(&[&self.pacman, "--config", conf, "-Syu"]);
            if yes { c.arg("--noconfirm"); }
            if !new.is_empty() { c.arg("--needed").args(&new); }
            if c.status().is_ok_and(|s| s.success()) { Ok(()) } else { refused(why_pacman_stopped(&self.pacman, conf, rel.is_some())) }
        })?;
        // /boot is FAT on UEFI machines: what a package hook has just moved into place
        // is empty on the disk until its entry is flushed (up to half a minute), and a
        // power cut then would leave no kernel or initramfs to start
        if let Ok(boot) = std::fs::File::open(self.root.join("boot")) {
            // SAFETY: a descriptor we own
            unsafe { libc::syncfs(boot.as_raw_fd()) };
        }
        let added = if new.is_empty() { String::new() } else { format!(", added {}", new.join(" ")) };
        let mut out = vec![format!("system: up to date (pacman -Syu){added}")];
        let pacnew = pacnew_since(&self.root.join("etc"), started);
        if !pacnew.is_empty() {
            out.push("  pacman left new versions of config you changed (.pacnew) — merge when you like:".into());
            out.extend(pacnew.iter().map(|p| format!("    {p}")));
        }
        self.log("system upgraded (pacman -Syu)");
        Ok(out.join("\n"))
    }

    // --- kernel: re-merged from source (the developer layout: a kernel tree) -----------------------------------

    /// Fetch the target upstream tag, re-merge our fragments, olddefconfig, build.
    /// Upstream integrity comes from git (and optionally `git verify-tag`).
    pub fn build_kernel(&self, dry: bool) -> Res<String> {
        let m = self.load_manifest(None)?;
        let k = self.kernel_block(&m).unwrap_or_default();
        let Some(tag) = ["tag", "base_tag"].iter().find_map(|n| k.get(*n)?.as_str()) else { return refused("manifest has no kernel tag") };
        if tag.starts_with('-') { return refused(format!("bad kernel tag '{tag}'")); }
        let top = self.home.parent().unwrap_or(Path::new("/"));
        if !top.join("Makefile").exists() || !top.join("Kconfig").exists() {
            return refused(format!("{} is not a kernel source tree — the source-build path is for the developer layout; installed \
                                    systems use the prebuilt package: veloguard-update kernel --apply", top.display()));
        }
        let jobs = std::thread::available_parallelism().map_or(4, |n| n.get()).to_string();
        let steps: [&[&str]; 5] = [
            &["git", "fetch", "--depth", "1", "origin", "tag", tag], &["git", "checkout", tag],
            &["scripts/kconfig/merge_config.sh", "-m", "arch/x86/configs/x86_64_defconfig", "veloguard/kernel/veloguardos-base.config",
              "veloguard/kernel/veloguardos-desktop.config", "veloguard/kernel/veloguardos-hardware.config"],
            &["make", "olddefconfig"], &["make", "-j", &jobs],
        ];
        let said = steps.map(|s| s.join(" "));
        if dry { return Ok(format!("[dry-run] kernel update steps:\n  {}", said.join("\n  "))); }
        for (s, words) in steps.iter().zip(&said) {
            let mut c = sys::command(s);
            c.current_dir(top);
            let d = sys::capture(&mut c, None, None)?;
            if !d.ok() { return refused(format!("kernel step failed: {words}\n{}", sys::tail(&d.err_text(), 400))); }
        }
        Ok(format!("kernel updated to {tag}:\n  {}", said.join("\n  ")))
    }

    // --- kernel: prebuilt, offline, apply-on-reboot (the shippable path) ------------------------------------------
    // Users don't compile. CI builds linux-veloguard once; the updater downloads
    // the SIGNED, hash-pinned package in the background and stages it. Applying
    // happens on the next reboot — and only if the person ticked the box on the
    // restart dialog.

    /// A verified kernel package waits: {"version", "package", …}. Read-only —
    /// safe for the restart dialog and agents to poll.
    pub fn kernel_pending(&self) -> Option<Value> {
        read_json(&self.kernel_stage.join("pending.json")).filter(Value::is_object)
    }

    /// The kernel's packages: itself, and (if published) its headers.
    fn kernel_artifacts(&self, k: &Map<String, Value>) -> Res<Vec<Artifact>> {
        let one = |k: &Map<String, Value>| {
            let s = |n: &str| k.get(n).and_then(Value::as_str).unwrap_or("").to_string();
            Artifact { package: s("package"), artifact: s("artifact"), sha256: s("sha256") }
        };
        let mut items = vec![one(k)];
        items.extend(k.get("headers").and_then(Value::as_object).map(one).filter(|h| !h.package.is_empty()));
        for it in &items {
            for arch in ["x86_64", "aarch64"] {
                if arch != self.machine && it.package.contains(&format!("-{arch}.pkg.tar")) {
                    return not_offered(format!("{} is a {arch} package and this machine is {} — refused (a manifest filed under the \
                                                wrong architecture)", it.package, self.machine));
                }
            }
            if it.package.is_empty() || it.artifact.is_empty() || it.sha256.is_empty() {
                return not_offered("manifest kernel block has no prebuilt artifact/sha256/package — the prebuilt channel isn't published yet");
            }
            if !package_name(&it.package) { return refused(format!("refusing odd package name '{}'", it.package)); }
            if !hex(&it.sha256, 64, 64) { return refused(format!("manifest sha256 for {} is malformed", it.package)); }
        }
        Ok(items)
    }

    /// Download + verify the prebuilt kernel (and its headers, so DKMS drivers
    /// like nvidia rebuild for it) named in the SIGNED manifest, and stage them.
    /// Does NOT arm the reboot — that's the person's opt-in at restart.
    pub fn stage_kernel(&self, source: Option<&str>, dry: bool) -> Res<String> {
        let pending_file = self.kernel_stage.join("pending.json");
        let forget = || { let _ = std::fs::remove_file(&pending_file); };
        let m = self.load_manifest(source)?; // verifies the signature first
        let Some(k) = self.kernel_block(&m) else {
            if !dry { forget(); } // nothing offered (any more): never install a stale stage
            return not_offered(format!("the signed manifest has no VeloGuard kernel for this machine ({})", self.machine));
        };
        let ver = k.get("version").and_then(Value::as_str).unwrap_or("").to_string();
        let items = self.kernel_artifacts(&k)?;
        let cur = self.local_kernel();
        if cur != "none" && !ver.is_empty() {
            match vercmp(&ver, &cur) {
                std::cmp::Ordering::Equal => return Ok(format!("kernel already at {ver} — nothing to stage")),
                // A validly-signed but OLD manifest (replayed, or a stale mirror)
                // must not walk anyone back onto a kernel with fixed CVEs.
                std::cmp::Ordering::Less => return refused(format!("manifest offers {ver} but {cur} is installed — downgrade refused")),
                _ => {}
            }
        }
        if cur == "none" && self.older_than_running(&ver) {
            forget(); // un-offer a stale stage
            return Ok(format!("manifest offers kernel {ver}, older than the running {} — not staged", self.running_kernel()));
        }
        if self.kernel_pending().is_some_and(|p| p["version"] == *ver) && items.iter().all(|i| self.kernel_stage.join(&i.package).is_file()) {
            return Ok(format!("kernel v{ver} already staged — confirm at restart to install"));
        }
        let mut names: Vec<&str> = items.iter().map(|i| i.package.as_str()).collect();
        if dry {
            return Ok(format!("[dry-run] would fetch {}, verify sha256, stage to {}, mark pending v{ver}", names.join(", "), self.kernel_stage.display()));
        }
        std::fs::create_dir_all(&self.kernel_stage)?;
        std::fs::set_permissions(&self.kernel_stage, std::fs::Permissions::from_mode(0o755))?;
        forget(); // not pending mid-download
        for e in std::fs::read_dir(&self.kernel_stage)?.flatten() { // drop stale stages
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".pkg.tar.zst") && !names.contains(&n.as_str()) { let _ = std::fs::remove_file(e.path()); }
        }
        for it in &items {
            let part = self.kernel_stage.join(format!("{}.part", it.package));
            let fetched = if it.artifact.starts_with("http://") || it.artifact.starts_with("https://") {
                http::download(&it.artifact, &part)
            } else {
                std::fs::copy(&it.artifact, &part).map(|_| ()).map_err(|e| format!("{}: {e}", it.artifact))
            };
            let got = fetched.and_then(|()| sysdeploy::sha256(&part).map_err(|e| e.to_string()));
            match got { // manifest signed → trust chain
                Ok(h) if h == it.sha256 => std::fs::rename(&part, self.kernel_stage.join(&it.package))?, // atomic: never a half file
                bad => {
                    let _ = std::fs::remove_file(&part);
                    return refused(match bad {
                        Ok(h) => format!("{} sha256 mismatch (got {}…) — refused", it.package, short(&h)),
                        Err(e) => format!("couldn't fetch {}: {e}", it.package),
                    });
                }
            }
        }
        let packages: Vec<Value> = items.iter().map(|i| json!({"file": i.package, "sha256": i.sha256})).collect();
        sys::write_file(&pending_file, json!({"version": ver, "package": items[0].package, "packages": packages}).to_string().as_bytes(), 0o644)?;
        names.sort();
        Ok(format!("staged kernel v{ver} ({}) — confirm at restart to install", names.join(", ")))
    }

    /// Opt-in confirmed: flip systemd into offline-update mode for the next boot
    /// (it installs the staged package, then reboots normally).
    pub fn arm(&self) -> Res<String> {
        if self.kernel_pending().is_none() { return refused("nothing staged to apply"); }
        let _ = std::fs::remove_file(&self.update_flag);
        symlink(&self.kernel_stage, &self.update_flag)?; // systemd.offline-updates(7)
        Ok("armed — VeloGuardOS will install the kernel on the next reboot".into())
    }

    /// Opt-out: keep the package staged but don't apply it on reboot.
    pub fn disarm(&self) -> Res<String> {
        if self.update_flag.symlink_metadata().is_ok() { std::fs::remove_file(&self.update_flag)?; }
        Ok("disarmed — staged kernel will not be applied on reboot".into())
    }
}

/// The lock of the update that runs. (Unlocked, not just closed: a program being
/// started at that moment has a copy of the file for an instant.)
#[derive(Debug)]
pub struct Held(std::fs::File);

impl Drop for Held {
    fn drop(&mut self) { let _ = self.0.unlock(); }
}

/// A release's deployer as a script (one from before it was compiled, or the
/// stub that keeps older updaters working).
fn deployer(tree: &Path) -> Option<PathBuf> {
    Some(tree.join("veloguard/provision/sysdeploy.py")).filter(|p| p.is_file())
}

/// A compiled program, not a script?
fn compiled(p: &Path) -> bool {
    use std::io::Read;
    let mut b = [0u8; 4];
    std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut b)).is_ok() && b == *b"\x7fELF"
}

fn digest(p: &Path) -> Option<String> {
    if p.is_symlink() || p.is_file() { integrity::digest(&p.to_string_lossy()) } else { None }
}

fn run_text(argv: &[&str]) -> String { run(argv).map(|d| d.text()).unwrap_or_default() }

fn why_pacman_stopped(pacman: &str, conf: &str, with_release: bool) -> String {
    // what blocked it? pacman prints a broken dependency on stdout: ask again,
    // changing nothing, and read both streams
    let said = run(&[pacman, "--config", conf, "-Su", "--print"]).map(|d| d.text() + &d.err_text()).unwrap_or_default();
    let mut held: Vec<&str> = SELF_BUILT.iter().copied().filter(|p| said.contains(&format!("required by {p}"))).collect();
    held.sort();
    let builds = held.join(", ");
    if held.is_empty() {
        "pacman -Syu didn't finish (above) — VeloGuard's files weren't touched. Fix what pacman says and run it again (or VeloGuard \
         alone: --domain veloguard)".into()
    } else if !with_release {
        format!("Arch moved a library that VeloGuard's own build of {builds} links. A VeloGuard release carrying the rebuild goes in \
                 alongside, but none could be fetched this time (above), so pacman refused rather than break your desktop. Nothing was changed.")
    } else {
        format!("Arch moved a library that VeloGuard's own build of {builds} links, and this release has no rebuild of it yet — pacman \
                 refused rather than break your desktop. Nothing was changed. VeloGuard alone: --domain veloguard; the system once a \
                 release carries the rebuild (maintainers: iso/pkgs-src/rebuild.sh {})", held[0])
    }
}

/// Config pacman left beside yours this run (by ctime: a package keeps its own mtimes).
fn pacnew_since(etc: &Path, t: f64) -> Vec<String> {
    use std::os::unix::fs::MetadataExt;
    let (mut found, mut todo) = (vec![], vec![etc.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let (p, Ok(md)) = (e.path(), e.metadata()) else { continue };
            if md.is_dir() { todo.push(p); }
            else if p.extension().is_some_and(|x| x == "pacnew") && md.ctime() as f64 + md.ctime_nsec() as f64 / 1e9 >= t {
                found.push(p.to_string_lossy().into_owned());
            }
        }
    }
    found.sort();
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering::{Equal, Greater, Less};

    #[test]
    fn versions() {
        assert_eq!((norm_kver("7.2.0"), norm_kver("7.2.11"), norm_kver("7.2")), ("7.2".into(), "7.2.11".into(), "7.2".into()));
        for (a, b, want) in [("7.2.11", "7.2.9", Greater), ("7.0", "7.2.11", Less), ("7.3", "7.3", Equal), ("7.10", "7.9", Greater)] {
            assert_eq!(vercmp(a, b), want, "{a} {b}");
        }
        for (rel, want) in [("7.3.3-arch1-1", "7.3.3"), ("7.2.0-veloguard", "7.2"), ("6.18.44-fc-v378", "6.18.44"), ("7.3-rc1", "7.3"), ("odd", ""), ("", "")] {
            assert_eq!(release_version(rel), want, "{rel}");
        }
    }

    #[test]
    fn a_package_name_is_a_plain_file_name() {
        for good in ["linux-veloguard-7.0-1-x86_64.pkg.tar.zst", "a.pkg.tar.zst"] { assert!(package_name(good), "{good}"); }
        for bad in ["../../etc/x.pkg.tar.zst", "a/b.pkg.tar.zst", ".hidden.pkg.tar.zst", ".pkg.tar.zst", "x.pkg.tar.xz", "a b.pkg.tar.zst", "x\n.pkg.tar.zst"] {
            assert!(!package_name(bad), "{bad:?}");
        }
    }

    #[test]
    fn odd_settings_are_ignored() {
        let d = sys::TempDir::new("vg-conf-").unwrap();
        let mut u = Updater::at(&d.0, &d.0);
        u.conf = d.join("upgrade.conf");
        std::fs::write(&u.conf, "ALLOW_UNSIGNED=yes\nBRANCH=\"next\"\nREPO_URL=ext::sh -c evil\n").unwrap();
        let s = u.settings();
        assert_eq!((s.repo_url.as_str(), s.branch.as_str(), s.allow_unsigned), (REPO_URL, "next", true));
        std::fs::write(&u.conf, "ALLOW_UNSIGNED=maybe\nBRANCH=--upload-pack=x\nREPO_URL=https://git.example/me/os.git\n").unwrap();
        let s = u.settings();
        assert_eq!((s.repo_url.as_str(), s.branch.as_str(), s.allow_unsigned), ("https://git.example/me/os.git", "main", false));
    }

    /// The guard's files are asked of the installed check (it may cover files
    /// this program doesn't know of), into a scratch baseline; only of a compiled
    /// program root owns. The stand-in is this test program itself, which the
    /// question `check` makes run the tests with that word in their name.
    #[test]
    fn the_installed_check_is_asked_for_its_view() {
        if let Ok(scratch) = std::env::var("VELOGUARD_BASELINE") {
            assert!(!Path::new(&scratch).exists());
            std::fs::write(scratch, r#"{"ts": 1, "files": {"/opt/veloguard/.hidden": "abc"}}"#).unwrap();
            return;
        }
        let d = sys::TempDir::new("vg-view-").unwrap();
        let mut u = Updater::at(&d.0, &d.0);
        u.covered = None;
        u.baseline = d.join("integrity.json");
        std::fs::write(&u.baseline, "the real one").unwrap();
        std::fs::create_dir(d.join("bin")).unwrap();
        let helper = d.join("bin/veloguard-integrity");
        sys::write_file(&helper, format!("#!/bin/sh\n: > {}\n", d.join("ran").display()).as_bytes(), 0o755).unwrap();
        u.guard_files();
        assert!(!d.join("ran").exists(), "a script is never asked");
        if sys::euid() == 0 { // (ours has to be root's)
            std::fs::remove_file(&helper).unwrap();
            std::os::unix::fs::symlink(std::env::current_exe().unwrap(), &helper).unwrap();
            assert_eq!(u.guard_files(), BTreeMap::from([("/opt/veloguard/.hidden".to_string(), "abc".to_string())]));
        }
        assert_eq!(std::fs::read_to_string(&u.baseline).unwrap(), "the real one");
    }
}
