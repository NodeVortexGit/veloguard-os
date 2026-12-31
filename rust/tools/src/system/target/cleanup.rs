//! veloguard-target cleanup — runs in the freshly installed system, before the
//! initramfs is rebuilt. The install copies the live squashfs 1:1, so everything
//! that makes the live ISO "live" is stripped here.
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use super::{append, why, write};
use crate::{cmd, files};

pub fn main() -> i32 {
    initramfs();
    live_session();
    packages();
    // archiso's login cosmetics
    for f in ["/root/.automated_script.sh", "/root/.zlogin", "/etc/motd"] { rm(f) }
    // releng's live-session policy the copy carried into every install: the lid and
    // suspend keys ignored, logs in RAM only, the hostname on mDNS, sshd with root login
    for f in ["/etc/systemd/logind.conf.d/do-not-suspend.conf", "/etc/systemd/journald.conf.d/volatile-storage.conf",
              "/etc/systemd/resolved.conf.d/archiso.conf", "/etc/ssh/sshd_config.d/10-archiso.conf",
              "/etc/systemd/system/multi-user.target.wants/sshd.service"] {
        rm(f);
    }
    // the live image's root password is EMPTY and nothing sets one, so `su` gave anyone
    // root: lock it (a password the installer did set is left alone)
    if cmd::out(&["getent", "shadow", "root"]).split(':').nth(1).is_none_or(str::is_empty) {
        cmd::feed(&["passwd", "-l", "root"], b"");
    }
    keyring();
    other_systems_in_grub();
    // pacman-key leaves a gpg-agent in the target, which would keep the unmount from working
    cmd::ok(&["gpgconf", "--homedir", "/etc/pacman.d/gnupg", "--kill", "all"]);
    0
}

/// `rm -f`
fn rm(path: impl AsRef<Path>) {
    if let Err(e) = fs::remove_file(&path) && e.kind() != ErrorKind::NotFound {
        eprintln!("rm: cannot remove '{}': {}", path.as_ref().display(), why(&e));
    }
}

/// `rm -rf`
fn rm_all(path: &str) {
    if Path::new(path).symlink_metadata().is_ok_and(|m| m.is_dir()) { let _ = fs::remove_dir_all(path); } else { rm(path) }
}

/// archiso's initramfs machinery gives way to the stock one.
fn initramfs() {
    rm("/etc/mkinitcpio.conf.d/archiso.conf");
    if cmd::out(&["uname", "-m"]) == "aarch64" {
        // Arch Linux ARM's kernel package has a preset of its own, which the disc replaced
        rm("/etc/mkinitcpio.d/linux.preset");
        write("/etc/mkinitcpio.d/linux-aarch64.preset", "# mkinitcpio preset file for the 'linux-aarch64' package (restored by VeloGuardOS installer)\n\
              ALL_kver=\"/boot/Image\"\n\nPRESETS=('default')\n\ndefault_image=\"/boot/initramfs-linux.img\"\n");
    } else {
        write("/etc/mkinitcpio.d/linux.preset", "# mkinitcpio preset file for the 'linux' package (restored by VeloGuardOS installer)\n\
              ALL_kver=\"/boot/vmlinuz-linux\"\n\nPRESETS=('default' 'fallback')\n\ndefault_image=\"/boot/initramfs-linux.img\"\n\n\
              fallback_image=\"/boot/initramfs-linux-fallback.img\"\nfallback_options=\"-S autodetect\"\n");
    }
}

/// Autologin, live-only units, passwordless sudo, the installer's own entries.
fn live_session() {
    // the SDDM drop-in names the live account, which doesn't exist here
    rm_all("/etc/systemd/system/getty@tty1.service.d");
    rm("/etc/sddm.conf.d/10-veloguard-autologin.conf");
    rm("/etc/gdm/custom.conf");
    // the VM disc's GNOME live session (no lock, no blanking); dconf recompiles later
    rm("/etc/dconf/db/local.d/90-veloguard-live");
    let units = ["pacman-init.service", "choose-mirror.service", "veloguard-live-user.service", "reflector.service", "reflector.timer",
                 "etc-pacman.d-gnupg.mount", "livecd-talk.service", "livecd-alsa-unmuter.service", "veloguard-hwprobe.service",
                 // offline it would hold every timer back that wants the right time
                 "systemd-time-wait-sync.service",
                 "cloud-config.service", "cloud-final.service", "cloud-init-local.service", "cloud-init-main.service", "cloud-init-network.service"];
    let system = "/etc/systemd/system";
    let wants: Vec<String> = fs::read_dir(system).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".wants") && !n.starts_with('.')).collect();
    for u in units {
        let _ = fs::remove_file(format!("{system}/{u}"));
        for w in &wants { let _ = fs::remove_file(format!("{system}/{w}/{u}")); }
    }
    cmd::ok(&["systemctl", "disable", "--no-reload", "reflector.service", "reflector.timer"]);
    // live NOPASSWD sudo: the users module writes proper %wheel sudoers
    rm("/etc/sudoers.d/10-wheel-nopasswd");
    for f in ["/usr/share/applications/install-to-disk.desktop", "/usr/share/applications/install-to-disk-advanced.desktop",
              "/etc/polkit-1/rules.d/49-veloguard-live-calamares.rules"] {
        rm(f);
    }
}

/// What's installed, read at once: a pacman call per name costs seconds each on a
/// slow machine, and the fast installer already left all of these out.
fn installed() -> Vec<String> { cmd::out(&["pacman", "-Qq"]).lines().map(String::from).collect() }

fn remove(packages: &[&str]) -> bool { cmd::ok(&[&["pacman", "-Rns", "--noconfirm"], packages].concat()) }

const INSTALLER: [&str; 3] = ["calamares", "ckbcomp", "archinstall"];

/// The installer, then the live rescue kit (releng's: disk imaging, memtest, boot
/// loaders, network storage, dial-up and old VPNs — ~110 MB nobody's desktop uses).
/// Best-effort: what's missing or still needed stays.
fn packages() {
    let there = installed();
    for p in INSTALLER.iter().filter(|p| there.iter().any(|i| i == *p)) { remove(&[p]); }
    for d in ["/etc/calamares", "/usr/lib/calamares", "/usr/share/calamares"] { rm_all(d) }
    let there = installed(); // again: -Rns took their dependencies too
    // the list is shared with the fast installer (which never copies their files)
    let list = live_only(&files::read("/opt/veloguard/provision/live-only.packages"));
    let present: Vec<&str> = list.iter().map(String::as_str).filter(|p| !INSTALLER.contains(p) && there.iter().any(|i| i == p)).collect();
    if present.is_empty() {
        return;
    }
    // marked wanted first, so that dependency clean-up can't take them
    cmd::ok(&["pacman", "-D", "--asexplicit", "bc", "jq"]);
    if !remove(&present) {
        for p in &present { remove(&[p]); }
    }
}

fn live_only(text: &str) -> Vec<String> {
    let names = text.lines().map(|l| l.split('#').next().unwrap_or("").split_whitespace().collect::<String>());
    names.filter(|n| !n.is_empty()).collect()
}

/// Delete what only the live system fills (pacman-init's tmpfs): the target's keyring
/// is EMPTY, and every signed package failed verification. Make this machine its own.
fn keyring() {
    let gnupg = "/etc/pacman.d/gnupg";
    let filled = |f: &str| fs::metadata(format!("{gnupg}/{f}")).is_ok_and(|m| m.len() > 0);
    if cmd::env("VELOGUARD_KEEP_KEYRING").as_deref() == Some("1") && (filled("pubring.gpg") || filled("pubring.kbx")) {
        // the fast installer copied the live session's (made fresh at this boot): saves ~10 s
        println!("pacman keyring kept (copied from the live session)");
        return;
    }
    rm_all(gnupg);
    // (no name: every keyring that's installed — Arch Linux ARM's is another one)
    if cmd::ok(&["pacman-key", "--init"]) && cmd::ok(&["pacman-key", "--populate"]) {
        println!("pacman keyring initialised");
    } else {
        eprintln!("WARNING: pacman keyring setup failed — run: sudo pacman-key --init && sudo pacman-key --populate");
    }
}

/// GRUB ships with other-OS detection off: an existing Windows never appeared in the
/// boot menu and looked wiped. Turn it on; grub-mkconfig runs later.
fn other_systems_in_grub() {
    let file = "/etc/default/grub";
    if !cmd::have("os-prober") || !Path::new(file).is_file() {
        return;
    }
    let text = files::read(file);
    let setting = |l: &str| l.strip_prefix('#').unwrap_or(l).starts_with("GRUB_DISABLE_OS_PROBER=");
    let wanted = "GRUB_DISABLE_OS_PROBER=false";
    if text.lines().any(setting) {
        let new: String = text.split_inclusive('\n')
            .map(|l| if setting(l) { format!("{wanted}{}", if l.ends_with('\n') { "\n" } else { "" }) } else { l.into() }).collect();
        write(file, &new);
    } else {
        append(file, &format!("\n{wanted}\n"));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_live_only_list_loses_its_comments() {
        assert_eq!(super::live_only("# x\n  a-b  # why\n\nc\n"), ["a-b", "c"]);
    }
}
