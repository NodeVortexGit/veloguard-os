//! The updater against a world of its own: a repository with real commits, a
//! throwaway signing key, a temp root, a stand-in for pacman — and the compiled
//! guard putting the files in place, as on a real system.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Once;
use veloguard::sys::TempDir;
use veloguard::updater::{Fault, Release, Updater, Wanted};
use veloguard::{integrity, sysdeploy, update};

const GUARD: &str = env!("CARGO_BIN_EXE_veloguard");

/// iso/install-tree.sh, as small as it gets.
const LAYOUT: &str = r#"#!/usr/bin/env bash
set -eu
ARGS="$*" F=regular
while [ $# -gt 0 ]; do
  case "$1" in --src) S="$2"; shift ;; --root) R="$2"; shift ;; --mode) shift ;; --flavour) F="$2"; shift ;; esac; shift
done
mkdir -p "$R/opt/veloguard" "$R/etc/veloguard" "$R/usr/share/veloguard"
echo "$ARGS" > "$R/opt/veloguard/layout-args"
if [ -f "$S/iso/packages.extra" ]; then
  cp "$S/iso/packages.extra" "$R/usr/share/veloguard/packages.extra"
  if [ "$F" = vm ]; then echo vmtool >> "$R/usr/share/veloguard/packages.extra"; fi
fi
cp "$S/veloguard/VERSION" "$R/opt/veloguard/VERSION"
cp "$S/conf/app.conf" "$R/etc/veloguard/app.conf"
if [ -f "$S/conf/extra.txt" ]; then cp "$S/conf/extra.txt" "$R/opt/veloguard/extra.txt"; fi
if [ -f "$S/conf/guard" ]; then mkdir -p "$R/opt/veloguard/bin"; ln -s "$(cat "$S/conf/guard")" "$R/opt/veloguard/bin/veloguard"; fi
"#;

/// The tests' own audit log, and no git settings but these.
fn once() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let d = std::env::temp_dir().join(format!("veloguard-updater-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        // SAFETY: before any test starts a thread or reads the environment
        unsafe {
            std::env::set_var("VELOGUARD_AUDIT_LOG", d.join("audit.log"));
            std::env::set_var("GIT_CONFIG_GLOBAL", "/dev/null");
            std::env::set_var("GIT_CONFIG_SYSTEM", "/dev/null");
        }
    });
}

fn sh(program: &str, args: &[&str], cwd: &Path) -> String {
    let o = Command::new(program).args(args).current_dir(cwd).stdin(Stdio::null()).output().unwrap();
    assert!(o.status.success(), "{program} {args:?}: {}", String::from_utf8_lossy(&o.stderr));
    String::from_utf8_lossy(&o.stdout).trim().to_string()
}

fn put(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn text(p: impl AsRef<Path>) -> String { std::fs::read_to_string(p).unwrap() }

fn mode(p: &Path) -> u32 { std::fs::metadata(p).unwrap().permissions().mode() & 0o777 }

struct World {
    u: Updater,
    d: PathBuf,
    origin: PathBuf,
    /// Two releases on main, and one beside them.
    a: String,
    b: String,
    c: String,
    _tmp: TempDir,
}

impl World {
    fn new() -> World {
        once();
        let tmp = TempDir::new("vg-rel-").unwrap();
        let d = std::fs::canonicalize(&tmp.0).unwrap();
        for a in [&["ecparam", "-name", "prime256v1", "-genkey", "-noout", "-out", "k.pem"][..], &["ec", "-in", "k.pem", "-pubout", "-out", "pub.pem"]] {
            sh("openssl", a, &d);
        }
        let (origin, root) = (d.join("origin"), d.join("root"));
        std::fs::create_dir_all(&root).unwrap();
        let mut u = Updater::at(&root, &d.join("guard"));
        u.pubkey = d.join("pub.pem");
        u.repo_url = origin.to_string_lossy().into_owned();
        u.conf = d.join("upgrade.conf");
        u.state = d.join("state");
        u.cache = d.join("cache");
        u.build_stamp = d.join("veloguard-build");
        u.lists = d.join("lists");
        u.pacman_conf = d.join("pacman.conf");
        u.pacman = d.join("pacman").to_string_lossy().into_owned(); // (none, until fake_pacman)
        u.kernel_stage = d.join("stage");
        u.update_flag = d.join("system-update");
        u.lock = d.join("lock");
        u.baseline = d.join("integrity.json");
        u.covered = Some(vec![format!("{}/opt/veloguard/**", root.display()), format!("{}/etc/veloguard/**", root.display())]);
        u.release = "7.3.6-arch1-1".into();
        u.machine = "x86_64".into();
        u.our_kernel = Some("none".into());
        u.as_root = true;
        u.quiet = true;
        let mut w = World { u, d: d.clone(), origin, a: String::new(), b: String::new(), c: String::new(), _tmp: tmp };
        sh("git", &["init", "-q", "-b", "main", "origin"], &d);
        put(&w.origin.join("iso/install-tree.sh"), LAYOUT);
        // a release's deployer: the script older updaters run, which hands over to the compiled guard
        put(&w.origin.join("veloguard/provision/sysdeploy.py"),
            &format!("import os, sys\nos.execv({GUARD:?}, [{GUARD:?}, 'sysdeploy', *sys.argv[1:]])\n"));
        put(&w.origin.join(".gitignore"), "*.secret\n");
        w.a = w.commit("0.1.0", "setting=1\n", "A");
        put(&w.origin.join("conf/extra.txt"), "new in B\n");
        w.b = w.commit("0.2.0", "setting=2\n", "B");
        w.git(&["checkout", "-q", "-b", "side", &w.a]);
        w.c = w.commit("0.1.9", "setting=side\n", "C");
        w.git(&["checkout", "-q", "main"]);
        w
    }

    fn git(&self, args: &[&str]) -> String {
        sh("git", &[&["-c", "user.name=t", "-c", "user.email=t@example.invalid", "-c", "commit.gpgsign=false"], args].concat(), &self.origin)
    }

    fn save(&self, msg: &str) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn commit(&self, version: &str, conf: &str, msg: &str) -> String {
        put(&self.origin.join("veloguard/VERSION"), &format!("{version}\n"));
        put(&self.origin.join("conf/app.conf"), conf);
        self.save(msg)
    }

    /// `m`, signed with this world's key. (what fetch_release is asked for)
    fn sign(&self, name: &str, m: &Value) -> Wanted {
        let f = self.d.join(name).to_string_lossy().into_owned();
        std::fs::write(&f, m.to_string()).unwrap();
        sh("openssl", &["dgst", "-sha256", "-sign", "k.pem", "-out", &format!("{f}.sig"), &f], &self.d);
        Wanted { manifest: Some(f), ..Default::default() }
    }

    fn release(&self, commit: &str) -> Wanted {
        self.sign(&format!("manifest-{}.json", &commit[..8]), &json!({"veloguard": {"version": "0.2.0", "commit": commit}}))
    }

    fn fetch(&self, commit: &str) -> Result<Release, Fault> { self.u.fetch_release(&self.release(commit)) }

    fn deploy(&self, commit: &str) -> String { self.u.apply_veloguard(&self.fetch(commit).unwrap(), false).unwrap() }

    fn root(&self, rel: &str) -> PathBuf { self.u.root.join(rel) }

    fn version(&self) -> String { text(self.root("opt/veloguard/VERSION")) }

    fn now(&self) -> BTreeMap<String, String> {
        integrity::snapshot(&self.u.covered.as_ref().unwrap().iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// The first check's baseline.
    fn seal(&self) { integrity::write_baseline(&self.u.baseline, &self.now()).unwrap(); }

    /// What the guard's self-check would report: (changed, added, removed).
    fn findings(&self) -> [Vec<String>; 3] {
        let d = integrity::compare(&self.u.baseline, &self.now()).unwrap();
        [d.changed, d.added, d.removed].map(|v| v.iter().map(|f| f.strip_prefix(&format!("{}/", self.u.root.display())).unwrap().to_string()).collect())
    }

    /// pacman's answers: two packages to upgrade, and (with `fail`) an upgrade
    /// that a library of the desktop's fork holds back.
    fn fake_pacman(&self, fail: bool) {
        let d = self.d.display();
        put(&self.d.join("pacman"), &format!(r#"#!/usr/bin/env bash
echo "$*" >> {d}/pacman.log
conf=""; prev=""
for a in "$@"; do [ "$prev" = --config ] && conf="$a"; prev="$a"; done
case " $* " in
  *" -T "*) exit 0 ;;
  *" -Q linux-veloguard "*|*" -Qq "*) exit 1 ;;
  *" -Sy "*) exit 0 ;;
  *" -Qu"*) printf 'linux 7.3.5-1 -> 7.3.6-1\nhyprgraphics 0.6.0-1 -> 0.7.0-1\nheld 1-1 -> 2-1 [ignored]\n'; exit 0 ;;
  *" -Su --print "*) echo "error: failed to prepare transaction"
                    echo ":: installing hyprgraphics (0.7.0-1) breaks dependency 'libhyprgraphics.so=5-64' required by hyprland-multicursor"
                    exit 1 ;;
  *" -Syu "*) cp "$conf" {d}/seen.conf; exit {} ;;
esac
"#, fail as i32));
        std::fs::set_permissions(self.d.join("pacman"), std::fs::Permissions::from_mode(0o755)).unwrap();
        put(&self.u.pacman_conf, "[options]\nHoldPkg = pacman\n\n[core]\nInclude = /etc/pacman.d/mirrorlist\n");
        put(&self.d.join("lists/packages.extra"), "git\nnano  # an editor\n");
    }

    fn release_with_packages(&self) -> Release {
        put(&self.origin.join("iso/pkgs/veloguard.db.tar.gz"), "db");
        put(&self.origin.join("iso/packages.extra"), "git\nnano\nnewtool\n");
        self.fetch(&self.save("packages")).unwrap()
    }

    fn asked(&self) -> String { text(self.d.join("pacman.log")) }

    /// A signed kernel, its packages lying beside the manifest.
    fn kernel(&self, version: &str, change: impl Fn(&mut Value)) -> String {
        let one = |name: &str, data: &str| {
            let file = format!("{name}-{version}-1-x86_64.pkg.tar.zst");
            let p = self.d.join(&file);
            put(&p, data);
            json!({"package": file, "artifact": p, "sha256": sysdeploy::sha256(&p).unwrap()})
        };
        let mut k = one("linux-veloguard", "kernel");
        k["version"] = version.into();
        k["headers"] = one("linux-veloguard-headers", "headers");
        change(&mut k);
        self.sign(&format!("kernel-{version}.json"), &json!({"kernel": k})).manifest.unwrap()
    }

    fn pending(&self) -> PathBuf { self.d.join("stage/pending.json") }
}

#[track_caller]
fn refused<T>(r: Result<T, Fault>, why: &str) {
    match r {
        Err(Fault::Refused(e)) => assert!(e.contains(why), "{e:?} should say {why:?}"),
        Err(e) => panic!("not a refusal: {e:?}"),
        Ok(_) => panic!("should be refused: {why}"),
    }
}

#[track_caller]
fn not_offered<T>(r: Result<T, Fault>, why: &str) {
    match r {
        Err(Fault::NotOffered(e)) => assert!(e.contains(why), "{e:?} should say {why:?}"),
        Err(e) => panic!("a refusal, not 'nothing offered': {e:?}"),
        Ok(_) => panic!("should offer nothing: {why}"),
    }
}

#[track_caller]
fn has(text: &str, want: &str) { assert!(text.contains(want), "{text:?} should have {want:?}"); }

fn s<const N: usize>(v: [&str; N]) -> Vec<String> { v.iter().map(|x| x.to_string()).collect() }

fn args(words: &[&str]) -> Vec<String> { words.iter().map(|w| w.to_string()).collect() }

// --- the release: verified, fetched, put in place, taken back ---------------------------------

#[test]
fn a_signed_release_is_verified_fetched_and_deployed() {
    let w = World::new();
    let rel = w.fetch(&w.b).unwrap();
    assert_eq!((rel.commit.as_str(), rel.how.as_str(), rel.current), (w.b.as_str(), "the signed release 0.2.0", false));
    has(&w.u.apply_veloguard(&rel, true).unwrap(), "[dry run]");
    assert!(!w.root("opt").exists(), "a preview changes nothing");
    w.u.apply_veloguard(&rel, false).unwrap();
    assert_eq!((w.version(), text(w.root("opt/veloguard/extra.txt"))), ("0.2.0\n".into(), "new in B\n".into()));
    assert_eq!((w.u.deployed_commit(), mode(&w.root("etc/veloguard/app.conf"))), (w.b.clone(), 0o644));
    let v = w.u.check(w.release(&w.b).manifest.as_deref(), false).unwrap();
    assert_eq!(v["domains"]["veloguard"]["update_available"], false);
    let again = w.fetch(&w.b).unwrap();
    assert!(again.current);
    has(&w.u.apply_veloguard(&again, false).unwrap(), "up to date");
}

#[test]
fn a_release_with_the_compiled_guard_deploys_itself() {
    let w = World::new();
    std::fs::write(w.origin.join("veloguard/provision/sysdeploy.py"), "raise SystemExit('the script was asked')\n").unwrap();
    put(&w.origin.join("conf/guard"), GUARD);
    let c = w.save("compiled");
    w.deploy(&c);
    assert_eq!((w.u.deployed_commit(), w.version()), (c, "0.2.0\n".into()));
    assert_eq!(std::fs::read_link(w.root("opt/veloguard/bin/veloguard")).unwrap(), Path::new(GUARD));
}

#[test]
fn never_backwards_unless_asked() {
    let w = World::new();
    w.deploy(&w.b);
    refused(w.fetch(&w.a), "older than the installed"); // a replayed, older signed manifest
    let v = w.u.check(w.release(&w.a).manifest.as_deref(), false).unwrap();
    assert_eq!(v["domains"]["veloguard"]["update_available"], false);
    has(v["domains"]["veloguard"]["note"].as_str().unwrap(), "older release");
    refused(w.fetch(&w.c), "another line of history");
    let rel = w.u.fetch_release(&Wanted { allow_downgrade: true, ..w.release(&w.c) }).unwrap();
    assert!(rel.notes.iter().any(|n| n.contains("--allow-downgrade")), "{:?}", rel.notes);
}

#[test]
fn what_isnt_signed_or_published_is_refused() {
    let mut w = World::new();
    let m = w.release(&w.b);
    let f = m.manifest.clone().unwrap();
    std::fs::write(&f, text(&f).replace(&w.b, &w.c)).unwrap();
    refused(w.u.fetch_release(&m), "INVALID");
    std::fs::remove_file(format!("{f}.sig")).unwrap();
    refused(w.u.fetch_release(&m), "no signature");
    let none = w.sign("none.json", &json!({"veloguard": {"version": "0.2.0"}})); // names no commit yet
    not_offered(w.u.fetch_release(&none), "names no release commit");
    assert_eq!(w.u.check(none.manifest.as_deref(), false).unwrap()["domains"]["veloguard"]["update_available"], false);
    refused(w.fetch(&"0".repeat(40)), "doesn't have");
    refused(w.u.fetch_release(&Wanted { branch: Some("--upload-pack=x".into()), ..w.release(&w.b) }), "bad branch name");
    w.u.pubkey = w.d.join("no-key.pem");
    not_offered(w.u.fetch_release(&Wanted::default()), "no release key pinned");
    assert!(!w.root("opt").exists());
}

#[test]
fn a_release_from_before_this_updater_is_refused() {
    let w = World::new();
    w.git(&["rm", "-q", "iso/install-tree.sh"]);
    refused(w.fetch(&w.save("no layout")), "predates");
}

#[test]
fn an_installed_disc_takes_its_build_commit_as_the_floor() {
    let w = World::new();
    put(&w.u.build_stamp, &format!("2026-11-01T00:00Z\n{}\n", &w.b[..9]));
    refused(w.fetch(&w.a), "older than the installed");
    let rel = w.fetch(&w.b).unwrap();
    assert!(rel.current);
    has(&w.u.apply_veloguard(&rel, false).unwrap(), "up to date");
    put(&w.u.build_stamp, "2026-11-01T00:00Z\n1234567\n"); // a commit nobody has
    refused(w.fetch(&w.b), "doesn't know the installed");
}

#[test]
fn your_edits_are_kept_and_rollback_puts_the_files_back() {
    let w = World::new();
    put(&w.u.build_stamp, &format!("2026-11-01T00:00Z\n{}\n", w.a));
    put(&w.root("etc/veloguard/app.conf"), "setting=mine\n"); // the disc's files, one edited
    put(&w.root("opt/veloguard/VERSION"), "0.1.0\n");
    let rel = w.fetch(&w.b).unwrap();
    assert!(rel.base.is_some());
    has(&w.u.apply_veloguard(&rel, false).unwrap(), "diff -u /etc/veloguard/app.conf /etc/veloguard/app.conf.vgnew");
    assert_eq!(text(w.root("etc/veloguard/app.conf")), "setting=mine\n");
    assert_eq!(text(w.root("etc/veloguard/app.conf.vgnew")), "setting=2\n");
    assert_eq!(w.version(), "0.2.0\n");
    has(&w.u.status(), "1 replaced");
    has(&w.u.status(), "1 of your config file(s) have an update waiting"); // until it's merged
    has(&w.u.status(), "diff -u /etc/veloguard/app.conf /etc/veloguard/app.conf.vgnew");
    assert_eq!(w.u.pending_merges(), ["/etc/veloguard/app.conf"]);
    has(&w.u.rollback().unwrap(), "rolled back");
    assert_eq!((w.version(), w.u.deployed_commit()), ("0.1.0\n".into(), String::new()));
    assert!(!w.root("opt/veloguard/extra.txt").exists() && !w.root("etc/veloguard/app.conf.vgnew").exists());
    refused(w.u.rollback(), "nothing to roll back");
    assert!(w.u.pending_merges().is_empty());
}

#[test]
fn a_checkout_goes_in_as_it_is_and_a_branch_unsigned() {
    let w = World::new();
    std::fs::write(w.origin.join("conf/app.conf"), "setting=wip\n").unwrap(); // not committed
    put(&w.origin.join("conf/new.txt"), "untracked\n");
    put(&w.origin.join("conf/token.secret"), "ignored\n");
    let here = Wanted { source: Some(w.origin.to_string_lossy().into_owned()), ..Default::default() };
    let rel = w.u.fetch_release(&here).unwrap();
    assert_eq!((rel.commit.as_str(), text(rel.tree.join("conf/app.conf"))), (w.b.as_str(), "setting=wip\n".to_string()));
    assert!(rel.tree.join("conf/new.txt").is_file() && !rel.tree.join("conf/token.secret").exists());
    assert!(rel.notes.iter().any(|n| n.contains("aren't committed")), "{:?}", rel.notes);
    w.u.apply_veloguard(&rel, false).unwrap();
    assert!(!w.u.fetch_release(&here).unwrap().current, "a checkout is always laid down");
    let rel = w.u.fetch_release(&Wanted { allow_unsigned: true, branch: Some("side".into()), allow_downgrade: true, ..Default::default() }).unwrap();
    assert_eq!(rel.commit, w.c);
    has(&rel.how, "UNSIGNED");
    put(&w.u.conf, "ALLOW_UNSIGNED=yes\nBRANCH=\"main\"\nREPO_URL=ext::sh -c evil\n");
    assert_eq!(w.u.fetch_release(&Wanted::default()).unwrap().commit, w.b); // the owner's choice
}

// --- the guard's integrity baseline ------------------------------------------------------------

#[test]
fn an_update_reseals_only_what_it_put_there() {
    let w = World::new();
    w.deploy(&w.a);
    w.seal();
    assert_eq!(w.findings(), [s([]), s([]), s([])]);
    put(&w.root("etc/veloguard/app.conf"), "setting=mine\n"); // never sealed
    put(&w.root("opt/veloguard/evil.sh"), "id\n"); // nobody's release
    let left = [s(["etc/veloguard/app.conf"]), s(["opt/veloguard/evil.sh"]), s([])];
    let out = w.deploy(&w.b);
    has(&out, "integrity: re-sealed 3 guard file(s)"); // VERSION, extra.txt, app.conf.vgnew
    has(&out, "2 guard file(s) differ from the baseline and no update explains them");
    assert_eq!((w.findings(), mode(&w.u.baseline)), (left.clone(), 0o600));
    let log = text(std::env::var("VELOGUARD_AUDIT_LOG").unwrap());
    let mine = log.lines().filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .rfind(|e| e["sealed"][0].as_str().is_some_and(|f| f.starts_with(w.u.root.to_str().unwrap()))).unwrap();
    assert_eq!((&mine["action"], &mine["by"], mine["sealed"].as_array().unwrap().len()), (&json!("reseal"), &json!("veloguard-update"), 3));

    has(&w.u.rollback().unwrap(), "integrity: re-sealed 3 guard file(s)"); // and back: sealed as it was
    assert_eq!((w.version(), w.findings()), ("0.1.0\n".into(), left));
}

/// A tampered file an update replaced comes back with the rollback — and is
/// reported again, against what the baseline expected before.
#[test]
fn update_then_rollback_doesnt_bless_what_it_put_back() {
    let w = World::new();
    w.deploy(&w.a);
    w.seal();
    put(&w.root("opt/veloguard/VERSION"), "0.1.0 and a backdoor\n");
    has(&w.deploy(&w.b), "integrity: re-sealed");
    assert_eq!(w.findings(), [s([]), s([]), s([])]); // replaced
    has(&w.u.rollback().unwrap(), "1 guard file(s) differ from the baseline");
    assert_eq!(w.version(), "0.1.0 and a backdoor\n");
    assert_eq!(w.findings(), [s(["opt/veloguard/VERSION"]), s([]), s([])]);
}

#[test]
fn no_baseline_yet_means_nothing_to_reseal() {
    let w = World::new();
    assert!(!w.deploy(&w.b).contains("integrity"));
    assert!(!w.u.baseline.exists(), "the first check takes one");
    assert_eq!(w.u.reseal_to_release(), ["no baseline yet — the next check takes one"]);
}

/// A system updated by an updater from before the re-seal: its next update
/// seals every file that is exactly the release's.
#[test]
fn the_next_update_heals_one_that_wasnt_sealed() {
    let w = World::new();
    w.deploy(&w.a);
    w.seal();
    let old = text(&w.u.baseline);
    w.deploy(&w.b);
    std::fs::write(&w.u.baseline, old).unwrap(); // as if that update hadn't
    assert_eq!(w.findings(), [s(["etc/veloguard/app.conf", "opt/veloguard/VERSION"]), s(["opt/veloguard/extra.txt"]), s([])]);
    has(&w.deploy(&w.save("D")), "integrity: re-sealed 3 guard file(s)"); // the next release: the same files
    assert_eq!(w.findings(), [s([]), s([]), s([])]);
}

/// `veloguard integrity reseal`: what's exactly the release's, sealed; the rest
/// still reported; the last update's rollback record untouched.
#[test]
fn reseal_after_an_older_updaters_update() {
    let w = World::new();
    assert_eq!(w.u.reseal_to_release(), ["no VeloGuard update on record — nothing to compare the guard's files with"]);
    w.deploy(&w.a);
    w.seal();
    let old = text(&w.u.baseline);
    put(&w.root("opt/veloguard/evil.sh"), "id\n");
    w.deploy(&w.b);
    std::fs::write(&w.u.baseline, old).unwrap();
    let run: Value = serde_json::from_str(&text(w.u.state.join("last-run.json"))).unwrap();
    let kept = w.u.state.join(run["backup"].as_str().unwrap()).join("integrity.json");
    std::fs::remove_file(&kept).unwrap();
    let out = w.u.reseal_to_release().join("\n");
    has(&out, "re-sealed 3 guard file(s) — exactly the deployed release's");
    has(&out, "1 guard file(s) differ");
    assert_eq!(w.findings(), [s([]), s(["opt/veloguard/evil.sh"]), s([])]);
    assert!(!kept.exists());
    has(&w.u.reseal_to_release()[0], "already expects");
}

// --- the system underneath ---------------------------------------------------------------------------

#[test]
fn a_system_upgrade_carries_the_releases_packages() {
    let w = World::new();
    w.fake_pacman(false);
    let rel = w.release_with_packages();
    let plan = w.u.upgrade_system(Some(&rel), false, true).unwrap();
    has(&plan, "2 packages to upgrade");
    has(&plan, "this release adds newtool");
    let v = w.u.check(w.release(&rel.commit).manifest.as_deref(), true).unwrap();
    assert_eq!(v["domains"]["system"]["packages"], 2);
    assert!(!w.asked().contains("-Syu"), "looking never syncs the system");
    has(&w.u.upgrade_system(Some(&rel), true, false).unwrap(), "added newtool");
    let last = w.asked().lines().last().unwrap().to_string();
    assert!(last.starts_with("--config ") && last.ends_with(" -Syu --noconfirm --needed newtool"), "{last}");
    let seen = text(w.d.join("seen.conf"));
    has(&seen, &format!("[veloguard]\nSigLevel = Optional TrustAll\nServer = file://{}/iso/pkgs", rel.tree.display()));
    has(&seen, "[core]");
}

#[test]
fn looking_at_packages_needs_root_and_pacman() {
    let mut w = World::new();
    not_offered(w.u.upgrade_system(None, true, false), "no pacman here");
    w.fake_pacman(false);
    w.u.as_root = false;
    refused(w.u.pending_packages(None), "root is needed");
    has(&w.u.upgrade_system(None, false, true).unwrap(), "can't tell what's new (root is needed");
}

#[test]
fn a_vm_install_is_laid_out_as_a_vm_install_again() {
    let w = World::new();
    w.fake_pacman(false);
    let rel = w.release_with_packages();
    assert!(!w.u.upgrade_system(Some(&rel), false, true).unwrap().contains("vmtool")); // a regular system
    put(&w.d.join("lists/flavour.conf"), "# the VM disc\nFLAVOUR=vm\nDESKTOP=gnome\n");
    assert_eq!(w.u.flavour(), "vm");
    let rel = w.fetch(&rel.commit).unwrap();
    has(&w.u.upgrade_system(Some(&rel), false, true).unwrap(), "newtool vmtool"); // its flavour's list
    w.u.apply_veloguard(&rel, false).unwrap();
    has(&text(w.root("opt/veloguard/layout-args")), "--flavour vm");
    has(&w.u.status(), "the vm flavour");
    put(&w.d.join("lists/flavour.conf"), "FLAVOUR=../../etc\n"); // nonsense: the regular one
    assert_eq!(w.u.flavour(), "regular");
}

#[test]
fn a_held_back_upgrade_says_why_and_changes_nothing() {
    let w = World::new();
    w.fake_pacman(true);
    let rel = w.release_with_packages();
    match w.u.upgrade_system(Some(&rel), true, false) {
        Err(Fault::Refused(e)) => { has(&e, "hyprland-multicursor"); has(&e, "no rebuild"); }
        r => panic!("{r:?}"),
    }
    refused(w.u.upgrade_system(None, true, false), "none could be fetched");
}

// --- the command --------------------------------------------------------------------------------------------

#[test]
fn the_command_previews_with_nobody_there_and_updates_with_apply_yes() {
    let mut w = World::new();
    w.fake_pacman(false);
    w.u.manifest = w.release(&w.b).manifest.unwrap();
    let go = |words: &[&str]| update::run(&w.u, &args(words), false);
    assert_eq!((go(&["check"]), go(&["check", "--json"]), go(&["status"])), (0, 0, 0));
    assert_eq!(go(&["apply", "--domain", "veloguard"]), 0);
    assert!(!w.root("opt").exists(), "a preview");
    assert_eq!(go(&["apply", "--apply", "--domain", "veloguard"]), 2, "nobody to ask");
    assert!(!w.root("opt").exists());
    assert_eq!(go(&["apply", "--frobnicate"]), 2);
    assert_eq!(go(&["apply", "--domain", "everything"]), 2);
    assert_eq!(go(&["apply", "--apply", "--yes", "--domain", "veloguard"]), 0);
    assert_eq!(w.version(), "0.2.0\n");
    assert!(!w.d.join("cache/work").exists(), "cleaned up");
    assert_eq!((go(&["rollback"]), w.root("opt/veloguard/VERSION").exists()), (0, false));
    assert_eq!(go(&["rollback"]), 1, "nothing left to roll back");
    let ops = |w: &World| w.asked().lines().filter(|l| l.contains(" -Syu ")).count();
    assert_eq!(ops(&w), 0, "--domain veloguard leaves the packages alone");
    assert_eq!(go(&["apply", "--apply", "--yes"]), 0);
    assert_eq!((ops(&w), w.version()), (1, "0.2.0\n".into()));
}

#[test]
fn without_root_nothing_is_changed() {
    let mut w = World::new();
    w.u.as_root = false;
    w.u.manifest = w.release(&w.b).manifest.unwrap();
    for words in [&["apply", "--apply", "--yes"][..], &["rollback"]] { assert_eq!(update::run(&w.u, &args(words), false), 1); }
    assert!(!w.root("opt").exists() && !w.u.cache.exists());
}

#[test]
fn a_failed_package_upgrade_leaves_veloguard_as_it_was() {
    let mut w = World::new();
    w.fake_pacman(true);
    w.u.manifest = w.release(&w.b).manifest.unwrap();
    assert_eq!(update::run(&w.u, &args(&["apply", "--apply", "--yes"]), false), 1);
    assert!(!w.root("opt").exists());
}

#[test]
fn one_update_at_a_time() {
    let w = World::new();
    let held = w.u.lock().unwrap();
    refused(w.u.lock(), "another update");
    drop(held);
    w.u.lock().unwrap();
}

// --- the kernel ----------------------------------------------------------------------------------------------------

#[test]
fn a_kernel_is_staged_with_its_headers_and_hashes() {
    let mut w = World::new();
    w.u.our_kernel = Some("7.0".into());
    let m = w.kernel("7.2.11", |_| {});
    has(&w.u.stage_kernel(Some(&m), true).unwrap(), "[dry-run]");
    assert!(!w.pending().exists());
    has(&w.u.stage_kernel(Some(&m), false).unwrap(), "staged kernel v7.2.11");
    let p: Value = serde_json::from_str(&text(w.pending())).unwrap();
    let packages = p["packages"].as_array().unwrap();
    assert_eq!(packages.len(), 2);
    for x in packages { assert_eq!((x["sha256"].as_str().unwrap().len(), w.d.join("stage").join(x["file"].as_str().unwrap()).is_file()), (64, true)); }
    has(&w.u.stage_kernel(Some(&m), false).unwrap(), "already staged");
    has(&w.u.arm().unwrap(), "armed");
    assert_eq!(std::fs::read_link(&w.u.update_flag).unwrap(), w.u.kernel_stage);
    w.u.disarm().unwrap();
    assert!(w.u.update_flag.symlink_metadata().is_err());
    w.u.our_kernel = Some("7.2.11".into());
    has(&w.u.stage_kernel(Some(&m), false).unwrap(), "nothing to stage");
}

#[test]
fn a_tampered_kernel_is_refused_and_not_left_behind() {
    let mut w = World::new();
    w.u.release = "6.0.1".into();
    let m = w.kernel("7.2.11", |_| {});
    put(&w.d.join("linux-veloguard-7.2.11-1-x86_64.pkg.tar.zst"), "evil");
    refused(w.u.stage_kernel(Some(&m), false), "sha256 mismatch");
    assert_eq!(std::fs::read_dir(w.d.join("stage")).unwrap().count(), 0);
    refused(w.u.arm(), "nothing staged");
}

#[test]
fn no_kernel_older_than_the_running_one() {
    let mut w = World::new();
    w.u.release = "7.3.3-arch1-1".into(); // the distribution's, none of ours — and the manifest still says 7.0
    let m = w.kernel("7.0", |_| {});
    assert_eq!(w.u.check(Some(&m), false).unwrap()["domains"]["kernel"]["update_available"], false);
    has(&w.u.stage_kernel(Some(&m), false).unwrap(), "not staged");
    assert!(!w.pending().exists());
    let m = w.kernel("7.3.4", |_| {}); // a newer one of ours is still offered
    assert_eq!(w.u.check(Some(&m), false).unwrap()["domains"]["kernel"]["update_available"], true);
    has(&w.u.stage_kernel(Some(&m), false).unwrap(), "staged kernel v7.3.4");
    w.u.our_kernel = Some("7.4".into());
    refused(w.u.stage_kernel(Some(&m), true), "downgrade refused");
}

#[test]
fn a_kernel_package_is_a_file_name_and_for_this_machine() {
    let mut w = World::new();
    w.u.release = "6.0.1".into();
    let m = w.kernel("7.2.11", |k| k["package"] = "../../etc/x.pkg.tar.zst".into());
    refused(w.u.stage_kernel(Some(&m), true), "odd package name");
    let m = w.kernel("7.2.11", |k| k["sha256"] = "abc".into());
    refused(w.u.stage_kernel(Some(&m), true), "malformed");
    let m = w.kernel("7.2.11", |k| k["artifact"] = "".into());
    not_offered(w.u.stage_kernel(Some(&m), true), "isn't published yet");
    // the x86 package, filed under aarch64
    let k: Value = serde_json::from_str::<Value>(&text(w.kernel("7.2.11", |_| {}))).unwrap()["kernel"].clone();
    let m = w.sign("arm.json", &json!({"kernel": {"aarch64": k}})).manifest.unwrap();
    w.u.machine = "aarch64".into();
    not_offered(w.u.stage_kernel(Some(&m), true), "x86_64");
}

/// A manifest names a kernel per architecture; every one from before ARM has a
/// single block, the x86_64 kernel's.
#[test]
fn a_machine_is_offered_its_own_architectures_kernel() {
    let mut w = World::new();
    let (k86, karm) = (json!({"version": "7.4", "package": "a"}), json!({"version": "7.4", "package": "b"}));
    let (old, new) = (json!({"kernel": k86}), json!({"kernel": {"x86_64": k86, "aarch64": karm}}));
    let old_manifest = w.sign("old.json", &old).manifest;
    for (machine, from_old, from_new) in [("x86_64", Some(&k86), Some(&k86)), ("aarch64", None, Some(&karm)), ("riscv64", None, None)] {
        w.u.machine = machine.into();
        assert_eq!(w.u.kernel_block(&old).map(Value::Object).as_ref(), from_old, "{machine}");
        assert_eq!(w.u.kernel_block(&new).map(Value::Object).as_ref(), from_new, "{machine}");
        let line = w.u.check(old_manifest.as_deref(), false).unwrap()["domains"]["kernel"].clone();
        assert_eq!(line["update_available"], machine == "x86_64", "{line}");
        if machine != "x86_64" { has(line["note"].as_str().unwrap(), machine); }
    }
    not_offered(w.u.stage_kernel(old_manifest.as_deref(), true), "no VeloGuard kernel for this machine (riscv64)");
    // a Raspberry Pi starts the kernel its firmware loads
    w.u.machine = "aarch64".into();
    put(&w.d.join("lists/flavour.conf"), "FLAVOUR=server\nIMAGE=raspberrypi\n");
    assert_eq!(w.u.kernel_block(&new), None);
}

/// The channel is retired: a manifest without a kernel means "keep yours", and
/// a stage from before is never installed.
#[test]
fn a_retired_kernel_channel_says_keep_yours() {
    let mut w = World::new();
    let m = w.sign("nokernel.json", &json!({"veloguard": {"version": "0.1.1"}})).manifest;
    let line = |w: &World| w.u.check(m.as_deref(), false).unwrap()["domains"]["kernel"].clone();
    let k = line(&w);
    assert_eq!((&k["current"], &k["latest"], &k["update_available"]), (&json!("7.3.6"), &json!("not offered"), &json!(false)));
    has(k["note"].as_str().unwrap(), "distribution's kernel stays");
    w.u.our_kernel = Some("7.0".into());
    let k = line(&w);
    assert_eq!((&k["current"], &k["update_available"]), (&json!("7.0"), &json!(false)));
    has(k["note"].as_str().unwrap(), "remove linux-veloguard");
    put(&w.pending(), "{\"version\": \"7.0\"}");
    not_offered(w.u.stage_kernel(m.as_deref(), true), "no VeloGuard kernel");
    assert!(w.pending().exists(), "a dry run changes nothing");
    not_offered(w.u.stage_kernel(m.as_deref(), false), "no VeloGuard kernel");
    assert!(!w.pending().exists());
}

#[test]
fn a_link_is_deployed_as_a_link() {
    let w = World::new();
    put(&w.origin.join("iso/install-tree.sh"), &format!("{LAYOUT}ln -s VERSION \"$R/opt/veloguard/CURRENT\"\n"));
    let c = w.save("a link");
    w.deploy(&c);
    assert_eq!(std::fs::read_link(w.root("opt/veloguard/CURRENT")).unwrap(), Path::new("VERSION"));
    std::fs::remove_file(w.root("opt/veloguard/CURRENT")).unwrap();
    symlink("/etc/shadow", w.root("opt/veloguard/CURRENT")).unwrap(); // someone turned it
    std::fs::write(w.origin.join("veloguard/VERSION"), "0.3.0\n").unwrap();
    w.deploy(&w.save("again"));
    assert_eq!((std::fs::read_link(w.root("opt/veloguard/CURRENT")).unwrap(), w.version()), (PathBuf::from("VERSION"), "0.3.0\n".into()));
}
