//! veloguard-install-gui — start the installer (Calamares) from the live session.
//!
//! Calamares runs as root. pkexec sanitises the environment down to DISPLAY/
//! XAUTHORITY, so a pkexec'd Calamares had no WAYLAND_DISPLAY/XDG_RUNTIME_DIR
//! and could only appear through XWayland, if root was let onto it at all. The
//! live account has passwordless sudo (live image only), so hand the session's
//! display variables over explicitly; pkexec stays the fallback.
//!
//! QT_QUICK_BACKEND=software: the installer's QML pages (Desktop page,
//! slideshow) render through Qt Quick, whose GL path SEGFAULTS the whole
//! installer when EGL can't initialise for the root process — seen on QEMU
//! without virgl ("egl: failed to create dri2 screen", then SIGSEGV right after
//! the welcome page). Software rendering is plenty for these pages and works on
//! every GPU and every VM.
//!
//! `--stop-leftovers` is our own call to ourselves, as root (see below).
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::{cmd, files};

const SELF: &str = "/opt/veloguard/bin/veloguard-install-gui";
const UNPACK: &str = "/etc/calamares/modules/unpackfs.conf";
const TITLE: &str = "VeloGuardOS installer";

fn refuse(msg: &str) -> i32 {
    super::redirected(&["notify-send", "-u", "critical", TITLE, msg], false, true);
    eprintln!("{msg}");
    1
}

/// Everything in `dir` whose name begins and ends so, as a shell's glob would list it.
fn matching(dir: &str, start: &str, has: &str) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| Some(e.ok()?.path())).filter(|p| {
        let name = p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        !name.starts_with('.') && name.starts_with(start) && name[start.len()..].contains(has)
    }).collect();
    found.sort();
    found
}

/// The libraries the installer asks for and this disc doesn't have.
fn missing_libraries() -> String {
    let mut argv = vec![OsString::from("ldd"), "/usr/bin/calamares".into()];
    let mut add = |found: Vec<PathBuf>, pattern: &str| {
        if found.is_empty() { argv.push(pattern.into()); } else { argv.extend(found.into_iter().map(PathBuf::into_os_string)); }
    };
    add(matching("/usr/lib", "libcalamares", ".so"), "/usr/lib/libcalamares*.so*");
    let modules: Vec<PathBuf> = matching("/usr/lib/calamares/modules", "", "").iter()
        .flat_map(|d| matching(&d.to_string_lossy(), "", "").into_iter().filter(|p| p.extension().is_some_and(|e| e == "so"))).collect();
    add(modules, "/usr/lib/calamares/modules/*/*.so");
    not_found(&cmd::out(&argv))
}

fn not_found(ldd: &str) -> String {
    let names: BTreeSet<&str> = ldd.lines().filter(|l| l.contains("not found")).filter_map(|l| l.split_whitespace().next()).collect();
    names.into_iter().collect::<Vec<_>>().join(" ")
}

/// unpackfs.conf with its image's line naming `sfs`.
fn pointed_at(conf: &str, sfs: &str) -> String {
    conf.split_inclusive('\n').map(|line| {
        let body = line.strip_suffix('\n').unwrap_or(line);
        let lead = body.len() - body.trim_start_matches(|c: char| c.is_ascii_whitespace()).len();
        match body[lead..].strip_prefix("- source:") {
            Some(rest) if rest.contains("airootfs.sfs") => format!("{}- source: {sfs}{}", &body[..lead], &line[body.len()..]),
            _ => line.to_string(),
        }
    }).collect()
}

fn names(sfs: &str) -> bool { files::read(UNPACK).contains(&format!("source: {sfs}")) }

/// The file is root's: its new text goes through `tee`, with sudo or else pkexec.
fn point(sfs: &str) {
    let Ok(conf) = std::fs::read_to_string(UNPACK) else { return };
    let new = pointed_at(&conf, sfs);
    if new == conf { return; }
    if cmd::feed(&["sudo", "-n", "tee", UNPACK], new.as_bytes()).0 != 0 {
        cmd::feed(&["pkexec", "tee", UNPACK], new.as_bytes());
    }
}

/// A failed installer run can leave helpers alive inside the old target (seen:
/// pacman's gpg-agent after a step timed out). Calamares unmounts lazily, so
/// such a process keeps the target partition busy and the NEXT run dies with
/// "failed to create a partition table". On the live system, any process whose
/// root is not the live root is such a leftover: stop them before starting.
fn stop_leftovers() -> i32 {
    if !cmd::is_root() { return 1; }
    let Ok(live) = std::fs::metadata("/proc/1/root").map(|m| m.dev()) else { return 0 };
    for p in matching("/proc", "", "") {
        let Some(pid) = p.file_name().and_then(|n| n.to_str()?.parse::<i32>().ok()) else { continue };
        if std::fs::metadata(p.join("root")).is_ok_and(|m| m.dev() != live) {
            // SAFETY: kill takes no memory of ours
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
    }
    for m in matching("/tmp", "calamares-root-", "").into_iter().filter(|m| m.is_dir()) {
        super::redirected(&[Path::new("umount"), Path::new("-R"), &m], false, true);
        let _ = std::fs::remove_dir(&m);
    }
    0
}

/// The session's variables, handed to Calamares as root.
fn session() -> Vec<String> {
    let value = |name: &str| format!("{name}={}", cmd::env_or(name, ""));
    let mut vars: Vec<String> = ["WAYLAND_DISPLAY", "XDG_RUNTIME_DIR", "DISPLAY", "XAUTHORITY", "XDG_SESSION_TYPE"].map(value).to_vec();
    vars.push(format!("QT_QPA_PLATFORM={}xcb", if cmd::env("WAYLAND_DISPLAY").is_some() { "wayland;" } else { "" }));
    vars.push("QT_QUICK_BACKEND=software".into());
    vars.push(format!("LANG={}", cmd::env_or("LANG", "C.UTF-8")));
    vars
}

fn sudo_works() -> bool { super::redirected(&["sudo", "-n", "true"], false, true) == 0 }

pub fn main(args: &[String]) -> i32 {
    if args.len() == 1 && args[0] == "--stop-leftovers" { return stop_leftovers(); }
    if !cmd::have("calamares") {
        let msg = "The installer (Calamares) is missing from this image — it was built without iso/pkgs.";
        if super::redirected(&["notify-send", TITLE, msg], false, true) != 0 { eprintln!("{msg}"); }
        return 1;
    }
    // A Calamares built against libraries this disc no longer has (Arch moved
    // kpmcore on, say) can't start: say so, and point at the fast installer.
    let missing = missing_libraries();
    if !missing.is_empty() {
        return refuse(&format!("The advanced installer can't start on this disc: it needs {missing}, which this disc's Arch no longer ships. \
                                Use \"Install VeloGuardOS\" (the fast installer), or a newer disc."));
    }
    // Where the system image is: on the boot medium, or in RAM when archiso copied
    // it there and unmounted the medium (copytoram=auto: USB boot with enough
    // RAM). Calamares' unpackfs has one fixed path and runs AFTER partitioning —
    // a wrong path would wipe the disk and then fail. Fix the path up front, and
    // refuse to start the installer when the image can't be found at all.
    let places = ["/run/archiso/bootmnt/arch/x86_64/airootfs.sfs", "/run/archiso/copytoram/airootfs.sfs"];
    let Some(sfs) = places.into_iter().find(|p| Path::new(p).is_file()) else {
        return refuse("Can't find the system image (airootfs.sfs) on the boot medium or in RAM — not starting the installer. Was the USB stick removed?");
    };
    if !names(sfs) {
        point(sfs);
        if !names(sfs) {
            if let Err(e) = std::fs::metadata(UNPACK) { eprintln!("{UNPACK}: {e}"); }
            eprintln!("could not point the installer at {sfs}");
            return 1;
        }
    }
    if sudo_works() { cmd::run(&["sudo", "-n", SELF, "--stop-leftovers"]); }
    let mut argv: Vec<OsString> = Vec::new();
    if sudo_works() {
        // -u SUDO_*: sudo would otherwise hand SUDO_USER=veloguard (the live
        // account) to every install step, and the target has no such user.
        argv.extend(["sudo", "-n", "/usr/bin/env", "-u", "SUDO_USER", "-u", "SUDO_UID", "-u", "SUDO_GID", "-u", "SUDO_COMMAND"].map(OsString::from));
        argv.extend(session().into_iter().map(OsString::from));
    } else {
        argv.push("pkexec".into());
    }
    argv.push("/usr/bin/calamares".into());
    argv.extend(super::raw(args));
    cmd::exec(&argv)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_image_line_is_rewritten() {
        let conf = "unpack:\n  - source: /run/x/airootfs.sfs\n    sourcefs: squashfs\n  - source: /boot/vmlinuz\n";
        assert_eq!(pointed_at(conf, "/new/airootfs.sfs"), conf.replace("/run/x/", "/new/"));
        assert_eq!(not_found("a:\n\tlibz.so => not found\n\tliba.so => not found\n\tlibz.so => not found\n\tlibc => /lib\n"), "liba.so libz.so");
    }
}
