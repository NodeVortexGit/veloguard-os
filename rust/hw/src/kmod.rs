//! The kernel's module index, read the way kmod reads it: modules.alias
//! (modalias patterns → module), modules.dep (module → the modules it needs),
//! modules.builtin + modules.builtin.modinfo (drivers built into the kernel,
//! with the firmware they declare). A loadable module's own firmware list
//! comes from `modinfo -F firmware`, one call for all of them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::glob;

pub fn norm(name: &str) -> String {
    name.replace('-', "_")
}

/// "kernel/drivers/net/wireless/iwlwifi.ko.zst" → "iwlwifi"
pub fn name_of(path: &str) -> String {
    let base = path.rsplit('/').next().unwrap_or(path);
    let stem = base.split(".ko").next().unwrap_or(base);
    norm(stem)
}

pub struct Index {
    pub dir: PathBuf,
    pub kver: String,
    /// (literal prefix, pattern, module), sorted by prefix
    aliases: Vec<(String, String, String)>,
    /// module → the modules it depends on (names)
    deps: BTreeMap<String, Vec<String>>,
    builtin: BTreeSet<String>,
    builtin_firmware: BTreeMap<String, Vec<String>>,
}

impl Index {
    /// /usr/lib/modules/<kver> under `root`
    pub fn load(root: &Path, kver: &str) -> std::io::Result<Index> {
        let dir = root.join("usr/lib/modules").join(kver);
        let mut aliases = Vec::new();
        let alias_file = fs::read_to_string(dir.join("modules.alias"))?;
        let builtin_alias = fs::read_to_string(dir.join("modules.builtin.alias")).unwrap_or_default();
        for line in alias_file.lines().chain(builtin_alias.lines()) {
            let mut it = line.split_whitespace();
            if it.next() != Some("alias") {
                continue;
            }
            if let (Some(pat), Some(m)) = (it.next(), it.next()) {
                aliases.push((glob::literal_prefix(pat).to_string(), pat.to_string(), norm(m)));
            }
        }
        aliases.sort();
        let mut deps = BTreeMap::new();
        for line in fs::read_to_string(dir.join("modules.dep")).unwrap_or_default().lines() {
            if let Some((m, rest)) = line.split_once(':') {
                deps.insert(name_of(m), rest.split_whitespace().map(name_of).collect());
            }
        }
        let builtin = fs::read_to_string(dir.join("modules.builtin"))
            .unwrap_or_default()
            .lines()
            .map(name_of)
            .collect();
        let mut builtin_firmware: BTreeMap<String, Vec<String>> = BTreeMap::new();
        if let Ok(raw) = fs::read(dir.join("modules.builtin.modinfo")) {
            for rec in raw.split(|b| *b == 0) {
                let rec = String::from_utf8_lossy(rec);
                if let Some((key, fw)) = rec.split_once("=")
                    && let Some((m, k)) = key.split_once('.')
                    && k == "firmware"
                {
                    builtin_firmware.entry(norm(m)).or_default().push(fw.to_string());
                }
            }
        }
        Ok(Index { dir, kver: kver.to_string(), aliases, deps, builtin, builtin_firmware })
    }

    /// The modules whose aliases match this modalias.
    pub fn resolve(&self, modalias: &str) -> BTreeSet<String> {
        // aliases are sorted by literal prefix; scan the ones whose prefix is
        // a prefix of the modalias (the empty prefix — a pattern starting with
        // a wildcard — included)
        let mut out = BTreeSet::new();
        for (prefix, pat, m) in &self.aliases {
            if modalias.starts_with(prefix.as_str()) && glob::matches(pat, modalias) {
                out.insert(m.clone());
            }
        }
        out
    }

    /// The module and everything it depends on, transitively.
    pub fn closure(&self, module: &str) -> BTreeSet<String> {
        let mut seen = BTreeSet::new();
        let mut todo = vec![norm(module)];
        while let Some(m) = todo.pop() {
            if !seen.insert(m.clone()) {
                continue;
            }
            if let Some(d) = self.deps.get(&m) {
                todo.extend(d.iter().cloned());
            }
        }
        seen
    }

    pub fn direct_deps(&self, module: &str) -> &[String] {
        self.deps.get(&norm(module)).map(|v| v.as_slice()).unwrap_or(&[])
    }

    pub fn is_known(&self, module: &str) -> bool {
        let m = norm(module);
        self.deps.contains_key(&m) || self.builtin.contains(&m)
    }

    /// Firmware the modules declare: built-ins from modules.builtin.modinfo,
    /// loadable ones through one `modinfo -F firmware` call.
    pub fn firmware(&self, modules: &BTreeSet<String>) -> BTreeMap<String, Vec<String>> {
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let mut loadable = Vec::new();
        for m in modules {
            if let Some(fw) = self.builtin_firmware.get(m) {
                out.insert(m.clone(), fw.clone());
            }
            if self.deps.contains_key(m) {
                loadable.push(m.clone());
            }
        }
        // per module, so each list can be told apart (modinfo prints them
        // concatenated); a few hundred ms for a typical machine
        for m in loadable {
            let o = Command::new("modinfo").args(["-k", &self.kver, "-F", "firmware", &m]).output();
            if let Ok(o) = o
                && o.status.success()
            {
                let fw: Vec<String> = String::from_utf8_lossy(&o.stdout)
                    .lines()
                    .map(|l| l.trim().to_string())
                    .filter(|l| !l.is_empty())
                    .collect();
                if !fw.is_empty() {
                    out.entry(m).or_default().extend(fw);
                }
            }
        }
        out
    }
}

/// The running kernel's version (what the live disc booted = what it installs).
pub fn running_kver(proc_: &Path) -> String {
    fs::read_to_string(proc_.join("sys/kernel/osrelease")).map(|s| s.trim().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (std::path::PathBuf, Index) {
        let d = crate::tmpdir("vg-kmod");
        let m = d.join("usr/lib/modules/7.0.0-test");
        fs::create_dir_all(&m).unwrap();
        fs::write(m.join("modules.alias"), "# Aliases\nalias pci:v00008086d00002723sv*sd*bc*sc*i* iwlwifi\nalias usb:v8087p0AAAd*dc*dsc*dp*ic*isc*ip*in* btusb\nalias usb:v*p*d*dc*dsc*dp*icE0isc01ip01in* btusb\nalias acpi*:CSC3551:* snd-hda-scodec-cs35l41\n").unwrap();
        fs::write(m.join("modules.dep"), "kernel/drivers/net/wireless/intel/iwlwifi/iwlwifi.ko.zst: kernel/net/wireless/cfg80211.ko.zst\nkernel/net/wireless/cfg80211.ko.zst:\nkernel/drivers/bluetooth/btusb.ko.zst: kernel/drivers/bluetooth/btintel.ko.zst kernel/drivers/bluetooth/btrtl.ko.zst\nkernel/drivers/bluetooth/btintel.ko.zst:\nkernel/drivers/bluetooth/btrtl.ko.zst:\n").unwrap();
        fs::write(m.join("modules.builtin"), "kernel/drivers/base/firmware_loader/fw.ko\nkernel/sound/pci/hda/snd-hda-scodec-cs35l41.ko\n").unwrap();
        fs::write(m.join("modules.builtin.modinfo"), b"snd_hda_scodec_cs35l41.license=GPL\0snd_hda_scodec_cs35l41.firmware=cirrus/cs35l41-dsp1-spk-prot.wmfw\0").unwrap();
        let i = Index::load(&d, "7.0.0-test").unwrap();
        (d, i)
    }

    #[test]
    fn aliases_resolve_to_modules() {
        let (_d, i) = fixture();
        assert_eq!(i.resolve("pci:v00008086d00002723sv00008086sd00000084bc02sc80i00").into_iter().collect::<Vec<_>>(), ["iwlwifi"]);
        assert!(i.resolve("usb:v0BDAp8771d0200dcE0dsc01dp01icE0isc01ip01in00").contains("btusb"));
        assert!(i.resolve("pci:v000010ECd00008168sv00001043sd00008677bc02sc00i00").is_empty());
        assert!(i.resolve("acpi:CSC3551:").contains("snd_hda_scodec_cs35l41"));
    }

    #[test]
    fn closure_and_builtins() {
        let (_d, i) = fixture();
        assert_eq!(i.closure("btusb").into_iter().collect::<Vec<_>>(), ["btintel", "btrtl", "btusb"]);
        assert!(i.is_known("snd-hda-scodec-cs35l41"));
        let fw = i.firmware(&["snd_hda_scodec_cs35l41".to_string()].into_iter().collect());
        assert_eq!(fw["snd_hda_scodec_cs35l41"], ["cirrus/cs35l41-dsp1-spk-prot.wmfw"]);
        assert_eq!(name_of("kernel/x/snd-hda-intel.ko.zst"), "snd_hda_intel");
    }
}
