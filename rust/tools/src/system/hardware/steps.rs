//! The device steps, each from Omarchy's install/hardware/ script of its name
//! (MIT). They run as root, one process each, and print into the log.
use std::fs;
use std::io;
use std::path::Path;

use super::pkg;
use super::{dir, quiet_err};
use crate::{cmd, files, util};

/// The probe's fact, as veloguard-hardware exported it.
fn fact(key: &str) -> String { cmd::env_or(&format!("VG_HW_{key}"), "") }

fn yes(key: &str) -> bool { fact(key) == "1" }

/// 0, or what a shell prints when a redirection fails, and 1.
fn done(path: &str, r: io::Result<()>) -> i32 {
    match r {
        Ok(()) => 0,
        Err(e) => {
            let e = e.to_string();
            eprintln!("{path}: {}", e.split(" (os error").next().unwrap_or(&e));
            1
        }
    }
}

fn write(path: &str, text: &str) -> i32 {
    if let Some(folder) = Path::new(path).parent() { let _ = fs::create_dir_all(folder); }
    done(path, fs::write(path, text))
}

/// NetworkManager as the only network manager: archinstall's networkd state competes with it.
pub fn network(_: &[String]) -> i32 {
    let systemctl = |verb: &str, unit: &str| quiet_err(&["systemctl", verb, unit]);
    systemctl("disable", "iwd.service");
    for unit in ["systemd-networkd.service", "systemd-networkd.socket", "systemd-networkd-varlink.socket",
                 "systemd-networkd-varlink-metrics.socket", "systemd-networkd-resolve-hook.socket", "systemd-networkd-wait-online.service"] {
        systemctl("disable", unit);
    }
    systemctl("mask", "systemd-networkd-wait-online.service");
    systemctl("enable", "NetworkManager.service");
    let retired = format!("/etc/systemd/network/veloguard-networkd-retired-{}", util::local_time(util::now(), "%Y%m%d%H%M%S"));
    for name in ["20-ethernet.network", "20-wlan.network", "20-wwan.network"] {
        let file = format!("/etc/systemd/network/{name}");
        if Path::new(&file).is_file() && stock(&files::read(&file)) {
            let moved = dir(&retired, 0o755).and_then(|()| fs::rename(&file, format!("{retired}/{name}")));
            done(&file, moved);
        }
    }
    if quiet_err(&["systemctl", "is-active", "--quiet", "NetworkManager.service"]) == 0 {
        systemctl("stop", "systemd-networkd.service");
    }
    0
}

/// archinstall's own file: DHCP on every interface of a kind.
fn stock(text: &str) -> bool {
    let lines: Vec<&str> = text.split('\n').map(|l| l.trim_matches([' ', '\t', '\r', '\x0b', '\x0c'])).collect();
    lines.contains(&"DHCP=yes") && ["Name=en*", "Name=eth*", "Name=wl*", "Name=ww*"].iter().any(|n| lines.contains(n))
}

/// The `input` group, OPT-IN: it lets every process of the user read all input
/// (a keylogger without root) and inject keystrokes — an agent could press
/// Ctrl+Enter on its own root Approve dialog. The compositor gets devices from
/// logind and game controllers a uaccess ACL, so only tools that read evdev
/// themselves (push-to-talk dictation, key remappers) need it.
pub fn input_group(_: &[String]) -> i32 {
    if cmd::env("VELOGUARD_INPUT_GROUP").as_deref() != Some("1") {
        return 0;
    }
    let exists = |u: &str| cmd::ok(&["getent", "passwd", u]);
    let user = cmd::env("VELOGUARD_HW_USER").filter(|u| exists(u)).or_else(files::first_person).unwrap_or_default();
    if exists(&user) {
        quiet_err(&["usermod", "-aG", "input", &user]);
    }
    0
}

/// The wireless regulatory domain from the timezone's country (else weak Wi-Fi).
pub fn regdom(_: &[String]) -> i32 {
    let file = "/etc/conf.d/wireless-regdom";
    if !Path::new(file).is_file() { done(file, fs::write(file, "")); }
    if !Path::new(file).exists() { eprintln!("grep: {file}: No such file or directory") } // no /etc/conf.d
    if files::read(file).lines().any(|l| l.starts_with("WIRELESS_REGDOM=")) {
        return 0;
    }
    let zone = fs::canonicalize("/etc/localtime").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let zone = zone.strip_prefix("/usr/share/zoneinfo/").unwrap_or(&zone);
    let country = country(zone, &files::read("/usr/share/zoneinfo/zone.tab"));
    if !code(&country) {
        return 0;
    }
    let line = format!("WIRELESS_REGDOM=\"{country}\"\n");
    done(file, fs::OpenOptions::new().append(true).create(true).open(file).and_then(|mut f| io::Write::write_all(&mut f, line.as_bytes())))
}

fn code(s: &str) -> bool { s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase()) }

/// "US/Eastern" says it itself; "Europe/Sofia" is looked up in zone.tab.
fn country(zone: &str, zone_tab: &str) -> String {
    let first = zone.split('/').next().unwrap_or("");
    if code(first) {
        return first.into();
    }
    let found = zone_tab.lines().find(|l| l.split_whitespace().nth(2) == Some(zone));
    found.and_then(|l| l.split_whitespace().next()).unwrap_or("").into()
}

/// F-keys as F-keys on Apple-like keyboards (Lofree Flow…).
pub fn fkeys(_: &[String]) -> i32 {
    let conf = "/etc/modprobe.d/hid_apple.conf";
    if Path::new(conf).is_file() { 0 } else { write(conf, "options hid_apple fnmode=2\n") }
}

/// Synaptics InterTouch (RMI4 over SMBus): only for touchpads the kernel itself
/// says could use it, and in modprobe.d so that it applies from the next boot.
pub fn synaptic(_: &[String]) -> i32 {
    let conf = "/etc/modprobe.d/veloguard-psmouse.conf";
    if Path::new(conf).is_file() || !files::read("/proc/bus/input/devices").to_ascii_lowercase().contains("synaptics") {
        return 0;
    }
    if cmd::out(&["dmesg"]).lines().any(suggests_intertouch) {
        done(conf, fs::write(conf, "# Written by VeloGuardOS: the kernel reported this touchpad supports InterTouch.\noptions psmouse synaptics_intertouch=1\n"));
        println!("Synaptics InterTouch enabled (from next boot)");
    }
    0
}

/// "…might want to try setting psmouse.synaptics_intertouch to 1…"
fn suggests_intertouch(line: &str) -> bool {
    line.match_indices("synaptics_intertouch to 1").any(|(at, _)| {
        let mut before = line[..at].chars();
        before.next_back().is_some() && before.as_str().ends_with("psmouse")
    })
}

/// AutoEnable stays at BlueZ's default on purpose.
pub fn bluetooth(_: &[String]) -> i32 {
    quiet_err(&["systemctl", "enable", "bluetooth.service"]);
    0
}

/// `lspci ARGS`: its output; errors stay on our output, and a missing lspci is named there.
fn lspci(args: &[&str]) -> String {
    let argv = [&["lspci"], args].concat();
    let (rc, out) = cmd::feed(&argv, b"");
    if rc == 127 { eprintln!("lspci: command not found") }
    out
}

/// NVIDIA's driver, matched to the GPU's generation.
pub fn nvidia(_: &[String]) -> i32 {
    if !lspci(&[]).to_ascii_lowercase().contains("nvidia") {
        return 0;
    }
    // headers for every installed kernel: with one, the others booted without a driver
    let headers = pkg::kernel_headers();
    if !headers.is_empty() { pkg::add(&pkg::with_dkms(&headers)); }
    let ids = pkg::nvidia_ids();
    // GSP (Turing, RTX 20, or newer) takes the open driver; Maxwell/Pascal/Volta the legacy branch (AUR)
    let (mut packages, lib32) = if ids.iter().any(|&id| id >= 0x1e00) {
        (vec!["nvidia-open-dkms", "nvidia-utils", "libva-nvidia-driver"], "lib32-nvidia-utils")
    } else if ids.iter().any(|id| (0x1340..0x1e00).contains(id)) {
        (vec!["nvidia-580xx-dkms", "nvidia-580xx-utils"], "lib32-nvidia-580xx-utils")
    } else {
        println!("No matching VeloGuard NVIDIA driver package for this GPU.\nSee: https://wiki.archlinux.org/title/NVIDIA");
        return 0;
    };
    // 32-bit GL is only for Steam and Wine and lives in [multilib]: it never blocks the driver
    if pkg::multilib() { packages.push(lib32) }
    if !pkg::add(&packages) {
        // no nvidia initramfs config for a driver that isn't there: every mkinitcpio would fail
        eprintln!("NVIDIA driver install failed — leaving nouveau/simpledrm in place");
        return 1;
    }
    // early KMS + modeset
    write("/etc/modprobe.d/nvidia.conf", "options nvidia_drm modeset=1\n");
    write("/etc/mkinitcpio.conf.d/nvidia.conf", "MODULES+=(nvidia nvidia_modeset nvidia_uvm nvidia_drm)\n");
    // the session's environment (cursor + GBM), for hyprland.conf and for the Lua
    // config of Hyprland 0.55+ (loaded by init.lua when present)
    let hypr = "/usr/share/veloguard/desktop/hypr";
    done(hypr, dir(hypr, 0o755));
    write(&format!("{hypr}/nvidia.conf"), "# Loaded on NVIDIA hardware (sourced by hyprland.conf when present)\nenv = LIBVA_DRIVER_NAME,nvidia\n\
          env = __GLX_VENDOR_LIBRARY_NAME,nvidia\nenv = NVD_BACKEND,direct\ncursor {\n  no_hardware_cursors = true\n}\n");
    write(&format!("{hypr}/nvidia.lua"), "-- Loaded on NVIDIA hardware (by init.lua when present)\nhl.env(\"LIBVA_DRIVER_NAME\", \"nvidia\")\n\
          hl.env(\"__GLX_VENDOR_LIBRARY_NAME\", \"nvidia\")\nhl.env(\"NVD_BACKEND\", \"direct\")\nhl.config({ cursor = { no_hardware_cursors = true } })\n")
}

/// Vulkan for the GPU that's there (NVIDIA's comes with its driver).
pub fn vulkan(_: &[String]) -> i32 {
    let mut packages = Vec::new();
    for (vendor, package) in [("intel", "vulkan-intel"), ("apple", "vulkan-asahi"), ("amd", "vulkan-radeon")] {
        let here = lspci(&[]).lines().any(|l| {
            let l = l.to_ascii_lowercase();
            ["vga", "display"].iter().any(|kind| l.find(kind).is_some_and(|at| l[at + kind.len()..].contains(vendor)))
        });
        if here { packages.push(package) }
    }
    i32::from(!packages.is_empty() && !pkg::add(&packages))
}

/// VA-API video decode/encode. AMD's comes with mesa, NVIDIA's with its driver.
pub fn video_accel(_: &[String]) -> i32 {
    // a Raspberry Pi, a server, most virtual machines: nothing there for it
    if !["gpu_intel", "gpu_amd", "gpu_nvidia"].into_iter().any(yes) { return 0; }
    let mut packages = vec!["libva-utils"]; // vainfo, to check it works
    // iHD covers Broadwell and newer, i965 the older Intel iGPUs
    if yes("gpu_intel") { packages.extend(["intel-media-driver", "libva-intel-driver"]) }
    i32::from(!pkg::add(&packages))
}

/// Broadcom Wi-Fi that needs the proprietary wl driver (some MacBooks and others).
pub fn bcm43xx(_: &[String]) -> i32 {
    let pci = cmd::out(&["lspci", "-nn"]);
    if !(yes("wifi_broadcom_wl") || pci.contains("14e4:43a0") || pci.contains("14e4:4331")) {
        return 0;
    }
    // the DKMS flavour: the prebuilt broadcom-wl is for the stock `linux` only
    println!("Broadcom chip that needs the proprietary wl driver — installing broadcom-wl-dkms");
    let wl = "broadcom-wl-dkms";
    if cmd::ok(&["pacman", "-Q", wl]) {
        return 0; // the driver step brought it, from the disc
    }
    if pkg::offline() {
        println!("vg-hardware: offline — left for the first online boot: {wl}");
        return 0;
    }
    if !pkg::add(&pkg::with_dkms(&pkg::kernel_headers())) {
        return 1;
    }
    // broadcom-wl conflicts with -dkms: swapped in ONE transaction (--ask 4 accepts
    // the removal), so a failed install can't leave the machine with neither
    cmd::pacman(|| cmd::run(&["pacman", "-S", "--noconfirm", "--needed", "--ask", "4", wl]))
}

/// Power, thermals and sensors, only where the probe says laptop.
pub fn laptop(_: &[String]) -> i32 {
    if fact("chassis") != "laptop" {
        println!("not a laptop ({}) — skipping", cmd::env_or("VG_HW_chassis", "unknown"));
        return 0;
    }
    let intel = fact("cpu") == "intel";
    let mut packages = vec!["power-profiles-daemon"]; // the bar's and desktops' power-profile switch
    for (wanted, package) in [(intel, "thermald"), (yes("sensors"), "iio-sensor-proxy"), (yes("fingerprint"), "fprintd"), (yes("thunderbolt"), "bolt")] {
        if wanted { packages.push(package) }
    }
    // PRIME offload only once the NVIDIA driver really is there: nvidia-prime pulls the
    // CURRENT nvidia-utils, which blacklists nouveau — a pre-Turing laptop was left with neither
    let nvidia = cmd::ok(&["pacman", "-T", "nvidia-utils"]); // -T: provides count (legacy branches)
    let prime = yes("hybrid_gpu") && nvidia;
    if prime { packages.push("nvidia-prime") }
    if !pkg::add(&packages) {
        return 1;
    }
    quiet_err(&["systemctl", "enable", "power-profiles-daemon.service"]);
    if intel { quiet_err(&["systemctl", "enable", "thermald.service"]); }
    // let the idle dGPU drop to D3, or it burns watts of battery doing nothing
    if prime { write("/etc/modprobe.d/nvidia-pm.conf", "options nvidia \"NVreg_DynamicPowerManagement=0x02\"\n") } else { 0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_archinstalls_own_network_files_are_retired() {
        assert!(stock("[Match]\n  Name=wl*\n[Network]\nDHCP=yes \n"));
        assert!(!stock("[Match]\nName=wlan0\n[Network]\nDHCP=yes\n") && !stock("Name=en*\nDHCP=no\n"));
    }

    #[test]
    fn countries_and_the_intertouch_hint() {
        let tab = "# c\nBG\t+4241+02319\tEurope/Sofia\n";
        assert_eq!([country("Europe/Sofia", tab), country("US/Eastern", tab), country("Europe/Nowhere", tab), country("", tab)], ["BG", "US", "", ""]);
        assert!(suggests_intertouch("psmouse serio1: try setting psmouse.synaptics_intertouch to 1") && !suggests_intertouch("synaptics_intertouch to 1"));
    }
}
