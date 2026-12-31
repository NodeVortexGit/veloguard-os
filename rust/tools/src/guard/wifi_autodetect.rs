//! veloguard-wifi-autodetect — make Wi-Fi work on ANY hardware, automatically.
//!
//! Finds wifi-class hardware that has no driver bound and fixes what can be
//! fixed: load the module the modalias points at, flag missing firmware, and for
//! Broadcom chips that only the proprietary 'wl' driver supports, install it
//! OFFLINE from /opt/veloguard/drivers (downloaded at ISO build time) — wl is
//! never installed unless such a chip is actually there, because its blacklists
//! would break b43/brcmfmac users.
//!
//!   veloguard-wifi-autodetect            # detect + fix (root; what the boot service runs)
//!   veloguard-wifi-autodetect --report   # read-only: list unclaimed hardware
use std::io::Write;
use std::path::Path;

use crate::{cmd, files, glob, util};

const SYS: &str = "/sys";
const LOG: &str = "/var/log/veloguard-wifi-autodetect.log";
/// Wi-Fi USB vendors: Realtek, Ralink/MediaTek, Atheros, Edimax, TP-Link, ASUS,
/// D-Link, Netgear, Linksys, MediaTek, Microchip/Ralink OEM, Belkin.
const VENDORS: &[&str] = &["0bda", "148f", "0cf3", "7392", "2357", "0b05", "2001", "0846", "13b1", "0e8d", "3574", "050d"];

struct Device { bus: &'static str, addr: String, ids: String, alias: String }

fn log(line: &str) {
    println!("{line}");
    // SAFETY: a C string that lives through the call
    let writable = unsafe { libc::access(c"/var/log".as_ptr(), libc::W_OK) == 0 };
    if writable && let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(LOG) {
        let t = util::now() as u64 % 86400; // UTC, as `date -u +%H:%M:%S`
        let _ = writeln!(f, "{:02}:{:02}:{:02} {line}", t / 3600, t / 60 % 60, t % 60);
    }
}

/// `$(cat FILE)`
fn cat(path: String) -> String { files::read(path).trim_end_matches('\n').to_string() }

/// The names in a folder, sorted, hidden ones left out.
pub(super) fn names(dir: &str) -> Vec<String> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned());
    let mut names: Vec<String> = all.filter(|n| !n.starts_with('.')).collect();
    names.sort();
    names
}

/// Wi-Fi is PCI class 0x0280xx (network controller, not Ethernet).
fn unclaimed_pci(sys: &str) -> Vec<Device> {
    names(&format!("{sys}/bus/pci/devices")).into_iter().filter_map(|addr| {
        let dev = format!("{sys}/bus/pci/devices/{addr}");
        let wifi = cat(format!("{dev}/class")).starts_with("0x0280");
        let ids = || format!("{}:{}", cat(format!("{dev}/vendor")), cat(format!("{dev}/device")));
        (wifi && !Path::new(&format!("{dev}/driver")).exists()).then(|| Device { bus: "pci", ids: ids(), alias: cat(format!("{dev}/modalias")), addr })
    }).collect()
}

/// Wireless-class or vendor-specific interfaces from Wi-Fi vendors.
fn unclaimed_usb(sys: &str) -> Vec<Device> {
    let all = format!("{sys}/bus/usb/devices");
    names(&all).into_iter().filter_map(|addr| {
        let (dev, _) = addr.split_once(':')?;
        let interface = format!("{all}/{addr}");
        if Path::new(&format!("{interface}/driver")).exists() || !matches!(cat(format!("{interface}/bInterfaceClass")).as_str(), "e0" | "ff") { return None; }
        let vid = cat(format!("{all}/{dev}/idVendor"));
        let pid = cat(format!("{all}/{dev}/idProduct"));
        VENDORS.contains(&vid.as_str()).then(|| Device { bus: "usb", ids: format!("{vid}:{pid}"), alias: cat(format!("{interface}/modalias")), addr })
    }).collect()
}

fn bound(d: &Device) -> bool { Path::new(&format!("{SYS}/bus/{}/devices/{}/driver", d.bus, d.addr)).exists() }

/// Arch ships wl as broadcom-wl-dkms only (built for the running kernel from the
/// depot's dkms + linux-headers); the hardware plan adds it and
/// `veloguard-hardware drivers` installs it from the depot, offline.
fn broadcom(ids: &str) {
    if glob::files(Path::new("/opt/veloguard/drivers/broadcom-wl-dkms-*.pkg.tar.zst")).is_empty() {
        log("  no offline wl package in /opt/veloguard/drivers");
    } else if !cmd::ok(&["pacman", "-Qq", "broadcom-wl-dkms"]) {
        log(&format!("Broadcom {ids} needs the proprietary 'wl' — installing offline from the driver depot"));
        if !(cmd::ok(&["veloguard-hardware", "drivers", "--offline"]) && cmd::ok(&["modprobe", "wl"])) {
            log("  wl install failed — see /var/log/veloguard-hardware.log");
        }
    } else {
        cmd::ok(&["modprobe", "wl"]);
    }
}

/// True when it has a driver now.
fn fix(d: &Device) -> bool {
    log(&format!("unclaimed {} device {} ({}) — trying its modalias driver…", d.bus, d.addr, d.ids));
    cmd::ok(&["modprobe", &d.alias]);
    // Broadcom PCI with no in-tree driver → the proprietary wl, offline install
    if d.bus == "pci" && d.ids.starts_with("0x14e4:") && !bound(d) { broadcom(&d.ids); }
    cmd::ok(&["udevadm", "settle"]);
    if bound(d) {
        log(&format!("  → driver bound for {}", d.addr));
        true
    } else {
        log("  → still unclaimed; likely missing firmware — check: dmesg | grep -i firmware");
        log("    (firmware families ship preinstalled: atheros/broadcom/intel/mediatek/qcom/realtek/other)");
        false
    }
}

pub fn main(args: &[String]) -> i32 {
    let list: Vec<Device> = unclaimed_pci(SYS).into_iter().chain(unclaimed_usb(SYS)).collect();
    if args.first().is_some_and(|a| a == "--report") {
        for d in &list { log(&format!("  UNCLAIMED: {} {} {} {}", d.bus, d.addr, d.ids, d.alias)); }
        if list.is_empty() { log("  all wifi-class hardware has a driver bound"); }
        return 0;
    }
    if !cmd::is_root() {
        log("fixing needs root (use --report to just look)");
        return 1;
    }
    if list.is_empty() {
        log("wifi autodetect: nothing unclaimed — OK");
        return 0;
    }
    let fixed = list.iter().filter(|d| fix(d)).count();
    cmd::ok(&["rfkill", "unblock", "all"]);
    if fixed > 0 {
        log("wifi autodetect: new driver(s) bound — NetworkManager will pick the device up");
        cmd::ok(&["notify-send", "VeloGuard", "Wi-Fi adapter detected and enabled"]);
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unbound_wifi_hardware_counts() {
        let d = files::Temp::folder("vg-sys-").unwrap();
        let put = |path: &str, text: &str| {
            let p = d.path().join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        for (dev, class) in [("0000:01:00.0", "0x028000"), ("0000:02:00.0", "0x020000"), ("0000:03:00.0", "0x028000")] {
            put(&format!("bus/pci/devices/{dev}/class"), &format!("{class}\n"));
            put(&format!("bus/pci/devices/{dev}/vendor"), "0x14e4\n");
            put(&format!("bus/pci/devices/{dev}/device"), "0x43a0\n");
            put(&format!("bus/pci/devices/{dev}/modalias"), "pci:x\n");
        }
        put("bus/pci/devices/0000:03:00.0/driver", "");
        put("bus/usb/devices/1-1/idVendor", "0bda\n");
        put("bus/usb/devices/1-1/idProduct", "8812\n");
        put("bus/usb/devices/1-1:1.0/bInterfaceClass", "ff\n");
        put("bus/usb/devices/1-1:1.0/modalias", "usb:y\n");
        put("bus/usb/devices/2-1:1.0/bInterfaceClass", "ff\n");
        let sys = d.path().to_string_lossy().into_owned();
        let show = |l: Vec<Device>| l.iter().map(|d| format!("{} {} {} {}", d.bus, d.addr, d.ids, d.alias)).collect::<Vec<_>>();
        assert_eq!(show(unclaimed_pci(&sys)), ["pci 0000:01:00.0 0x14e4:0x43a0 pci:x"]);
        assert_eq!(show(unclaimed_usb(&sys)), ["usb 1-1:1.0 0bda:8812 usb:y"]);
    }
}
