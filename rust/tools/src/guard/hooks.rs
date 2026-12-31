//! The small hooks others call:
//!   veloguard-nm-dispatcher IFACE ACTION  NetworkManager's (dispatcher.d/90-veloguard):
//!                                         auto-protect when a network comes up
//!   veloguard-firstboot                   the setup wizard once; delete its marker
//!                                         (or run `veloguard setup`) to see it again
//!   veloguard-aarch64-kernel [ROOT]       the pacman hook on aarch64 after Arch Linux
//!                                         ARM's kernel changed: the same kernel under
//!                                         the names the boot entries and installers read
use std::fs::OpenOptions;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::guard_home;
use crate::cmd;

/// Wi-Fi and wired (Ethernet, USB adapters, phone tethering): an unknown cable is no safer than an unknown Wi-Fi.
fn came_up(iface: &str, action: &str) -> bool {
    matches!(action, "up" | "vpn-up" | "connectivity-change" | "dhcp4-change" | "dhcp6-change") && ["wl", "en", "eth", "usb"].iter().any(|p| iface.starts_with(p))
}

pub fn nm_dispatcher(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    if came_up(arg(0), arg(1)) { cmd::run(&["/usr/local/bin/veloguard-netwatch"]); }
    0
}

pub fn firstboot(_: &[String]) -> i32 {
    let marker = PathBuf::from(cmd::env_or("VELOGUARD_MARKER", "/var/lib/veloguard/.setup-done"));
    if marker.is_file() { return 0; }
    let rc = cmd::run(&[&guard_home().join("bin/veloguard").to_string_lossy(), "setup"]);
    if rc != 0 { return rc; }
    let done = std::fs::create_dir_all(marker.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new(".")))
        .and_then(|()| std::fs::File::open(&marker).or_else(|_| OpenOptions::new().append(true).create(true).open(&marker)));
    match done {
        Ok(f) => { let _ = f.set_modified(std::time::SystemTime::now()); 0 }
        Err(e) => { eprintln!("veloguard-firstboot: {}: {e}", marker.display()); 1 }
    }
}

/// `cp -f`: a new file gets the source's mode, an existing one keeps its own.
fn copy(from: &str, to: &str) -> std::io::Result<()> {
    let mut source = std::fs::File::open(from)?;
    let open = || OpenOptions::new().write(true).create(true).truncate(true).mode(source.metadata().map_or(0o644, |m| m.mode() & 0o777)).open(to);
    let mut dest = open().or_else(|_| std::fs::remove_file(to).and_then(|()| open()))?;
    std::io::copy(&mut source, &mut dest).map(drop)
}

pub fn aarch64_kernel(args: &[String]) -> i32 {
    let root = args.first().map_or("", String::as_str);
    let image = format!("{root}/boot/Image");
    if !Path::new(&image).is_file() { return 0; }
    let cp = |to: String| copy(&image, &to).map_err(|e| eprintln!("veloguard-aarch64-kernel: {to}: {e}"));
    if cp(format!("{root}/boot/vmlinuz-linux")).is_err() { return 1; }
    let modules = format!("{root}/usr/lib/modules");
    let names = std::fs::read_dir(if modules.starts_with('/') { modules.clone() } else { format!("./{modules}") });
    let mut names: Vec<String> = names.into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| !n.starts_with('.')).collect();
    names.sort();
    for name in names {
        let folder = format!("{modules}/{name}");
        let kernel = format!("{folder}/vmlinuz");
        if Path::new(&format!("{folder}/kernel")).is_dir() {
            if cp(kernel).is_err() { return 1; }
        } else if Path::new(&kernel).is_file() { // a kernel that's gone: pacman left only the copy we made
            if let Err(e) = std::fs::remove_file(&kernel) {
                eprintln!("veloguard-aarch64-kernel: {kernel}: {e}");
                return 1;
            }
            let _ = std::fs::remove_dir(&folder);
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_events_protect() {
        assert!(came_up("wlan0", "up") && came_up("enp3s0", "dhcp6-change") && came_up("usb0", "vpn-up"));
        assert!(!came_up("lo", "up") && !came_up("wg0", "up") && !came_up("wlan0", "down") && !came_up("", ""));
    }
}
