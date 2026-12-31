//! sysdeploy — put a staged VeloGuard release onto a system without losing
//! anyone's changes. veloguard-update lays the release out (iso/install-tree.sh
//! --mode installed) and runs the release's own copy of this, so the command
//! line is a contract: an older updater calls a newer copy. The rules,
//! pacman-style:
//!
//!   a new file                                  installed
//!   unchanged since VeloGuard put it there      replaced
//!   a config file you edited (/etc, the guard's config.json and policy.json)
//!                                               kept exactly as you have it; the
//!                                               new one lands beside it as
//!                                               <file>.vgnew, to merge when you like
//!   VeloGuard's own code you edited (scripts, the pop-up, units…)
//!                                               replaced — your copy is in the backup
//!   gone from the new release                   removed if untouched, else kept
//!   a unit's "enabled" link                     made only for a unit that is new
//!                                               to this system; never removed
//!                                               (what you enabled or disabled stays)
//!
//! Never written, whatever a staged tree holds: DENY below. Everything replaced
//! or removed is backed up first, and the whole plan is on record before the
//! first file changes: `--rollback` undoes a run that finished, stopped half
//! way, or lost power.
//!
//!   veloguard sysdeploy --stage DIR --root / --state /var/lib/veloguard/upgrade
//!                       --commit SHA [--base DIR] [--dry-run] [--json]
//!   veloguard sysdeploy --rollback --root / --state /var/lib/veloguard/upgrade

use crate::sys;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, PermissionsExt, lchown, symlink};
use std::path::{Path, PathBuf};

/// Never touched, whatever a staged tree holds (relative to the root).
const DENY: &[&str] = &[
    "home/", "root/", "var/lib/veloguard/", "var/lib/pacman/", "var/log/",
    "opt/veloguard/.venv/", "opt/veloguard/voice-models/", "opt/veloguard/drivers/",
    "etc/hostname", "etc/hosts", "etc/sudoers", "etc/sddm.conf", "etc/gdm/",
    "etc/lightdm/", "etc/calamares/", "etc/pacman.conf", "etc/pacman.d/mirrorlist",
    "etc/pacman.d/gnupg/", "etc/fstab", "etc/crypttab", "etc/passwd", "etc/shadow",
    "etc/group", "etc/gshadow", "etc/machine-id", "etc/localtime", "etc/locale.conf",
    "etc/vconsole.conf", "etc/mkinitcpio", "etc/default/grub", "etc/os-release",
    "boot/", "efi/", "dev/", "proc/", "sys/", "run/", "tmp/", "usr/lib/", "usr/bin/",
    "usr/sbin/", "usr/include/", "var/cache/pacman/",
];
/// Config files: an edit is kept (.vgnew beside it), pacman's backup=() rule.
const CONFIG_FILES: &[&str] = &["opt/veloguard/config.json", "opt/veloguard/policy.json"];
/// Under /etc, everything is config EXCEPT VeloGuard's own machinery:
const MANAGED_ETC: &[&str] = &[
    "etc/xdg/quickshell/", "etc/xdg/autostart/veloguard-", "etc/systemd/system/", "etc/systemd/user/",
    "etc/pacman.d/hooks/", "etc/NetworkManager/dispatcher.d/", "etc/skel/",
    "etc/polkit-1/rules.d/49-veloguard-", // which programs need no password: they go with the programs
];
/// What releases once put here and none does any more. It goes even when the
/// release this system had isn't known (a disc that didn't record its commit),
/// edited or not: nothing runs it. A copy is in the backup, as always.
const RETIRED: &[(&str, &[&str])] = &[
    ("opt/veloguard/", &["guardd/", "tests/", "demo.sh", "examples/claude-code.mcp.json",
                         "bin/veloguard-mcp-rs", "bin/veloguard-upgrade", "bin/veloguard-kernel-sync"]),
    ("opt/veloguard/provision/", &["calamares-desktop.sh", "calamares-hardware.sh", "calamares-language.sh",
                                   "calamares-stage-kernel.sh", "calamares-target-cleanup.sh", "calamares-target-finish.sh",
                                   "calamares-target-net.sh", "flavour-session.sh", "install-ai-memory.sh",
                                   "install-desktop.sh", "veloguard-clean-config-buttons"]),
    ("usr/share/veloguard/hardware/", &["bluetooth.sh", "drivers.sh", "fix-bcm43xx.sh", "fix-fkeys.sh",
                                        "fix-synaptic-touchpad.sh", "input-group.sh", "laptop.sh", "lib.sh", "network.sh",
                                        "nvidia.sh", "set-wireless-regdom.sh", "video-accel.sh", "vulkan.sh"]),
    ("usr/share/veloguard/themes/", &["aurora/make-background.py", "frost/background.png"]),
];
/// Folders that are only ours: one that a deploy empties goes too.
const OURS: &[&str] = &["opt/veloguard/", "usr/share/veloguard/"];

/// Under "etc/sddm.conf" (the drop-in folder is the machine's own too), but
/// ours: without it an update brings the login screen and never switches it on.
const THEME_DROPIN: &str = "etc/sddm.conf.d/05-veloguard-theme.conf";

fn denied(p: &str) -> bool {
    p != THEME_DROPIN && DENY.iter().any(|d| p == d.trim_end_matches('/') || p.starts_with(d))
}

pub fn retired(p: &str) -> bool {
    RETIRED.iter().any(|(dir, names)| p.strip_prefix(dir).is_some_and(|p|
        names.iter().any(|r| p == *r || (r.ends_with('/') && p.starts_with(r)))))
}

fn is_config(p: &str) -> bool {
    CONFIG_FILES.contains(&p) || (p.starts_with("etc/") && !MANAGED_ETC.iter().any(|m| p.starts_with(m)))
}

/// "etc/systemd/system/x.target.wants/unit" → ("system", "unit").
fn enable_link(p: &str) -> Option<(&str, &str)> {
    let rest = p.strip_prefix("etc/systemd/")?;
    let mut parts = rest.split('/');
    let (scope, dir, unit) = (parts.next()?, parts.next()?, parts.next()?);
    (["system", "user"].contains(&scope) && (dir.ends_with(".wants") || dir.ends_with(".requires"))
        && parts.next().is_none()).then_some((scope, unit))
}

/// What is at a path — and how the records (manifest.json, last-run.json) say it.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    File { hash: String, mode: u32 },
    Link(String),
    Dir,
    Other,
}

impl Entry {
    fn to_json(&self) -> Value {
        match self {
            Entry::File { hash, mode } => json!({"t": "f", "h": hash, "m": format!("0o{mode:o}")}),
            Entry::Link(to) => json!({"t": "l", "to": to}),
            Entry::Dir => json!({"t": "d"}),
            Entry::Other => json!({"t": "?"}),
        }
    }

    pub fn from_json(v: &Value) -> Option<Entry> {
        let s = |k: &str| v.get(k).and_then(Value::as_str);
        Some(match s("t")? {
            "f" => Entry::File { hash: s("h")?.into(),
                                 mode: u32::from_str_radix(s("m").unwrap_or("0o644").trim_start_matches("0o"), 8).ok()? },
            "l" => Entry::Link(s("to")?.into()),
            "d" => Entry::Dir,
            _ => Entry::Other,
        })
    }

    /// In the integrity baseline's terms.
    pub fn digest(&self) -> Option<String> {
        match self {
            Entry::File { hash, .. } => Some(hash.clone()),
            Entry::Link(to) => Some(format!("link:{to}")),
            _ => None,
        }
    }
}

/// Same content (a file's mode is the release's business, not an edit).
fn same(a: Option<&Entry>, b: Option<&Entry>) -> bool {
    match (a, b) {
        (Some(Entry::File { hash: x, .. }), Some(Entry::File { hash: y, .. })) => x == y,
        (a, b) => a == b,
    }
}

pub fn sha256(path: &Path) -> std::io::Result<String> {
    let (mut f, mut h, mut buf) = (std::fs::File::open(path)?, Sha256::new(), vec![0u8; 1 << 16]);
    loop {
        match f.read(&mut buf)? {
            0 => return Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => h.update(&buf[..n]),
        }
    }
}

pub fn describe(path: &Path) -> std::io::Result<Option<Entry>> {
    let md = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if [std::io::ErrorKind::NotFound, std::io::ErrorKind::NotADirectory].contains(&e.kind()) => return Ok(None),
        Err(e) => return Err(e),
    };
    let t = md.file_type();
    Ok(Some(if t.is_symlink() {
        Entry::Link(std::fs::read_link(path)?.to_string_lossy().into_owned())
    } else if t.is_file() {
        Entry::File { hash: sha256(path)?, mode: md.mode() & 0o7777 }
    } else if t.is_dir() {
        Entry::Dir
    } else {
        Entry::Other
    }))
}

pub type Tree = BTreeMap<String, Entry>;

/// Every file and link below `top`, by its path there.
pub fn walk(top: &Path) -> std::io::Result<Tree> {
    let (mut out, mut todo) = (Tree::new(), vec![top.to_path_buf()]);
    while let Some(d) = todo.pop() {
        for e in std::fs::read_dir(&d)? {
            let p = e?.path();
            match describe(&p)? {
                Some(Entry::Dir) => todo.push(p),
                Some(e @ (Entry::File { .. } | Entry::Link(_))) => {
                    out.insert(p.strip_prefix(top).unwrap_or(&p).to_string_lossy().into_owned(), e);
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

/// {"path": entry} as the records keep it.
pub fn tree_from(v: Option<&Value>) -> Tree {
    v.and_then(Value::as_object).into_iter().flatten().filter_map(|(k, e)| Some((k.clone(), Entry::from_json(e)?))).collect()
}

fn load(p: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

fn save(p: &Path, v: &Value) -> std::io::Result<()> {
    sys::write_file(p, format!("{}\n", serde_json::to_string_pretty(v)?).as_bytes(), 0o644)
}

fn parent(p: &Path) -> std::io::Result<()> {
    p.parent().map_or(Ok(()), std::fs::create_dir_all)
}

/// A copy that is the same file: content, mode, times — and, as root, its owner.
fn copy_as_it_is(from: &Path, to: &Path) -> std::io::Result<()> {
    let md = std::fs::symlink_metadata(from)?;
    if md.file_type().is_symlink() {
        symlink(std::fs::read_link(from)?, to)?;
    } else {
        std::fs::copy(from, to)?;
        if let Ok(t) = md.modified() {
            std::fs::File::open(to)?.set_modified(t)?;
        }
    }
    if sys::euid() == 0 {
        lchown(to, Some(md.uid()), Some(md.gid()))?;
        if !md.file_type().is_symlink() { // (a change of owner drops setuid bits)
            std::fs::set_permissions(to, std::fs::Permissions::from_mode(md.mode() & 0o7777))?;
        }
    }
    Ok(())
}

/// Make `target` with `make(beside it)`, then move it into place: never written
/// THROUGH the target — where a link is (a tool that became a link to
/// veloguard-tools), that would overwrite what the link points to.
fn swap_in(target: &Path, make: impl FnOnce(&Path) -> std::io::Result<()>) -> std::io::Result<()> {
    parent(target)?;
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = target.with_file_name(format!(".{name}.vg-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp);
    let r = make(&tmp).and_then(|()| std::fs::rename(&tmp, target));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    r
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Op { Add, Replace, Vgnew, Remove }

impl Op {
    const ALL: [(Op, &'static str); 4] = [(Op::Add, "add"), (Op::Replace, "replace"), (Op::Vgnew, "vgnew"), (Op::Remove, "remove")];

    fn name(self) -> &'static str {
        Op::ALL.iter().find(|(o, _)| *o == self).map(|(_, n)| *n).unwrap_or("?")
    }
}

/// One change: what, where (below the root), and what the release has there.
struct Act { op: Op, path: String, new: Option<Entry> }

/// How a run went, in the person's terms: {word: paths}.
#[derive(Default)]
pub struct Report(BTreeMap<&'static str, Vec<String>>);

/// The report's words, in the order they're said.
const WORDS: &[(&str, &str)] = &[
    ("added", "new"), ("updated", "updated"),
    ("kept", "kept your edits (new version beside it as .vgnew)"),
    ("replaced_edit", "replaced your edit (your copy is in the backup)"),
    ("kept_removed", "gone from the release but you changed it — kept"),
    ("enabled", "enabled (new units)"), ("removed", "removed (gone from the release)"),
    ("skipped_denied", "refused (never touched by updates)"),
];

impl Report {
    fn add(&mut self, what: &'static str, path: impl Into<String>) {
        self.0.entry(what).or_default().push(path.into());
    }

    pub fn of(&self, what: &str) -> &[String] {
        self.0.get(what).map(Vec::as_slice).unwrap_or(&[])
    }

    fn to_json(&self) -> Value {
        Value::Object(WORDS.iter().map(|(k, _)| (k.to_string(), json!(self.of(k)))).collect::<Map<_, _>>())
    }

    fn text(&self, dry: bool) -> String {
        let mut out = format!("{}{} new, {} updated, {} kept, {} removed\n", if dry { "[dry run] " } else { "" }, self.of("added").len(),
                              self.of("updated").len(), self.of("kept").len(), self.of("removed").len());
        for (k, words) in &WORDS[2..] {
            let list = self.of(k);
            if list.is_empty() { continue; }
            out += &format!("  {words}:\n");
            for p in list.iter().take(40) {
                out += &if p.ends_with(')') || *k == "enabled" { format!("    {p}\n") } else { format!("    /{p}\n") };
            }
            if list.len() > 40 { out += &format!("    … and {} more\n", list.len() - 40); }
        }
        out
    }
}

pub struct Deploy { root: PathBuf, state: PathBuf, stage: PathBuf, commit: String }

struct Plan { staged: Tree, acts: Vec<Act>, modes: Vec<(String, u32)>, report: Report }

impl Deploy {
    fn plan(&self, base: &Tree) -> std::io::Result<Plan> {
        let prev = load(&self.state.join("manifest.json")).unwrap_or(Value::Null);
        let known = tree_from(prev.get("files"));
        let staged = walk(&self.stage)?;
        let (mut acts, mut modes, mut report) = (Vec::new(), Vec::new(), Report::default());
        let mut act = |op, path: &str, new: Option<&Entry>| acts.push(Act { op, path: path.into(), new: new.cloned() });
        for (rel, new) in &staged {
            if denied(rel) {
                report.add("skipped_denied", rel);
                continue;
            }
            let cur = describe(&self.root.join(rel))?;
            if let Some((scope, unit)) = enable_link(rel) {
                // Enable a unit only when it's new to this system; never undo a
                // choice. One that was here: its state is the owner's. A package's
                // unit, on the first run: don't guess.
                let ours = format!("etc/systemd/{scope}/{unit}");
                let here = staged.contains_key(&ours) && self.root.join(&ours).exists();
                if cur.is_none() && !known.contains_key(rel) && !here && (staged.contains_key(&ours) || !known.is_empty()) {
                    act(Op::Add, rel, Some(new));
                    report.add("enabled", unit);
                }
                continue;
            }
            if same(cur.as_ref(), Some(new)) {
                // (a script that lost its +x gets it back; your config's mode is yours)
                if let (Some(Entry::File { mode: have, .. }), Entry::File { mode, .. }) = (&cur, new) {
                    if have != mode && !is_config(rel) { modes.push((rel.clone(), mode & 0o777)); }
                }
                continue;
            }
            let was = known.get(rel).or_else(|| base.get(rel));
            match &cur {
                None => { act(Op::Add, rel, Some(new)); report.add("added", rel); }
                Some(Entry::Dir) => report.add("kept", format!("{rel} (a directory is there)")),
                Some(c) if was.is_some_and(|w| same(Some(c), Some(w))) => { // untouched since we put it there
                    act(Op::Replace, rel, Some(new));
                    report.add("updated", rel);
                }
                Some(_) if is_config(rel) => { act(Op::Vgnew, rel, Some(new)); report.add("kept", rel); } // yours: ours beside it
                Some(_) => {                                                                              // our code: yours backed up
                    act(Op::Replace, rel, Some(new));
                    report.add(if was.is_some() { "replaced_edit" } else { "updated" }, rel);
                }
            }
        }
        // gone from the release: what we put there and nobody changed
        let gone_from = if known.is_empty() { base } else { &known };
        for (rel, old) in gone_from.iter().filter(|(r, _)| !staged.contains_key(*r) && !denied(r) && !retired(r) && enable_link(r).is_none()) {
            match describe(&self.root.join(rel))? {
                None => {}
                Some(c) if same(Some(&c), Some(old)) => { act(Op::Remove, rel, None); report.add("removed", rel); }
                Some(_) => report.add("kept_removed", rel),
            }
        }
        for r in RETIRED.iter().flat_map(|(dir, names)| names.iter().map(move |n| format!("{dir}{n}"))) {
            let at = self.root.join(r.trim_end_matches('/'));
            let found: Vec<String> = match describe(&at)? {
                Some(Entry::Dir) => walk(&at)?.into_keys().map(|f| format!("{r}{f}")).collect(),
                Some(_) => vec![r.trim_end_matches('/').into()],
                None => vec![],
            };
            // (Python's cache of a file goes with the file: tidy)
            for rel in found.iter().filter(|f| !staged.contains_key(*f) && !f.ends_with(".pyc")) {
                act(Op::Remove, rel, None);
                report.add("removed", rel.as_str());
            }
        }
        Ok(Plan { staged, acts, modes, report })
    }

    /// Put the release on the system; the backup's folder with the report.
    fn run(&self, plan: &Plan) -> std::io::Result<PathBuf> {
        let now = sys::now();
        let stamp = format!("{}.{:06}", sys::strftime("%Y%m%dT%H%M%S", now), (now.fract() * 1e6) as u32); // sortable, one per run
        let backup = self.state.join("backups").join(&stamp);
        std::fs::create_dir_all(&backup)?;
        let prev = load(&self.state.join("manifest.json"));
        if let Some(p) = &prev {
            save(&backup.join("manifest.json"), p)?;
        }
        // The run before this one: its record goes to its backup (see `undoable`).
        if let Some(run) = load(&self.state.join("last-run.json")) && let Some(kept) = backup_of(&self.state, &run).filter(|b| b.is_dir()) {
            save(&kept.join("run.json"), &run)?;
        }
        // On record before the first change: what a rollback undoes.
        let time = sys::strftime("%Y-%m-%dT%H:%M:%S%z", now);
        let actions: Vec<Value> = plan.acts.iter()
            .map(|a| json!({"op": a.op.name(), "path": a.path, "new": a.new.as_ref().map(Entry::to_json)})).collect();
        save(&self.state.join("last-run.json"), &json!({
            "commit": self.commit, "previous": prev.as_ref().and_then(|p| p.get("commit")), "time": time,
            "backup": format!("backups/{stamp}"), "actions": actions}))?;
        for a in &plan.acts {
            self.act(a, &backup).map_err(|e| std::io::Error::new(e.kind(), format!("/{}: {e}", a.path)))?;
        }
        for (rel, mode) in &plan.modes {
            std::fs::set_permissions(self.root.join(rel), std::fs::Permissions::from_mode(*mode))?;
        }
        let files: Map<String, Value> = plan.staged.iter().filter(|(r, _)| !denied(r)).map(|(r, e)| (r.clone(), e.to_json())).collect();
        save(&self.state.join("manifest.json"), &json!({"commit": self.commit, "time": time, "files": files}))?;
        self.prune(3);
        Ok(backup)
    }

    fn act(&self, a: &Act, backup: &Path) -> std::io::Result<()> {
        let target = self.root.join(&a.path);
        if matches!(a.op, Op::Replace | Op::Remove) {
            let kept = backup.join("files").join(&a.path);
            parent(&kept)?;
            copy_as_it_is(&target, &kept)?;
        }
        let put = |target: &Path| -> std::io::Result<()> {
            if target.is_dir() && !target.is_symlink() {
                return Err(std::io::Error::other("a directory is there"));
            }
            swap_in(target, |tmp| {
                match &a.new {
                    Some(Entry::Link(to)) => symlink(to, tmp)?,
                    Some(Entry::File { mode, .. }) => {
                        std::fs::copy(self.stage.join(&a.path), tmp)?;
                        std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(mode & 0o777))?; // never setuid/setgid
                    }
                    _ => return Err(std::io::Error::other("nothing to put there")),
                }
                if sys::euid() == 0 { lchown(tmp, Some(0), Some(0))?; }
                Ok(())
            })
        };
        match a.op {
            Op::Add | Op::Replace => put(&target),
            Op::Vgnew => put(&PathBuf::from(format!("{}.vgnew", target.display()))),
            Op::Remove => { std::fs::remove_file(&target)?; self.tidy(&a.path); Ok(()) }
        }
    }

    /// After a removal: Python's cache of that file, and folders of ours that
    /// are empty now.
    fn tidy(&self, rel: &str) {
        if !OURS.iter().any(|o| rel.starts_with(o)) { return; }
        let p = self.root.join(rel);
        let (Some(dir), Some(stem)) = (p.parent(), p.file_stem().map(|s| format!("{}.", s.to_string_lossy()))) else { return };
        let cache = dir.join("__pycache__");
        if rel.ends_with(".py") {
            for e in std::fs::read_dir(&cache).into_iter().flatten().flatten() {
                let n = e.file_name().to_string_lossy().into_owned();
                if n.starts_with(&stem) && n.ends_with(".pyc") { let _ = std::fs::remove_file(e.path()); }
            }
            let _ = std::fs::remove_dir(&cache);
        }
        let mut d = Path::new(rel).parent();
        while let Some(x) = d.filter(|x| OURS.iter().any(|o| x.to_string_lossy().starts_with(o))) {
            if std::fs::remove_dir(self.root.join(x)).is_err() { break; } // (only when empty)
            d = x.parent();
        }
    }

    /// Our own backups: the last few runs. One that changed nothing has nothing to keep.
    fn prune(&self, keep: usize) {
        let mut kept = 0;
        for (i, dir) in backups(&self.state).iter().enumerate() {
            let idle = i > 0 && load(&dir.join("run.json")).is_some_and(|r| !changed_something(&r));
            if idle || kept == keep { let _ = std::fs::remove_dir_all(dir); } else { kept += 1; }
        }
    }
}

/// The runs' backups, the latest first.
fn backups(state: &Path) -> Vec<PathBuf> {
    let mut runs: Vec<PathBuf> = std::fs::read_dir(state.join("backups")).into_iter().flatten().flatten()
        .map(|e| e.path()).filter(|p| p.is_dir()).collect();
    runs.sort_by(|a, b| b.cmp(a));
    runs
}

fn changed_something(run: &Value) -> bool { run["actions"].as_array().is_some_and(|a| !a.is_empty()) }

/// The backup a run's record names: "backups/STAMP" in our own state, nothing else.
pub fn backup_of(state: &Path, run: &Value) -> Option<PathBuf> {
    let kept_in = run["backup"].as_str()?;
    let stamp = kept_in.strip_prefix("backups/")?;
    (!stamp.is_empty() && !stamp.contains('/') && !stamp.starts_with('.')).then(|| state.join(kept_in))
}

/// The run a rollback undoes: the last one, or — when that changed nothing — the one
/// before it that did. (`last-run.json` always tells of the latest run.)
pub fn undoable(state: &Path) -> Option<Value> {
    let last = load(&state.join("last-run.json")).filter(Value::is_object)?;
    if changed_something(&last) { return Some(last); }
    backups(state).iter().find_map(|b| load(&b.join("run.json")).filter(changed_something))
}

/// Put the last run back: what it says it did, or why there's nothing to undo.
pub fn rollback(root: &Path, state: &Path) -> Result<String, String> {
    let io = |e: std::io::Error| e.to_string();
    let last = state.join("last-run.json");
    let run = undoable(state).ok_or("nothing to roll back (no upgrade that changed something is on record, or it was already rolled back)")?;
    let backup = backup_of(state, &run).ok_or_else(|| format!("the record of the last upgrade is damaged ({})", last.display()))?;
    let (mut undone, mut skipped) = (0, Vec::new());
    for a in run["actions"].as_array().into_iter().flatten().rev() {
        let (Some(rel), Some(op)) = (a["path"].as_str(), Op::ALL.iter().find(|(_, n)| a["op"] == *n).map(|(o, _)| *o)) else { continue };
        if rel.starts_with('/') || rel.split('/').any(|c| c == "..") { continue; }
        let new = Entry::from_json(&a["new"]);
        let target = root.join(rel);
        let cur = describe(&target).map_err(io)?;
        let unlink = |p: &Path| std::fs::remove_file(p).map_err(|e| format!("{}: {e}", p.display()));
        match op {
            Op::Add if cur.is_none() => {}
            Op::Add if same(cur.as_ref(), new.as_ref()) => { unlink(&target)?; undone += 1; }
            Op::Add => skipped.push(format!("{rel} (changed since)")),
            Op::Vgnew => {
                let v = PathBuf::from(format!("{}.vgnew", target.display()));
                if new.is_some() && same(describe(&v).map_err(io)?.as_ref(), new.as_ref()) { unlink(&v)?; undone += 1; }
            }
            Op::Replace | Op::Remove => {
                let saved = backup.join("files").join(rel);
                let old = describe(&saved).map_err(io)?;
                if old.is_none() || same(cur.as_ref(), old.as_ref()) { continue; } // the run stopped before this one
                if op == Op::Replace && !same(cur.as_ref(), new.as_ref()) { skipped.push(format!("{rel} (changed since)")); continue; }
                if op == Op::Remove && cur.is_some() { skipped.push(format!("{rel} (something is there now)")); continue; }
                swap_in(&target, |tmp| copy_as_it_is(&saved, tmp)).map_err(|e| format!("{}: {e}", target.display()))?;
                undone += 1;
            }
        }
    }
    match load(&backup.join("manifest.json")) {
        Some(prev) => save(&state.join("manifest.json"), &prev).map_err(io)?,
        None => { let _ = std::fs::remove_file(state.join("manifest.json")); }
    }
    // one step back, not more: no earlier run is left to undo
    save(&state.join(format!("rolled-back-{}.json", sys::strftime("%Y%m%dT%H%M%S", sys::now()))), &run).map_err(io)?;
    std::fs::remove_file(last).map_err(io)?;
    for b in backups(state) { let _ = std::fs::remove_file(b.join("run.json")); }
    let mut out = format!("rolled back {undone} change(s) from the upgrade to {}\n", sys::head(run["commit"].as_str().unwrap_or(""), 12));
    for s in skipped { out += &format!("  left as it is: {s}\n"); }
    Ok(out)
}

const USAGE: &str = "usage: veloguard sysdeploy --stage DIR --commit SHA [--root /] [--state DIR] [--base DIR] [--dry-run] [--json]
       veloguard sysdeploy --rollback [--root /] [--state DIR]";

pub fn main(args: &[String]) -> i32 {
    let mut o: BTreeMap<&str, String> = BTreeMap::new();
    let mut on: BTreeSet<&str> = BTreeSet::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (k, v) = a.split_once('=').map(|(k, v)| (k, Some(v.to_string()))).unwrap_or((a, None));
        match k {
            "--stage" | "--root" | "--state" | "--commit" | "--base" => match v.or_else(|| it.next().cloned()) {
                Some(v) => { o.insert(k, v); }
                None => { eprintln!("sysdeploy: {k} needs a value\n{USAGE}"); return 2; }
            },
            "--dry-run" | "--json" | "--rollback" if v.is_none() => { on.insert(k); }
            "-h" | "--help" => { println!("{USAGE}"); return 0; }
            _ => { eprintln!("sysdeploy: unknown option {a}\n{USAGE}"); return 2; }
        }
    }
    let path = |k: &str, default: &str| PathBuf::from(o.get(k).map(String::as_str).unwrap_or(default));
    let (root, state) = (path("--root", "/"), path("--state", "/var/lib/veloguard/upgrade"));
    if on.contains("--rollback") {
        return match rollback(&root, &state) {
            Ok(t) => { print!("{t}"); 0 }
            Err(e) => { println!("{e}"); 1 }
        };
    }
    let (stage, commit) = (path("--stage", ""), o.get("--commit").cloned().unwrap_or_default());
    if !stage.is_dir() || !(7..=64).contains(&commit.len()) || !commit.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        eprintln!("sysdeploy: --stage DIR and --commit SHA are required\n{USAGE}");
        return 2;
    }
    let dry = on.contains("--dry-run");
    let d = Deploy { root, state, stage, commit };
    let done = (|| {
        let base = o.get("--base").map(PathBuf::from).filter(|b| b.is_dir()).map(|b| walk(&b)).transpose()?.unwrap_or_default();
        let plan = d.plan(&base)?;
        let backup = if dry { None } else { Some(d.run(&plan)?) };
        Ok::<_, std::io::Error>((plan.report, backup))
    })();
    match done {
        Err(e) => { eprintln!("sysdeploy: {e}"); 1 }
        Ok((report, _)) if on.contains("--json") => { println!("{}", report.to_json()); 0 }
        Ok((report, backup)) => {
            print!("{}", report.text(dry));
            if let Some(b) = backup { println!("  backup: {}", b.display()); }
            0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sys::TempDir;

    struct Lab { d: TempDir, n: std::cell::Cell<u32> }

    impl Lab {
        fn new() -> Lab {
            let l = Lab { d: TempDir::new("vg-deploy-").unwrap(), n: Default::default() };
            std::fs::create_dir(l.root()).unwrap();
            l
        }
        fn root(&self) -> PathBuf { self.d.join("root") }
        fn state(&self) -> PathBuf { self.d.join("state") }
        fn at(&self, rel: &str) -> PathBuf { self.root().join(rel) }
        fn read(&self, rel: &str) -> String { std::fs::read_to_string(self.at(rel)).unwrap() }
        fn write(&self, rel: &str, text: &str) { put(&self.at(rel), text, 0o644) }
        fn mode(&self, rel: &str) -> u32 { std::fs::metadata(self.at(rel)).unwrap().mode() & 0o777 }
        fn there(&self, rel: &str) -> bool { self.at(rel).symlink_metadata().is_ok() }

        /// A laid-out release; "-> target" is a link.
        fn release(&self, files: &[(&str, &str)]) -> PathBuf {
            self.n.set(self.n.get() + 1);
            let stage = self.d.join(&format!("stage{}", self.n.get()));
            std::fs::create_dir(&stage).unwrap();
            for (rel, text) in files {
                let program = ["usr/local/bin/", "opt/veloguard/bin/"].iter().any(|p| rel.starts_with(p));
                match text.strip_prefix("-> ") {
                    Some(to) => { parent(&stage.join(rel)).unwrap(); symlink(to, stage.join(rel)).unwrap(); }
                    None => put(&stage.join(rel), text, if program { 0o755 } else { 0o644 }),
                }
            }
            stage
        }
        fn job(&self, files: &[(&str, &str)], commit: char) -> Deploy {
            Deploy { root: self.root(), state: self.state(), stage: self.release(files), commit: commit.to_string().repeat(40) }
        }
        fn deploy(&self, files: &[(&str, &str)], commit: char) -> Report {
            let d = self.job(files, commit);
            let p = d.plan(&Tree::new()).unwrap();
            d.run(&p).unwrap();
            p.report
        }
        fn rollback(&self) -> Result<String, String> { rollback(&self.root(), &self.state()) }
    }

    fn put(p: &Path, text: &str, mode: u32) {
        parent(p).unwrap();
        std::fs::write(p, text).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
    }

    const PORTS: &str = "etc/veloguard/open-ports";
    const X: &str = "usr/local/bin/x";

    #[test]
    fn a_first_install_adds_and_records() {
        let l = Lab::new();
        let r = l.deploy(&[("usr/local/bin/veloguard-voice", "v1"), (PORTS, "22\n")], 'a');
        assert_eq!(r.of("added"), [PORTS, "usr/local/bin/veloguard-voice"]);
        assert_eq!(l.mode("usr/local/bin/veloguard-voice"), 0o755);
        let m = load(&l.state().join("manifest.json")).unwrap();
        assert_eq!(m["commit"], "a".repeat(40));
        assert_eq!(m["files"][PORTS]["m"], "0o644"); // the record as Python wrote it
    }

    #[test]
    fn untouched_files_follow_the_release() {
        let l = Lab::new();
        l.deploy(&[(X, "v1"), (PORTS, "22\n")], 'a');
        assert_eq!(l.deploy(&[(X, "v2"), (PORTS, "22\n443\n")], 'b').of("updated"), [PORTS, X]);
        assert_eq!((l.read(X), l.read(PORTS)), ("v2".into(), "22\n443\n".into()));
    }

    /// A rule names a program: an old rule kept beside the new program would
    /// ask for a password again (or let the wrong one through).
    #[test]
    fn a_password_rule_goes_with_the_program_it_names() {
        let l = Lab::new();
        let rule = "etc/polkit-1/rules.d/49-veloguard-session-switch.rules";
        l.write(rule, "names the old program");
        l.write("etc/polkit-1/rules.d/10-mine.rules", "mine");
        let r = l.deploy(&[(rule, "names the new program")], 'a'); // (no base: the first update of an old disc)
        assert_eq!((r.of("updated"), r.of("kept").len()), (&[rule.to_string()][..], 0));
        assert_eq!((l.read(rule), l.read("etc/polkit-1/rules.d/10-mine.rules")), ("names the new program".into(), "mine".into()));
    }

    #[test]
    fn your_config_edits_are_kept_with_ours_beside_them() {
        let (l, policy) = (Lab::new(), "opt/veloguard/policy.json");
        l.deploy(&[(PORTS, "22\n"), (policy, "1")], 'a');
        l.write(PORTS, "22\n8080\n");
        l.write(policy, "mine");
        assert_eq!(l.deploy(&[(PORTS, "22\n443\n"), (policy, "2")], 'b').of("kept"), [PORTS, policy]);
        assert_eq!((l.read(PORTS), l.read(policy)), ("22\n8080\n".into(), "mine".into()));
        assert_eq!(l.read("etc/veloguard/open-ports.vgnew"), "22\n443\n");
        l.deploy(&[(PORTS, "993\n"), (policy, "2")], 'c'); // the next one: still yours, the .vgnew fresh
        assert_eq!((l.read(PORTS), l.read("etc/veloguard/open-ports.vgnew")), ("22\n8080\n".into(), "993\n".into()));
    }

    #[test]
    fn our_code_you_edited_is_replaced_and_backed_up() {
        let (l, qml) = (Lab::new(), "etc/xdg/quickshell/veloguard/shell.qml");
        l.deploy(&[(qml, "v1")], 'a');
        l.write(qml, "v1 + my tweak");
        assert_eq!(l.deploy(&[(qml, "v2")], 'b').of("replaced_edit"), [qml]);
        assert_eq!(l.read(qml), "v2");
        let run = load(&l.state().join("last-run.json")).unwrap();
        let kept = l.state().join(run["backup"].as_str().unwrap()).join("files").join(qml);
        assert_eq!(std::fs::read_to_string(kept).unwrap(), "v1 + my tweak");
    }

    #[test]
    fn a_first_update_is_careful_and_the_installed_release_as_base_helps() {
        let l = Lab::new();
        l.write(PORTS, "22\n");
        l.write(X, "old");
        let new = [(PORTS, "22\n443\n"), (X, "new")];
        let with_base = l.job(&new, 'a').plan(&walk(&l.release(&[(PORTS, "22\n")])).unwrap()).unwrap();
        assert_eq!(with_base.report.of("updated"), [PORTS, X]); // as the disc left it
        let r = l.deploy(&new, 'a'); // no base: a config that differs can't be told from an edit
        assert_eq!((r.of("kept"), r.of("updated")), (&[PORTS.to_string()][..], &[X.to_string()][..]));
        assert_eq!(l.read(PORTS), "22\n");
    }

    #[test]
    fn gone_from_the_release_is_removed_only_untouched_and_tidied() {
        let l = Lab::new();
        l.deploy(&[("usr/local/bin/a", "1"), ("usr/local/bin/b", "1"), ("opt/veloguard/old/x.py", "1"), (PORTS, "1")], 'a');
        l.write("usr/local/bin/b", "mine");
        l.write("opt/veloguard/old/__pycache__/x.cpython-314.pyc", "cache");
        let r = l.deploy(&[(PORTS, "1")], 'b');
        assert_eq!(r.of("removed"), ["opt/veloguard/old/x.py", "usr/local/bin/a"]);
        assert_eq!(r.of("kept_removed"), ["usr/local/bin/b"]);
        assert!(!l.there("usr/local/bin/a") && l.read("usr/local/bin/b") == "mine");
        assert!(!l.there("opt/veloguard/old") && l.there("usr/local/bin")); // our folder, emptied; not theirs
        l.rollback().unwrap();
        assert_eq!(l.read("opt/veloguard/old/x.py"), "1");
    }

    /// The first update of a system whose disc didn't say which release it was.
    #[test]
    fn the_python_guard_and_the_old_scripts_go_whatever_is_known() {
        let l = Lab::new();
        for (p, t) in [("opt/veloguard/guardd/a.py", "1"), ("opt/veloguard/guardd/sub/b.py", "mine"), ("opt/veloguard/guardd/__pycache__/a.cpython-314.pyc", "c"),
                       ("opt/veloguard/bin/veloguard-mcp-rs", "elf"), ("opt/veloguard/bin/mine", "x"),
                       ("usr/share/veloguard/hardware/lib.sh", "sh"), ("usr/share/veloguard/hardware/mine.sh", "x")] { l.write(p, t); }
        let r = l.deploy(&[("opt/veloguard/bin/veloguard", "new")], 'a');
        assert_eq!(r.of("removed"), ["opt/veloguard/guardd/a.py", "opt/veloguard/guardd/sub/b.py", "opt/veloguard/bin/veloguard-mcp-rs",
                                     "usr/share/veloguard/hardware/lib.sh"]);
        assert!(!l.there("opt/veloguard/guardd") && l.there("opt/veloguard/bin/mine") && l.there("usr/share/veloguard/hardware/mine.sh"));
        assert!(l.deploy(&[("opt/veloguard/bin/veloguard", "newer")], 'b').of("removed").is_empty());
        let l = Lab::new();
        l.write("opt/veloguard/guardd/a.py", "1");
        l.deploy(&[("opt/veloguard/bin/veloguard", "new")], 'a');
        l.rollback().unwrap();
        assert_eq!(l.read("opt/veloguard/guardd/a.py"), "1");
    }

    #[test]
    fn user_data_and_the_systems_identity_are_never_written() {
        let l = Lab::new();
        l.write("home/tester/notes.txt", "mine");
        l.write("etc/hostname", "my-laptop\n");
        let evil = ["home/tester/notes.txt", "root/.bashrc", "etc/hostname", "etc/sudoers.d/10-wheel-nopasswd",
                    "var/lib/veloguard/trusted-ssids", "opt/veloguard/.venv/bin/python", "opt/veloguard/voice-models/kws/x",
                    "etc/sddm.conf.d/10-veloguard-autologin.conf", "boot/grub/grub.cfg", "etc/pacman.conf"];
        let mut files: Vec<(&str, &str)> = evil.iter().map(|p| (*p, "x")).collect();
        files.push(("usr/local/bin/ok", "fine"));
        files.push((THEME_DROPIN, "[Theme]\n"));
        let r = l.deploy(&files, 'a');
        assert_eq!(r.of("added"), [THEME_DROPIN, "usr/local/bin/ok"]);
        assert_eq!(r.of("skipped_denied").len(), evil.len());
        assert_eq!((l.read("home/tester/notes.txt"), l.read("etc/hostname")), ("mine".into(), "my-laptop\n".into()));
        for p in evil { assert!(l.there(p) == ["home/tester/notes.txt", "etc/hostname"].contains(&p), "{p}"); }
    }

    #[test]
    fn enabling_is_for_new_units_and_your_choices_stay() {
        let l = Lab::new();
        let (unit, new) = ("etc/systemd/system/veloguard-firewall.service", "etc/systemd/system/veloguard-new.service");
        let wants = "etc/systemd/system/multi-user.target.wants/veloguard-firewall.service";
        let new_wants = "etc/systemd/system/multi-user.target.wants/veloguard-new.service";
        let package = "etc/systemd/system/timers.target.wants/clamav-freshclam-once.timer";
        l.write(unit, "[Unit]\n"); // installed, and disabled by you
        let rel = [(unit, "[Unit]\n"), (new, "[Unit]\n"), (wants, "-> ../veloguard-firewall.service"),
                   (new_wants, "-> ../veloguard-new.service"), (package, "-> /usr/lib/systemd/system/clamav-freshclam-once.timer")];
        assert_eq!(l.deploy(&rel, 'a').of("enabled"), ["veloguard-new.service"]);
        assert!(!l.there(wants) && !l.there(package));
        std::fs::remove_file(l.at(new_wants)).unwrap(); // you disable the new one
        assert!(l.deploy(&rel, 'b').of("enabled").is_empty() && !l.there(new_wants));
    }

    #[test]
    fn a_lost_executable_bit_comes_back_but_config_modes_are_yours() {
        let (l, nft) = (Lab::new(), "etc/veloguard/firewall.nft");
        l.deploy(&[(X, "1"), (nft, "t")], 'a');
        std::fs::set_permissions(l.at(X), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(l.at(nft), std::fs::Permissions::from_mode(0o600)).unwrap();
        l.deploy(&[(X, "1"), (nft, "t")], 'b');
        assert_eq!((l.mode(X), l.mode(nft)), (0o755, 0o600));
    }

    #[test]
    fn a_plan_changes_nothing() {
        let l = Lab::new();
        l.write(X, "old");
        let p = l.job(&[(X, "new"), ("usr/local/bin/y", "new")], 'a').plan(&Tree::new()).unwrap();
        assert_eq!(p.report.of("added"), ["usr/local/bin/y"]);
        assert!(l.read(X) == "old" && !l.there("usr/local/bin/y") && !l.state().exists());
        assert!(p.report.text(true).starts_with("[dry run] 1 new, 1 updated, 0 kept, 0 removed\n"));
    }

    #[test]
    fn nothing_is_written_through_a_link() {
        // a script that became a link to a program many names share
        let (l, tool) = (Lab::new(), "usr/local/bin/tool-a");
        l.deploy(&[(tool, "old script"), ("opt/veloguard/bin/keep", "k")], 'a');
        l.deploy(&[(tool, "-> ../../../opt/veloguard/bin/tools"), ("opt/veloguard/bin/tools", "program"), ("opt/veloguard/bin/keep", "k")], 'b');
        assert_eq!(l.read(tool), "program");
        let mut in_use = std::fs::File::open(l.at("opt/veloguard/bin/tools")).unwrap();
        l.rollback().unwrap();
        assert!(!l.at(tool).is_symlink() && l.read(tool) == "old script");
        let mut said = String::new();
        in_use.read_to_string(&mut said).unwrap();
        assert_eq!(said, "program");
        assert_eq!(std::fs::read_dir(l.at("usr/local/bin")).unwrap().count(), 1); // no leftovers
    }

    #[test]
    fn rollback_puts_the_last_run_back_once() {
        let l = Lab::new();
        l.deploy(&[(X, "v1"), ("usr/local/bin/gone", "1"), (PORTS, "22\n")], 'a');
        l.write(PORTS, "22\n8080\n");
        l.deploy(&[(X, "v2"), ("usr/local/bin/new", "1"), (PORTS, "22\n443\n")], 'b');
        let said = l.rollback().unwrap();
        assert_eq!(said, format!("rolled back 4 change(s) from the upgrade to {}\n", "b".repeat(12)));
        assert_eq!((l.read(X), l.read("usr/local/bin/gone"), l.read(PORTS)), ("v1".into(), "1".into(), "22\n8080\n".into()));
        assert!(!l.there("usr/local/bin/new") && !l.there("etc/veloguard/open-ports.vgnew"));
        assert_eq!(load(&l.state().join("manifest.json")).unwrap()["commit"], "a".repeat(40));
        assert!(l.rollback().unwrap_err().starts_with("nothing to roll back"));
    }

    #[test]
    fn a_run_that_changed_nothing_is_not_what_rollback_undoes() {
        let l = Lab::new();
        l.deploy(&[(X, "v1")], 'a');
        assert_eq!(l.rollback().unwrap(), format!("rolled back 1 change(s) from the upgrade to {}\n", "a".repeat(12)));
        l.deploy(&[(X, "v1")], 'a');
        l.deploy(&[(X, "v2")], 'b');
        for c in ['c', 'd', 'e', 'f'] { l.deploy(&[(X, "v2")], c); } // more than the backups kept
        assert_eq!(undoable(&l.state()).unwrap()["commit"], "b".repeat(40));
        assert_eq!(l.rollback().unwrap(), format!("rolled back 1 change(s) from the upgrade to {}\n", "b".repeat(12)));
        assert_eq!(l.read(X), "v1");
        assert_eq!(load(&l.state().join("manifest.json")).unwrap()["commit"], "a".repeat(40));
        // one step back, as ever: also when a run without changes comes next
        assert!(l.rollback().unwrap_err().starts_with("nothing to roll back"));
        l.deploy(&[(X, "v1")], 'a');
        assert!(l.rollback().unwrap_err().starts_with("nothing to roll back"));
        assert_eq!(l.read(X), "v1");
    }

    #[test]
    fn a_run_that_stopped_half_way_is_undone_too() {
        let l = Lab::new();
        l.deploy(&[("usr/local/bin/a", "v1"), ("usr/local/bin/b", "v1"), ("usr/local/bin/z", "v1")], 'a');
        let d = l.job(&[("usr/local/bin/a", "v2"), ("usr/local/bin/b", "v2"), ("usr/local/bin/new/er", "v2")], 'b');
        let p = d.plan(&Tree::new()).unwrap();
        l.write("usr/local/bin/new", "a file where a folder must go"); // it stops there: a and b are done, z isn't
        let e = d.run(&p).unwrap_err().to_string();
        assert!(e.starts_with("/usr/local/bin/new/er: "), "{e}");
        assert_eq!(l.read("usr/local/bin/a"), "v2");
        assert_eq!(l.rollback().unwrap(), format!("rolled back 2 change(s) from the upgrade to {}\n", "b".repeat(12)));
        for f in ["a", "b", "z"] { assert_eq!(l.read(&format!("usr/local/bin/{f}")), "v1", "{f}"); }
    }

    #[test]
    fn rollback_leaves_what_changed_since_and_refuses_a_damaged_record() {
        let l = Lab::new();
        l.deploy(&[(X, "v1")], 'a');
        l.deploy(&[(X, "v2"), ("usr/local/bin/new", "1")], 'b');
        l.write(X, "mine since");
        assert!(l.rollback().unwrap().contains("left as it is: usr/local/bin/x (changed since)"));
        assert!(l.read(X) == "mine since" && !l.there("usr/local/bin/new"));
        std::fs::write(l.state().join("last-run.json"), r#"{"commit": "x", "backup": "../../etc", "actions": [{"op": "add", "path": "x", "new": null}]}"#).unwrap();
        assert!(l.rollback().unwrap_err().contains("damaged"));
    }

    #[test]
    fn only_the_last_few_backups_are_kept() {
        let l = Lab::new();
        for i in 0..5 { l.deploy(&[(X, &format!("v{i}"))], char::from_digit(i, 16).unwrap()); }
        let mut runs: Vec<String> = std::fs::read_dir(l.state().join("backups")).unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        runs.sort();
        assert_eq!(runs.len(), 3);
        assert_eq!(load(&l.state().join("last-run.json")).unwrap()["backup"], format!("backups/{}", runs[2]));
    }

    #[test]
    fn the_command_line_wants_a_stage_and_a_commit() {
        let l = Lab::new();
        let run = |a: &[&str]| main(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let (root, stage) = (l.root().display().to_string(), l.release(&[(X, "1")]).display().to_string());
        assert_eq!(run(&["--stage", &stage]), 2);
        assert_eq!(run(&["--stage", &stage, "--commit", "not a commit"]), 2);
        assert_eq!(run(&["--stage", &stage, "--commit", "abcdef1", "--frobnicate"]), 2);
        let state = l.state().display().to_string();
        assert_eq!(run(&["--stage", &stage, &format!("--root={root}"), "--state", &state, "--commit", "abcdef1"]), 0);
        assert_eq!(l.read(X), "1");
    }
}
