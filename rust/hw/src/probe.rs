//! What the machine has: the facts veloguard-hwprobe reports (chassis, CPU and
//! GPU vendors, Wi-Fi, Bluetooth, input, sensors…) and every device's modalias.
//! sysfs and procfs only, read-only, no root needed. Roots are parameters so
//! tests (and an installer probing for another root) can point elsewhere.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Roots {
    pub sys: PathBuf,
    pub proc_: PathBuf,
    /// systemd-detect-virt's answer when known ("none" on bare metal); None → ask it
    pub virt: Option<String>,
}

impl Default for Roots {
    fn default() -> Self {
        Roots { sys: "/sys".into(), proc_: "/proc".into(), virt: None }
    }
}

/// One device the kernel knows, with what a driver would match it by.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Device {
    pub bus: String,      // pci, usb, acpi, platform, sdio, hid, …
    pub path: String,     // the sysfs device directory
    pub modalias: String,
    pub vendor: Option<String>, // pci/usb vendor id, lowercase hex without 0x
}

/// The facts, by the names plan.toml rules use. All booleans except `chassis`,
/// `cpu`, `virt`, `wifi_ids`.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub chassis: String, // laptop | desktop | vm | unknown
    pub virt: String,
    pub cpu: String, // intel | amd | arm | other
    pub flags: BTreeMap<String, bool>,
    pub wifi_ids: Vec<String>,
}

impl Facts {
    pub fn get(&self, name: &str) -> bool {
        self.flags.get(name).copied().unwrap_or(false)
    }
}

fn rd(p: &Path) -> String {
    fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .map(|it| it.filter_map(|e| e.ok()).map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

/// Every device under /sys/bus/*/devices with a modalias.
pub fn devices(r: &Roots) -> Vec<Device> {
    let mut out = Vec::new();
    for bus in entries(&r.sys.join("bus")) {
        let bus_name = bus.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        for dev in entries(&bus.join("devices")) {
            let modalias = rd(&dev.join("modalias"));
            if modalias.is_empty() {
                continue;
            }
            let vendor = match bus_name.as_str() {
                "pci" => Some(rd(&dev.join("vendor")).trim_start_matches("0x").to_lowercase()),
                // a USB interface's vendor is its parent device's
                "usb" => {
                    let own = rd(&dev.join("idVendor"));
                    let v = if own.is_empty() { rd(&dev.join("..").join("idVendor")) } else { own };
                    Some(v.to_lowercase())
                }
                _ => None,
            }
            .filter(|v| !v.is_empty());
            out.push(Device {
                bus: bus_name.clone(),
                path: dev.to_string_lossy().to_string(),
                modalias,
                vendor,
            });
        }
    }
    out.sort();
    out.dedup_by(|a, b| a.modalias == b.modalias && a.bus == b.bus && a.path == b.path);
    out
}

/// Broadcom chips with no usable in-kernel driver (see veloguard-hwprobe):
/// BCM4331, BCM43227, BCM43228, BCM4360, BCM4352.
const WL_ONLY: [&str; 5] = ["0x4331", "0x4358", "0x4359", "0x43a0", "0x43b1"];
/// Fingerprint sensor vendors libfprint drives.
const FP_VENDORS: [&str; 8] = ["06cb", "27c6", "138a", "04f3", "10a5", "147e", "08ff", "1c7a"];

fn battery(sys: &Path) -> bool {
    entries(&sys.join("class/power_supply")).iter().any(|b| rd(&b.join("type")) == "Battery" && rd(&b.join("scope")) != "Device")
}

/// laptop | desktop | vm | unknown (SMBIOS types: 8 9 10 11 14 30 31 32 portable).
pub fn chassis(sys: &Path, virt: &str) -> &'static str {
    match rd(&sys.join("class/dmi/id/chassis_type")).as_str() {
        "8" | "9" | "10" | "11" | "14" | "30" | "31" | "32" => "laptop",
        _ if virt != "none" => "vm",
        _ if battery(sys) => "laptop",
        "" => "unknown",
        _ => "desktop",
    }
}

pub fn facts(r: &Roots) -> Facts {
    let sys = &r.sys;
    let mut f = Facts::default();
    let mut set = |k: &str, v: bool| {
        f.flags.insert(k.to_string(), v);
    };

    // --- virtualization + chassis
    let virt = r.virt.clone().unwrap_or_else(detect_virt);
    let chassis = chassis(sys, &virt);
    // virt_kvm, virt_qemu, virt_vmware, virt_microsoft, virt_oracle, … (systemd-detect-virt's names)
    if virt != "none" {
        set(&format!("virt_{}", virt.replace('-', "_")), true);
    }
    set("laptop", chassis == "laptop");
    set("desktop", chassis == "desktop");
    set("vm", chassis == "vm");
    set("battery", battery(sys));

    // --- PCI: GPUs, Wi-Fi
    let (mut gi, mut ga, mut gn, mut gsp, mut wl) = (false, false, false, false, false);
    let mut wifi_ids = Vec::new();
    for d in entries(&sys.join("bus/pci/devices")) {
        let cls = rd(&d.join("class"));
        let ven = rd(&d.join("vendor"));
        let dev = rd(&d.join("device"));
        if cls.starts_with("0x03") {
            match ven.as_str() {
                "0x8086" => gi = true,
                "0x1002" => ga = true,
                "0x10de" => {
                    gn = true;
                    // Turing (0x1e00) and newer have the GSP nvidia-open needs
                    if u32::from_str_radix(dev.trim_start_matches("0x"), 16).unwrap_or(0) >= 0x1e00 {
                        gsp = true;
                    }
                }
                _ => {}
            }
        } else if cls.starts_with("0x0280") {
            wifi_ids.push(format!("{}:{}", ven.trim_start_matches("0x"), dev.trim_start_matches("0x")));
            if ven == "0x14e4" && WL_ONLY.contains(&dev.as_str()) {
                wl = true;
            }
        }
    }
    // USB Wi-Fi (any wireless netdev on USB)
    for n in entries(&sys.join("class/net")) {
        if !(n.join("wireless").exists() || n.join("phy80211").exists()) {
            continue;
        }
        let subsys = fs::canonicalize(n.join("device/subsystem")).unwrap_or_default();
        if subsys.ends_with("usb") {
            let v = rd(&n.join("device/../idVendor"));
            let p = rd(&n.join("device/../idProduct"));
            wifi_ids.push(format!("usb-{v}:{p}"));
        }
    }
    set("gpu_intel", gi);
    set("gpu_amd", ga);
    set("gpu_nvidia", gn);
    set("nvidia_gsp", gsp);
    set("nvidia_legacy", gn && !gsp);
    set("hybrid_gpu", gn && (gi || ga));
    set("wifi", !wifi_ids.is_empty());
    set("wifi_broadcom_wl", wl);

    // --- USB: fingerprint readers, Bluetooth radios
    let (mut fp, mut bt_usb) = (false, false);
    let usb = entries(&sys.join("bus/usb/devices"));
    for u in &usb {
        let v = rd(&u.join("idVendor"));
        if v.is_empty() {
            continue;
        }
        let name = u.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let prefix = format!("{name}:");
        let ifaces: Vec<&PathBuf> = usb
            .iter()
            .filter(|i| i.file_name().map(|s| s.to_string_lossy().starts_with(&prefix)).unwrap_or(false))
            .collect();
        for i in ifaces {
            let (c, sc, pr) = (rd(&i.join("bInterfaceClass")), rd(&i.join("bInterfaceSubClass")), rd(&i.join("bInterfaceProtocol")));
            if FP_VENDORS.contains(&v.as_str()) && c == "ff" {
                fp = true;
            }
            if c == "e0" && sc == "01" && pr == "01" {
                bt_usb = true;
            }
        }
    }
    set("fingerprint", fp);
    set("bluetooth", bt_usb || !entries(&sys.join("class/bluetooth")).is_empty());

    // --- input, sensors, Thunderbolt
    let input = fs::read_to_string(r.proc_.join("bus/input/devices")).unwrap_or_default().to_lowercase();
    let names: Vec<&str> = input.lines().filter(|l| l.starts_with("n: name=")).collect();
    set("touchpad", names.iter().any(|l| l.contains("touchpad") || l.contains("trackpad")));
    set("touchscreen", names.iter().any(|l| l.contains("touchscreen")));
    let iio = entries(&sys.join("bus/iio/devices")).iter().any(|p| {
        p.file_name().map(|s| s.to_string_lossy().starts_with("iio:device")).unwrap_or(false)
    });
    let hid_sensor = entries(&sys.join("bus/hid/devices"))
        .iter()
        .any(|p| rd(&p.join("modalias")).to_lowercase().contains("hid_sensor"));
    set("sensors", iio || hid_sensor);
    set("thunderbolt", !entries(&sys.join("bus/thunderbolt/devices")).is_empty());

    // --- CPU
    let cpuinfo = fs::read_to_string(r.proc_.join("cpuinfo")).unwrap_or_default();
    let cpu = if cpuinfo.contains("GenuineIntel") {
        "intel"
    } else if cpuinfo.contains("AuthenticAMD") {
        "amd"
    } else if cpuinfo.contains("CPU implementer") {
        "arm"
    } else {
        "other"
    };
    set("cpu_intel", cpu == "intel");
    set("cpu_amd", cpu == "amd");
    set("cpu_arm", cpu == "arm");

    f.chassis = chassis.to_string();
    f.virt = virt;
    f.cpu = cpu.to_string();
    f.wifi_ids = wifi_ids;
    f
}

fn detect_virt() -> String {
    // "none" (and exit 1) on bare metal; missing tool → assume bare metal
    std::process::Command::new("systemd-detect-virt")
        .output()
        .ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "none".into())
}
