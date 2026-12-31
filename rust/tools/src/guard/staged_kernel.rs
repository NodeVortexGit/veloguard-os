//! veloguard-apply-staged-kernel — runs ONLY in the offline-update boot
//! (system-update.target, veloguard-offline-update.service): installs the staged
//! VeloGuardOS kernel (+ headers), makes it bootable, then reboots.
//! Per systemd.offline-updates(7) the very FIRST thing is to remove the
//! /system-update trigger, so a failed apply can't loop us back into update mode.
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use serde_json::{Value, json};

use super::sha256;
use crate::{cmd, files, util};

const STAGE: &str = "/var/lib/veloguard/staged-kernel";
const PKGBASE: &str = "linux-veloguard";
const LOG: &str = "/var/log/veloguard-offline-update.log";
const GRUB_DEFAULT: &str = "/etc/default/grub";

/// "file<TAB>sha256" of what the updater staged: `packages`, or the older
/// single `package`. Stops at the first thing that isn't what it should be.
fn entries(pending: &str) -> Vec<(String, String)> {
    let Ok(v) = serde_json::from_str::<Value>(pending) else { return Vec::new() };
    let given = |v: Option<&Value>| v.filter(|v| !matches!(v, Value::Null | Value::Bool(false))).cloned();
    let list = match given(v.get("packages")).filter(|p| *p != json!([])) {
        Some(Value::Array(list)) => list,
        Some(Value::Object(map)) => map.values().cloned().collect(),
        Some(_) => return Vec::new(),
        None => given(v.get("package")).map(|p| vec![json!({ "file": p })]).unwrap_or_default(),
    };
    let field = |e: &Value, k: &str| given(e.get(k)).map_or_else(String::new, |v| v.as_str().map_or_else(|| v.to_string(), str::to_string));
    let all: String = list.iter().take_while(|e| e.is_object() || e.is_null()).map(|e| format!("{}\t{}\n", field(e, "file"), field(e, "sha256"))).collect();
    all.lines().map(|l| l.split_once('\t').map_or_else(|| (l.into(), l.into()), |(f, s)| (f.into(), s.into()))).collect()
}

fn a_package(name: &str) -> bool {
    let plain = |c: char| c.is_ascii_alphanumeric() || "@._+-".contains(c);
    name.strip_suffix(".pkg.tar.zst").is_some_and(|n| !n.is_empty() && n.chars().all(plain))
}

/// The staged files, checked again: the stage sat on disk across a boot.
fn verified(pending: &str) -> Option<Vec<String>> {
    let entries = entries(&files::read(pending));
    if entries.is_empty() {
        println!("no pending kernel update in {pending} — nothing to do");
        return None;
    }
    let mut packages = Vec::new();
    for (file, want) in entries {
        let path = format!("{STAGE}/{file}");
        if !a_package(&file) || !Path::new(&path).is_file() {
            println!("staged package '{file}' missing or malformed — keeping the current kernel");
            return None;
        }
        if want.is_empty() {
            println!("note: {file} staged by an older updater (no recorded hash) — verified at download only");
        } else {
            let got = sha256(&path).unwrap_or_default();
            if got != want {
                println!("sha256 mismatch on {file} (got {}…) — refusing, keeping the current kernel", got.get(..12).unwrap_or(&got));
                let _ = (std::fs::remove_file(&path), std::fs::remove_file(pending));
                return None;
            }
        }
        packages.push(path);
    }
    Some(packages)
}

/// GRUB_TOP_LEVEL set to our kernel: every such line, or a new one at the end.
fn top_level(text: &str) -> String {
    let line = format!("GRUB_TOP_LEVEL=\"/boot/vmlinuz-{PKGBASE}\"");
    if !text.split('\n').any(|l| l.starts_with("GRUB_TOP_LEVEL=")) {
        return format!("{text}\n# VeloGuardOS: boot {PKGBASE} by default; stock kernel under \"Advanced options\"\n{line}\n");
    }
    text.split('\n').map(|l| if l.starts_with("GRUB_TOP_LEVEL=") { line.as_str() } else { l }).collect::<Vec<_>>().join("\n")
}

/// The new settings replace the old in one step, with the same owner and rights.
fn set_top_level() -> std::io::Result<()> {
    let text = std::fs::read(GRUB_DEFAULT)?;
    let was = std::fs::metadata(GRUB_DEFAULT)?;
    let new = files::Temp::file("/etc/default", ".grub.")?;
    std::fs::write(new.path(), top_level(&String::from_utf8_lossy(&text)))?;
    std::os::unix::fs::chown(new.path(), Some(was.uid()), Some(was.gid()))?;
    std::fs::set_permissions(new.path(), std::fs::Permissions::from_mode(was.mode() & 0o7777))?;
    new.keep(GRUB_DEFAULT)
}

/// The installer sets up GRUB: our kernel becomes the top-level entry, but only
/// with both its image and initramfs there. The stock 'linux' kernel stays under
/// "Advanced options" as the fallback if this one ever fails to boot.
fn grub(image: &str, initramfs: &str) {
    if !Path::new("/boot/grub/grub.cfg").is_file() || !cmd::have("grub-mkconfig") { return; }
    if Path::new(image).is_file() && Path::new(initramfs).is_file() && Path::new(GRUB_DEFAULT).is_file()
        && let Err(e) = set_top_level()
    {
        println!("veloguard-apply-staged-kernel: {GRUB_DEFAULT}: {e}");
    }
    let (menu, new) = ("/boot/grub/grub.cfg", "/boot/grub/grub.cfg.veloguard-new");
    if cmd::run(&["grub-mkconfig", "-o", new]) == 0 {
        // /boot is FAT on UEFI machines: the kernel and the menu are on the disk
        // before the old menu goes, and the new one is in its place right after
        let swapped = files::flush("/boot").and_then(|()| std::fs::rename(new, menu)).and_then(|()| files::flush("/boot"));
        if let Err(e) = swapped { println!("veloguard-apply-staged-kernel: {menu}: {e}"); }
        println!("GRUB menu regenerated");
    } else {
        let _ = std::fs::remove_file(new);
        println!("grub-mkconfig FAILED — previous menu kept (new kernel not in it yet)");
    }
}

fn apply() {
    let pending = format!("{STAGE}/pending.json");
    // exactly the files the updater verified at download time (named in
    // pending.json, never "whatever package sorts first", which could be stale)
    let Some(packages) = verified(&pending) else { return };
    // one transaction: kernel + headers together, so DKMS builds its modules for
    // the new kernel in the same step and mkinitcpio's hook builds the initramfs
    let names: Vec<&str> = packages.iter().map(|p| crate::base(p)).collect();
    println!("installing: {}", names.join(" "));
    let pacman: Vec<&str> = ["pacman", "-U", "--noconfirm", "--needed"].into_iter().chain(packages.iter().map(String::as_str)).collect();
    if cmd::run(&pacman) != 0 {
        println!("pacman -U FAILED — keeping the current kernel");
        return;
    }
    let (image, initramfs) = (format!("/boot/vmlinuz-{PKGBASE}"), format!("/boot/initramfs-{PKGBASE}.img"));
    if Path::new(&image).is_file() && !Path::new(&initramfs).is_file() {
        println!("initramfs missing after install — generating it");
        cmd::run(&["mkinitcpio", "-p", PKGBASE]);
    }
    grub(&image, &initramfs);
    for f in packages.iter().chain([&pending]) { let _ = std::fs::remove_file(f); }
    println!("OK — kernel updated");
}

pub fn main(_: &[String]) -> i32 {
    let _ = cmd::log_to(LOG); // without it, the journal alone
    println!("=== VeloGuardOS offline kernel update — {} ===", util::utc_date());
    let _ = std::fs::remove_file("/system-update"); // disarm FIRST (loop safety)
    apply();
    println!("rebooting…");
    cmd::run(&["systemctl", "reboot"]);
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_was_staged() {
        let both = r#"{"packages":[{"file":"a.pkg.tar.zst","sha256":"ab"},{"file":"b"},7,{"file":"c"}],"package":"z"}"#;
        assert_eq!(entries(both), [("a.pkg.tar.zst".into(), "ab".into()), ("b".into(), String::new())]);
        assert_eq!(entries(r#"{"packages":[],"package":"old.pkg.tar.zst"}"#), [("old.pkg.tar.zst".into(), String::new())]);
        assert!(entries("{}").is_empty() && entries("[1]").is_empty() && entries("junk").is_empty() && entries(r#"{"packages":"x"}"#).is_empty());
        assert!(a_package("linux-veloguard-6.9-1-x86_64.pkg.tar.zst") && !a_package(".pkg.tar.zst") && !a_package("../a.pkg.tar.zst") && !a_package("a b.pkg.tar.zst"));
    }

    #[test]
    fn grub_boots_our_kernel() {
        let ours = "GRUB_TOP_LEVEL=\"/boot/vmlinuz-linux-veloguard\"";
        assert_eq!(top_level("A=1\nGRUB_TOP_LEVEL=x\nB=2"), format!("A=1\n{ours}\nB=2"));
        assert!(top_level("A=1\n").starts_with("A=1\n\n# VeloGuardOS") && top_level("A=1\n").ends_with(&format!("{ours}\n")));
    }
}
