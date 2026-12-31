//! veloguard-hwprobe — what decides which drivers and which desktop setup this
//! machine needs. Read-only, no root, sysfs only (no lspci/lsusb): works in the
//! live ISO, the installer's chroot and the installed system alike.
//!
//!   veloguard-hwprobe            KEY=value lines (quoted for a shell)
//!   veloguard-hwprobe --js FILE  a QML/JS module for the Calamares page
//!   veloguard-hwprobe --human    one readable summary line per component
//!
//! The facts are veloguard-hwplan's (rust/hw), from $VELOGUARD_SYSFS or /sys:
//! chassis=laptop|desktop|vm|unknown, virt=<name|none>, cpu=intel|amd|other,
//! wifi=<vendor:device ids>, and 0/1 for the rest (nvidia_gsp: Turing or newer
//! takes nvidia-open; hybrid_gpu: an iGPU beside an NVIDIA GPU, a PRIME laptop).
use std::path::Path;

use veloguard_hw::probe::{self, Roots};

use crate::{cmd, files};

/// The facts in the order they're printed; those without a `flags` entry are words.
const KEYS: [&str; 17] = ["chassis", "virt", "cpu", "battery", "gpu_intel", "gpu_amd", "gpu_nvidia", "nvidia_gsp", "hybrid_gpu",
                          "wifi", "wifi_broadcom_wl", "bluetooth", "touchpad", "touchscreen", "sensors", "fingerprint", "thunderbolt"];

pub fn main(args: &[String]) -> i32 {
    let sys = cmd::env_or("VELOGUARD_SYSFS", "/sys");
    let values = values(Path::new(&sys));
    let v = |key: &str| values[KEYS.iter().position(|k| *k == key).unwrap()].as_str();
    match args.first().map_or("", String::as_str) {
        "--js" => match args.get(1).filter(|f| !f.is_empty()) {
            Some(out) => match write_js(out, &js(&v)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("veloguard-hwprobe: can't write {out}: {e}");
                    1
                }
            },
            None => {
                eprintln!("veloguard-hwprobe: 2: --js needs an output file");
                1
            }
        },
        "--human" => {
            print!("{}", human(&v));
            0
        }
        _ => {
            for (key, value) in KEYS.iter().zip(&values) {
                println!("{key}={}", quote(value));
            }
            0
        }
    }
}

fn values(sys: &Path) -> Vec<String> {
    let f = probe::facts(&Roots { sys: sys.into(), ..Roots::default() });
    // where the plan's probe and this report differ: "arm" is not a CPU we name
    // here, and a HID accelerometer counts as a sensor whatever its driver is
    let cpu = if f.cpu == "arm" { "other" } else { &f.cpu };
    let accel = std::fs::read_dir(sys.join("bus/hid/devices")).into_iter().flatten().flatten()
        .any(|d| files::read(d.path().join("modalias")).to_ascii_lowercase().contains("accel"));
    KEYS.iter().map(|&key| match key {
        "chassis" => f.chassis.clone(),
        "virt" => f.virt.clone(),
        "cpu" => cpu.into(),
        "wifi" => f.wifi_ids.join(" "),
        "sensors" => u8::from(f.get(key) || accel).to_string(),
        _ => u8::from(f.get(key)).to_string(),
    }).collect()
}

fn human<'a>(v: &impl Fn(&str) -> &'a str) -> String {
    let virt = if v("virt") == "none" { String::new() } else { format!(" (virt: {})", v("virt")) };
    let wifi = if v("wifi").is_empty() { "none" } else { v("wifi") };
    format!("machine : {}{virt}  cpu: {}  battery: {}\n", v("chassis"), v("cpu"), v("battery"))
        + &format!("graphics: intel={} amd={} nvidia={} (gsp={}, hybrid={})\n", v("gpu_intel"), v("gpu_amd"), v("gpu_nvidia"), v("nvidia_gsp"), v("hybrid_gpu"))
        + &format!("network : wifi=[{wifi}] broadcom-wl-only={} bluetooth={}\n", v("wifi_broadcom_wl"), v("bluetooth"))
        + &format!("input   : touchpad={} touchscreen={} sensors={} fingerprint={} thunderbolt={}\n",
                   v("touchpad"), v("touchscreen"), v("sensors"), v("fingerprint"), v("thunderbolt"))
}

fn js<'a>(v: &impl Fn(&str) -> &'a str) -> String {
    let yes = |k: &str| v(k) == "1";
    let gpus: Vec<&str> = [("gpu_intel", "Intel"), ("gpu_amd", "AMD"), ("gpu_nvidia", "NVIDIA")].iter().filter(|(k, _)| yes(k)).map(|g| g.1).collect();
    let gpus = if gpus.is_empty() { "none detected".into() } else { gpus.join(" ") };
    format!("// Generated at boot by veloguard-hwprobe — do not edit.\n.pragma library\nvar chassis = \"{}\";\nvar laptop = {};\nvar gpus = \"{gpus}\";\n\
             var nvidia = {};\nvar wifi = {};\nvar bluetooth = {};\nvar touchpad = {};\nvar fingerprint = {};\n",
            v("chassis"), v("chassis") == "laptop", yes("gpu_nvidia"), !v("wifi").is_empty(), yes("bluetooth"), yes("touchpad"), yes("fingerprint"))
}

/// Whole or not at all: the installer's page reads this file.
fn write_js(out: &str, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let path = Path::new(out);
    let near = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let tmp = files::Temp::file(near, &format!("{name}."))?;
    std::fs::write(tmp.path(), text)?;
    std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(0o644))?;
    tmp.keep(path)
}

/// As bash's `printf %q`, for the values a probe can have.
fn quote(s: &str) -> String {
    if s.is_empty() {
        return "''".into();
    }
    s.chars().enumerate().flat_map(|(i, c)| {
        let plain = c.is_alphanumeric() || "%+-./:=@_".contains(c) || (i > 0 && "#~".contains(c));
        (!plain).then_some('\\').into_iter().chain([c])
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_are_quoted_as_bash_does() {
        assert_eq!(["", "none", "8086:2723 14e4:43a0", "a(b)", "~x#"].map(quote), ["''", "none", "8086:2723\\ 14e4:43a0", "a\\(b\\)", "\\~x#"]);
    }
}
