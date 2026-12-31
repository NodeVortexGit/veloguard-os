//! What Omarchy's omarchy-pkg-add and omarchy-hw-nvidia-* did (MIT).
use crate::{cmd, files};

/// Install what's missing: the official repos first, then an AUR helper (a few
/// drivers are AUR-only). Each name is resolved on its own: ONE the repos don't
/// carry (lib32-* without [multilib]) used to abort the whole transaction.
pub fn add(packages: &[&str]) -> bool {
    let missing: Vec<&str> = packages.iter().copied().filter(|p| !cmd::ok(&["pacman", "-Q", p])).collect();
    if missing.is_empty() {
        return true;
    }
    // the installer runs offline: what isn't installed yet waits for the first online boot
    if offline() {
        println!("vg-hardware: offline — left for the first online boot: {}", missing.join(" "));
        return true;
    }
    let (repo, aur): (Vec<&str>, Vec<&str>) = missing.into_iter().partition(|p| cmd::ok(&["pacman", "-Si", p]));
    let mut ok = true;
    if !repo.is_empty() {
        ok = cmd::pacman(|| cmd::run(&[&["pacman", "-S", "--noconfirm", "--needed"], &repo[..]].concat())) == 0;
    }
    if !aur.is_empty() {
        // AUR helpers refuse root: they build as the desktop user
        let user = cmd::env_or("VELOGUARD_HW_USER", "veloguard");
        let built = ["yay", "paru"].into_iter().find(|h| cmd::have(h))
            .is_some_and(|helper| cmd::pacman(|| cmd::run(&[&["sudo", "-u", &user, helper, "-S", "--noconfirm", "--needed"], &aur[..]].concat())) == 0);
        if !built {
            eprintln!("vg-hardware: not in the enabled repos (no AUR helper): {}", aur.join(" "));
            ok = false;
        }
    }
    ok
}

/// The installer's run: nothing comes from the network.
pub fn offline() -> bool { cmd::env("VELOGUARD_HW_OFFLINE").as_deref() == Some("1") }

/// Headers for EVERY installed kernel, so DKMS builds for whichever one boots.
/// linux-veloguard's aren't in any repo: they arrive with that kernel.
pub fn kernel_headers() -> Vec<String> {
    ["linux", "linux-lts", "linux-zen", "linux-hardened"].iter().filter(|k| cmd::ok(&["pacman", "-Q", k])).map(|k| format!("{k}-headers")).collect()
}

/// dkms and the headers, when there's a kernel to build for.
pub fn with_dkms(headers: &[String]) -> Vec<&str> { [&["dkms"], &headers.iter().map(String::as_str).collect::<Vec<_>>()[..]].concat() }

/// pacman's [multilib] (32-bit libraries); Arch ships it off.
pub fn multilib() -> bool { files::read("/etc/pacman.conf").lines().any(|l| l.starts_with("[multilib]")) }

/// The device ids of the NVIDIA display controllers, from sysfs (lspci would wake a sleeping GPU).
pub fn nvidia_ids() -> Vec<u32> {
    let pci = cmd::env_or("VELOGUARD_PCI_DEVICES_PATH", "/sys/bus/pci/devices");
    let read = |p: std::path::PathBuf| files::read(p).trim_end_matches('\n').to_string();
    std::fs::read_dir(pci).into_iter().flatten().flatten().filter_map(|d| {
        let d = d.path();
        let ours = read(d.join("vendor")) == "0x10de" && read(d.join("class")).starts_with("0x03");
        ours.then(|| number(&read(d.join("device")))).flatten()
    }).collect()
}

fn number(s: &str) -> Option<u32> { s.strip_prefix("0x").map_or_else(|| s.parse().ok(), |hex| u32::from_str_radix(hex, 16).ok()) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_ids_are_numbers_as_bash_reads_them() {
        assert_eq!(["0x1e00", "7680", "", "x"].map(number), [Some(0x1e00), Some(0x1e00), None, None]);
    }
}
