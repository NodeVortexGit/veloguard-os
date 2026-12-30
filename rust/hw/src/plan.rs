//! The plan: which of the installed driver and firmware packages this machine
//! keeps, which it can drop, and what it should add from the disc's driver
//! cache — from the devices present, the kernel's module index, pacman's local
//! database and the rules in plan.toml.
//!
//! Firmware packages (any installed package with files in usr/lib/firmware)
//! are measured: kept when a driver bound to a present device — or a module
//! that driver depends on — declares a file the package holds. Driver
//! packages (vulkan-*, microcode, nvidia-*, power helpers…) follow plan.toml's
//! rules. Nothing outside those two groups is ever touched, and nothing a kept
//! package depends on is dropped.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::glob;
use crate::kmod::{self, Index};
use crate::pacdb::Db;
use crate::probe::{Device, Facts};

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Rules {
    #[serde(default)]
    pub firmware: FirmwareRules,
    #[serde(default, rename = "bluetooth_helpers")]
    pub bt_helpers: BTreeMap<String, Vec<String>>,
    #[serde(default, rename = "rule")]
    pub rules: Vec<Rule>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct FirmwareRules {
    #[serde(default)]
    pub always: Vec<String>,
    #[serde(default)]
    pub spare: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
pub struct Rule {
    /// installed packages this rule keeps (dropped when no rule naming them holds)
    #[serde(default)]
    pub keep: Vec<String>,
    /// packages to add from the driver cache when the rule holds
    #[serde(default)]
    pub add: Vec<String>,
    /// facts that must all be true
    #[serde(default)]
    pub when: Vec<String>,
    /// facts of which at least one must be true
    #[serde(default)]
    pub any: Vec<String>,
    /// facts of which none may be true
    #[serde(default)]
    pub unless: Vec<String>,
    /// module patterns: at least one bound module must match one
    #[serde(default)]
    pub modules: Vec<String>,
    #[serde(default)]
    pub why: String,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Plan {
    pub kernel: String,
    pub chassis: String,
    pub cpu: String,
    pub virt: String,
    pub facts: BTreeMap<String, bool>,
    /// modalias → the modules bound to it (only devices some module wants)
    pub devices: BTreeMap<String, Vec<String>>,
    pub modules: Vec<String>,
    pub keep: BTreeMap<String, String>,
    pub drop: BTreeMap<String, String>,
    pub add: BTreeMap<String, String>,
    /// installed bytes the drops free
    pub drop_bytes: u64,
}

impl Rule {
    fn holds(&self, facts: &Facts, modules: &BTreeSet<String>) -> bool {
        self.when.iter().all(|f| fact(facts, f))
            && (self.any.is_empty() || self.any.iter().any(|f| fact(facts, f)))
            && !self.unless.iter().any(|f| fact(facts, f))
            && (self.modules.is_empty()
                || self.modules.iter().any(|p| modules.iter().any(|m| glob::matches(&kmod::norm(p), m))))
    }
    fn label(&self) -> String {
        if !self.why.is_empty() {
            return self.why.clone();
        }
        let mut parts: Vec<String> = self.when.clone();
        if !self.any.is_empty() {
            parts.push(format!("one of {}", self.any.join("/")));
        }
        parts.extend(self.unless.iter().map(|u| format!("not {u}")));
        parts.extend(self.modules.iter().map(|m| format!("module {m}")));
        parts.join(" + ")
    }
}

fn fact(facts: &Facts, name: &str) -> bool {
    match name {
        "always" => true,
        _ => facts.get(name),
    }
}

/// The modules bound to each present device: its aliases' modules plus their
/// dependencies. A USB Bluetooth radio pulls btusb, which depends on every
/// vendor's helper; only the helper for the radio's vendor is followed when
/// the vendor is known (bluetooth_helpers), all of them otherwise.
pub fn bound_modules(devs: &[Device], idx: &Index, rules: &Rules) -> (BTreeMap<String, Vec<String>>, BTreeSet<String>) {
    let helpers: BTreeSet<&str> = rules.bt_helpers.keys().map(|s| s.as_str()).collect();
    let mut per_dev = BTreeMap::new();
    let mut all = BTreeSet::new();
    for d in devs {
        let direct = idx.resolve(&d.modalias);
        if direct.is_empty() {
            continue;
        }
        let mut mods = BTreeSet::new();
        for m in &direct {
            mods.extend(idx.closure(m));
        }
        if let Some(v) = &d.vendor {
            let mine: BTreeSet<&str> = rules
                .bt_helpers
                .iter()
                .filter(|(_, vendors)| vendors.iter().any(|x| x.eq_ignore_ascii_case(v)))
                .map(|(h, _)| h.as_str())
                .collect();
            if !mine.is_empty() {
                // a known vendor: its own helper (and what that needs), no other vendor's
                let keep: BTreeSet<String> = mine.iter().flat_map(|h| idx.closure(h)).collect();
                mods.retain(|m| !helpers.contains(m.as_str()) || keep.contains(m));
            }
        }
        all.extend(mods.iter().cloned());
        per_dev.insert(d.modalias.clone(), mods.into_iter().collect());
    }
    (per_dev, all)
}

/// Which firmware packages hold a file one of these names asks for (a name may
/// be a wildcard).
pub fn packages_for_firmware(names: &BTreeSet<String>, fw: &BTreeMap<String, Vec<String>>) -> BTreeMap<String, String> {
    let mut exact: BTreeMap<&str, &str> = BTreeMap::new();
    for (pkg, files) in fw {
        for f in files {
            exact.entry(f.as_str()).or_insert(pkg.as_str());
        }
    }
    let mut out: BTreeMap<String, String> = BTreeMap::new();
    for n in names {
        if !glob::has_wildcard(n) {
            if let Some(p) = exact.get(n.as_str()) {
                out.entry(p.to_string()).or_insert_with(|| n.clone());
            }
            continue;
        }
        let lit = glob::literal_prefix(n);
        for (file, pkg) in exact.range(lit..) {
            if !file.starts_with(lit) {
                break;
            }
            if glob::matches(n, file) {
                out.entry(pkg.to_string()).or_insert_with(|| n.clone());
            }
        }
    }
    out
}

/// plan.toml's rules, parsed (for callers that don't depend on toml themselves).
pub fn parse_rules(text: &str) -> Result<Rules, String> {
    toml::from_str(text).map_err(|e| e.to_string())
}

/// Every firmware package's files, installed or not: "package<TAB>name" lines
/// (written at ISO build time from the full disc, so a machine that dropped a
/// family still knows which package to fetch when hardware needing it shows up).
pub fn read_index(text: &str) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for line in text.lines() {
        if let Some((pkg, name)) = line.split_once('\t')
            && !pkg.starts_with('#')
        {
            out.entry(pkg.to_string()).or_default().push(name.to_string());
        }
    }
    out
}

pub fn write_index(db: &Db) -> String {
    let mut s = String::from("# veloguard-hwplan firmware index: package<TAB>firmware name\n");
    for (pkg, names) in db.firmware_files() {
        for n in names {
            s.push_str(&format!("{pkg}\t{n}\n"));
        }
    }
    s
}

pub fn make(facts: &Facts, devs: &[Device], idx: &Index, db: &Db, rules: &Rules) -> Plan {
    make_with_index(facts, devs, idx, db, rules, &BTreeMap::new())
}

pub fn make_with_index(
    facts: &Facts,
    devs: &[Device],
    idx: &Index,
    db: &Db,
    rules: &Rules,
    index: &BTreeMap<String, Vec<String>>,
) -> Plan {
    let (per_dev, modules) = bound_modules(devs, idx, rules);
    let fw_by_module = idx.firmware(&modules);
    let mut wanted_fw: BTreeSet<String> = BTreeSet::new();
    let mut fw_owner_module: BTreeMap<String, String> = BTreeMap::new();
    for (m, names) in &fw_by_module {
        for n in names {
            wanted_fw.insert(n.clone());
            fw_owner_module.entry(n.clone()).or_insert_with(|| m.clone());
        }
    }
    let fw_files = db.firmware_files();
    let needed_fw_pkgs = packages_for_firmware(&wanted_fw, &fw_files);
    // firmware a present device needs from a package that isn't installed
    // (dropped at install time, or never on the disc): to add
    let not_installed: BTreeMap<String, Vec<String>> =
        index.iter().filter(|(p, _)| !db.has(p)).map(|(p, v)| (p.clone(), v.clone())).collect();
    let missing_fw_pkgs = packages_for_firmware(&wanted_fw, &not_installed);

    let mut keep: BTreeMap<String, String> = BTreeMap::new();
    let mut drop: BTreeMap<String, String> = BTreeMap::new();
    let mut add: BTreeMap<String, String> = BTreeMap::new();

    // driver packages: the rules
    let mut managed: BTreeMap<String, Option<String>> = BTreeMap::new(); // pkg → reason it holds
    for r in &rules.rules {
        let holds = r.holds(facts, &modules);
        for p in &r.keep {
            let e = managed.entry(p.clone()).or_insert(None);
            if holds && e.is_none() {
                *e = Some(r.label());
            }
        }
        if holds {
            for p in &r.add {
                if !db.has(p) {
                    add.entry(p.clone()).or_insert_with(|| r.label());
                }
            }
        }
    }
    for (p, why) in &managed {
        if !db.has(p) {
            continue;
        }
        match why {
            Some(w) => {
                keep.insert(p.clone(), w.clone());
            }
            None => {
                if let Some(f) = needed_fw_pkgs.get(p) {
                    keep.insert(p.clone(), format!("{} needs {f}", fw_owner_module.get(f).cloned().unwrap_or_default()));
                } else {
                    drop.insert(p.clone(), "nothing on this machine needs it".into());
                }
            }
        }
    }

    for (p, f) in &missing_fw_pkgs {
        if !needed_fw_pkgs.values().any(|x| x == f) {
            add.entry(p.clone())
                .or_insert_with(|| format!("{} needs {f}", fw_owner_module.get(f).cloned().unwrap_or_default()));
        }
    }

    // firmware packages: measured
    for p in fw_files.keys() {
        if managed.contains_key(p) {
            continue;
        }
        if rules.firmware.always.contains(p) {
            keep.insert(p.clone(), "always kept".into());
        } else if let Some(f) = needed_fw_pkgs.get(p) {
            keep.insert(p.clone(), format!("{} needs {f}", fw_owner_module.get(f).cloned().unwrap_or_default()));
        } else if rules.firmware.spare.contains(p) {
            keep.insert(p.clone(), "kept spare (a USB Wi-Fi stick plugged in later)".into());
        } else {
            drop.insert(p.clone(), "no device here needs its firmware".into());
        }
    }

    // dependencies: a meta package (no files of its own, all its dependencies
    // driver or firmware packages — linux-firmware) that needs a dropped one
    // goes too; anything else that needs a dropped package keeps it
    let droppable = |n: &str| fw_files.contains_key(n) || managed.contains_key(n);
    loop {
        let mut changed = false;
        for pkg in db.pkgs.values() {
            if drop.contains_key(&pkg.name) {
                continue;
            }
            let gone: Vec<BTreeSet<String>> = pkg
                .depends
                .iter()
                .map(|d| db.satisfiers(d))
                .filter(|sat| !sat.is_empty() && sat.iter().all(|s| drop.contains_key(s)))
                .collect();
            if gone.is_empty() {
                continue;
            }
            let own_files = pkg.files.iter().any(|f| !f.ends_with('/') && !f.starts_with("usr/share/licenses/"));
            let meta = !own_files && pkg.depends.iter().all(|d| db.satisfiers(d).iter().all(|s| droppable(s)));
            if meta {
                drop.insert(pkg.name.clone(), "a meta package of dropped ones".into());
            } else {
                for s in gone.into_iter().flatten() {
                    if drop.remove(&s).is_some() {
                        keep.insert(s.clone(), format!("{} depends on it", pkg.name));
                    }
                }
            }
            changed = true;
            break;
        }
        if !changed {
            break;
        }
    }

    let drop_bytes = drop.keys().filter_map(|p| db.pkgs.get(p)).map(|p| p.size).sum();
    Plan {
        kernel: idx.kver.clone(),
        chassis: facts.chassis.clone(),
        cpu: facts.cpu.clone(),
        virt: facts.virt.clone(),
        facts: facts.flags.clone(),
        devices: per_dev,
        modules: modules.into_iter().collect(),
        keep,
        drop,
        add,
        drop_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    fn pkg(root: &Path, name: &str, size: u64, depends: &[&str], files: &[&str]) {
        let d = root.join(format!("var/lib/pacman/local/{name}-1-1"));
        fs::create_dir_all(&d).unwrap();
        let mut desc = format!("%NAME%\n{name}\n\n%VERSION%\n1-1\n\n%SIZE%\n{size}\n\n");
        if !depends.is_empty() {
            desc.push_str(&format!("%DEPENDS%\n{}\n\n", depends.join("\n")));
        }
        fs::write(d.join("desc"), desc).unwrap();
        let mut f = String::from("%FILES%\n");
        for x in files {
            f.push_str(x);
            f.push('\n');
        }
        fs::write(d.join("files"), f + "\n").unwrap();
    }

    /// An Intel laptop: i915 (built in, declaring i915/ firmware) is the only
    /// driver bound; a qcom device's firmware lives in a package that isn't installed.
    fn machine() -> (std::path::PathBuf, Index, Db, Facts, Vec<Device>) {
        let r = crate::tmpdir("vg-plan");
        let m = r.join("usr/lib/modules/7.0.0-test");
        fs::create_dir_all(&m).unwrap();
        fs::write(
            m.join("modules.alias"),
            "alias pci:v00008086d0000A7A0sv*sd*bc03sc*i* i915\nalias pci:v000017CBd00001103sv*sd*bc*sc*i* ath11k_pci\n",
        )
        .unwrap();
        fs::write(m.join("modules.dep"), "").unwrap();
        fs::write(m.join("modules.builtin"), "kernel/drivers/gpu/drm/i915/i915.ko\nkernel/drivers/net/wireless/ath/ath11k/ath11k_pci.ko\n").unwrap();
        fs::write(
            m.join("modules.builtin.modinfo"),
            b"i915.firmware=i915/adlp_dmc.bin\0i915.license=GPL\0ath11k_pci.firmware=ath11k/WCN6855/hw2.1/*\0",
        )
        .unwrap();
        pkg(&r, "linux-firmware-whence", 10, &[], &["usr/share/licenses/linux-firmware-whence/WHENCE"]);
        pkg(&r, "linux-firmware-intel", 100, &["linux-firmware-whence"], &["usr/lib/firmware/", "usr/lib/firmware/i915/adlp_dmc.bin.zst"]);
        pkg(&r, "linux-firmware-amdgpu", 30, &["linux-firmware-whence"], &["usr/lib/firmware/amdgpu/navi10_sos.bin.zst"]);
        pkg(&r, "linux-firmware-nvidia", 104, &["linux-firmware-whence"], &["usr/lib/firmware/nvidia/ad102/gsp/booter.bin.zst"]);
        pkg(&r, "linux-firmware-realtek", 9, &[], &["usr/lib/firmware/rtl_nic/rtl8168h-2.fw.zst"]);
        pkg(&r, "linux-firmware", 0, &["linux-firmware-intel", "linux-firmware-amdgpu", "linux-firmware-realtek"], &["usr/share/licenses/linux-firmware/LICENSE"]);
        // a program that needs the NVIDIA firmware package for its own reasons
        pkg(&r, "gpu-tool", 5, &["linux-firmware-nvidia>=1"], &["usr/bin/gpu-tool"]);
        pkg(&r, "intel-ucode", 34, &[], &["boot/intel-ucode.img"]);
        pkg(&r, "amd-ucode", 1, &[], &["boot/amd-ucode.img"]);
        pkg(&r, "vulkan-radeon", 15, &[], &["usr/lib/libvulkan_radeon.so"]);
        let idx = Index::load(&r, "7.0.0-test").unwrap();
        let db = Db::load(&r).unwrap();
        let mut f = Facts { chassis: "laptop".into(), cpu: "intel".into(), virt: "none".into(), ..Default::default() };
        for k in ["cpu_intel", "gpu_intel", "laptop"] {
            f.flags.insert(k.into(), true);
        }
        let devs = vec![
            Device { bus: "pci".into(), path: "/x/0000:00:02.0".into(), modalias: "pci:v00008086d0000A7A0sv00001043sd00001E1Fbc03sc00i00".into(), vendor: Some("8086".into()) },
            Device { bus: "pci".into(), path: "/x/0000:02:00.0".into(), modalias: "pci:v000017CBd00001103sv000017CBsd00001103bc02sc80i00".into(), vendor: Some("17cb".into()) },
        ];
        (r, idx, db, f, devs)
    }

    fn rules() -> Rules {
        toml::from_str(
            r#"
            [firmware]
            always = ["linux-firmware-whence"]
            spare = ["linux-firmware-realtek"]
            [[rule]]
            keep = ["intel-ucode"]
            when = ["cpu_intel"]
            [[rule]]
            keep = ["amd-ucode"]
            when = ["cpu_amd"]
            [[rule]]
            keep = ["vulkan-radeon"]
            when = ["gpu_amd"]
            [[rule]]
            keep = ["nvidia-utils"]
            add = ["nvidia-utils"]
            when = ["nvidia_gsp"]
            "#,
        )
        .unwrap()
    }

    #[test]
    fn keeps_what_this_machine_needs_and_drops_the_rest() {
        let (r, idx, db, f, devs) = machine();
        let index = read_index("# x\nlinux-firmware-atheros\tath11k/WCN6855/hw2.1/amss.bin\nlinux-firmware-intel\ti915/adlp_dmc.bin\n");
        let p = make_with_index(&f, &devs, &idx, &db, &rules(), &index);
        assert!(p.keep["linux-firmware-intel"].contains("i915"), "{:?}", p.keep);
        assert!(p.keep.contains_key("intel-ucode"));
        assert!(p.keep["linux-firmware-realtek"].contains("spare"));
        // amdgpu firmware, AMD microcode and AMD's Vulkan driver go
        for gone in ["linux-firmware-amdgpu", "amd-ucode", "vulkan-radeon"] {
            assert!(p.drop.contains_key(gone), "{gone} not dropped: {:?}", p.drop);
        }
        // the meta package goes with its dropped dependencies
        assert_eq!(p.drop["linux-firmware"], "a meta package of dropped ones");
        // a program that depends on the NVIDIA firmware keeps it
        assert_eq!(p.keep["linux-firmware-nvidia"], "gpu-tool depends on it");
        // the qcom Wi-Fi's firmware isn't installed: the index names the package to add
        assert!(p.add["linux-firmware-atheros"].contains("ath11k_pci"), "{:?}", p.add);
        // whence holds no firmware: not touched at all
        assert!(!p.drop.contains_key("linux-firmware-whence") && !p.keep.contains_key("linux-firmware-whence"));
        // no NVIDIA GPU: nothing NVIDIA to add
        assert!(!p.add.contains_key("nvidia-utils"));
        assert_eq!(p.drop_bytes, 30 + 1 + 15);
        let _ = fs::remove_dir_all(r);
    }

    #[test]
    fn a_rule_holding_adds_from_the_cache() {
        let (r, idx, db, mut f, devs) = machine();
        f.flags.insert("nvidia_gsp".into(), true);
        let p = make(&f, &devs, &idx, &db, &rules());
        assert!(p.add.contains_key("nvidia-utils"));
        let _ = fs::remove_dir_all(r);
    }

    #[test]
    fn wildcard_firmware_names_match_files() {
        let names: BTreeSet<String> = ["brcm/brcmfmac*-sdio.*.bin".to_string()].into_iter().collect();
        let fw: BTreeMap<String, Vec<String>> = [
            ("linux-firmware-broadcom".to_string(), vec!["brcm/brcmfmac43455-sdio.raspberrypi,4-model-b.bin".to_string()]),
            ("linux-firmware-other".to_string(), vec!["brcm/other.bin".to_string()]),
        ]
        .into_iter()
        .collect();
        let got = packages_for_firmware(&names, &fw);
        assert_eq!(got.keys().collect::<Vec<_>>(), ["linux-firmware-broadcom"]);
    }

    #[test]
    fn the_shipped_rules_parse() {
        let t = include_str!("../../../desktop/hardware/plan.toml");
        let r: Rules = toml::from_str(t).unwrap();
        assert!(r.rules.len() >= 10);
        assert!(r.firmware.always.contains(&"wireless-regdb".to_string()));
        assert_eq!(r.bt_helpers["btintel"], ["8087"]);
    }
}
