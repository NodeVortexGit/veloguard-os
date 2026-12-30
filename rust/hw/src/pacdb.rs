//! pacman's local database (var/lib/pacman/local/<name>-<ver>/{desc,files}),
//! read directly: what is installed, what each package holds, depends on and
//! provides. Read-only.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Default)]
pub struct Pkg {
    pub name: String,
    pub version: String,
    pub depends: Vec<String>,  // names only (version constraints dropped)
    pub provides: Vec<String>, // names only
    pub size: u64,             // %SIZE% (installed bytes)
    pub files: Vec<String>,    // relative paths, no leading '/'
}

pub struct Db {
    pub pkgs: BTreeMap<String, Pkg>,
    /// dependency name → the packages that are it or provide it
    providers: BTreeMap<String, BTreeSet<String>>,
}

/// "foo>=1.2" / "libfoo.so=3-64" / "bar: why" → "foo" / "libfoo.so" / "bar"
pub fn dep_name(d: &str) -> String {
    let d = d.split(':').next().unwrap_or(d);
    let end = d.find(['<', '>', '=']).unwrap_or(d.len());
    d[..end].trim().to_string()
}

fn sections(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut cur: Option<String> = None;
    for line in text.lines() {
        if line.starts_with('%') && line.ends_with('%') && line.len() > 2 {
            cur = Some(line.trim_matches('%').to_string());
            out.entry(cur.clone().unwrap()).or_default();
        } else if line.is_empty() {
            cur = None;
        } else if let Some(c) = &cur {
            out.get_mut(c).unwrap().push(line.to_string());
        }
    }
    out
}

impl Db {
    pub fn load(root: &Path) -> std::io::Result<Db> {
        let local = root.join("var/lib/pacman/local");
        let mut pkgs = BTreeMap::new();
        for e in fs::read_dir(&local)? {
            let e = e?;
            if !e.file_type()?.is_dir() {
                continue;
            }
            let desc = match fs::read_to_string(e.path().join("desc")) {
                Ok(d) => sections(&d),
                Err(_) => continue,
            };
            let files = fs::read_to_string(e.path().join("files")).map(|f| sections(&f)).unwrap_or_default();
            let one = |k: &str| desc.get(k).and_then(|v| v.first()).cloned().unwrap_or_default();
            let p = Pkg {
                name: one("NAME"),
                version: one("VERSION"),
                depends: desc.get("DEPENDS").map(|v| v.iter().map(|d| dep_name(d)).collect()).unwrap_or_default(),
                provides: desc.get("PROVIDES").map(|v| v.iter().map(|d| dep_name(d)).collect()).unwrap_or_default(),
                size: one("SIZE").parse().unwrap_or(0),
                files: files.get("FILES").cloned().unwrap_or_default(),
            };
            if !p.name.is_empty() {
                pkgs.insert(p.name.clone(), p);
            }
        }
        let mut providers: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
        for p in pkgs.values() {
            providers.entry(p.name.clone()).or_default().insert(p.name.clone());
            for x in &p.provides {
                providers.entry(x.clone()).or_default().insert(p.name.clone());
            }
        }
        Ok(Db { pkgs, providers })
    }

    /// Installed packages holding files under usr/lib/firmware/ (directories
    /// excluded), with those files' firmware names: the path below
    /// usr/lib/firmware/, compression suffix dropped (.zst/.xz/.gz).
    pub fn firmware_files(&self) -> BTreeMap<String, Vec<String>> {
        let mut out = BTreeMap::new();
        for p in self.pkgs.values() {
            let names: Vec<String> = p
                .files
                .iter()
                .filter(|f| f.starts_with("usr/lib/firmware/") && !f.ends_with('/'))
                .map(|f| {
                    let n = &f["usr/lib/firmware/".len()..];
                    n.strip_suffix(".zst")
                        .or_else(|| n.strip_suffix(".xz"))
                        .or_else(|| n.strip_suffix(".gz"))
                        .unwrap_or(n)
                        .to_string()
                })
                .collect();
            if !names.is_empty() {
                out.insert(p.name.clone(), names);
            }
        }
        out
    }

    /// Who satisfies the dependency name `d`: the package itself or one that provides it.
    pub fn satisfiers(&self, d: &str) -> BTreeSet<String> {
        self.providers.get(d).cloned().unwrap_or_default()
    }

    pub fn has(&self, name: &str) -> bool {
        self.pkgs.contains_key(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_desc_and_files() {
        let d = crate::tmpdir("vg-pacdb");
        let p = d.join("var/lib/pacman/local/linux-firmware-intel-20261224-2");
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("desc"), "%NAME%\nlinux-firmware-intel\n\n%VERSION%\n20261224-2\n\n%SIZE%\n101626880\n\n%DEPENDS%\nlinux-firmware-whence\n\n").unwrap();
        fs::write(p.join("files"), "%FILES%\nusr/\nusr/lib/\nusr/lib/firmware/\nusr/lib/firmware/iwlwifi-cc-a0-77.ucode.zst\nusr/lib/firmware/intel/ibt-12-16.sfi.zst\n\n").unwrap();
        let q = d.join("var/lib/pacman/local/linux-firmware-20261224-2");
        fs::create_dir_all(&q).unwrap();
        fs::write(q.join("desc"), "%NAME%\nlinux-firmware\n\n%VERSION%\n20261224-2\n\n%DEPENDS%\nlinux-firmware-intel=20261224-2\nlinux-firmware-nvidia\n\n").unwrap();
        let db = Db::load(&d).unwrap();
        let fw = db.firmware_files();
        assert_eq!(fw["linux-firmware-intel"], ["iwlwifi-cc-a0-77.ucode", "intel/ibt-12-16.sfi"]);
        assert!(!fw.contains_key("linux-firmware"));
        assert_eq!(db.pkgs["linux-firmware"].depends, ["linux-firmware-intel", "linux-firmware-nvidia"]);
        assert_eq!(db.pkgs["linux-firmware-intel"].size, 101626880);
        assert_eq!(dep_name("libhyprgraphics.so=5-64"), "libhyprgraphics.so");
        let _ = fs::remove_dir_all(&d);
    }
}
