//! Disks: which ones can be installed to (never the disc we booted from, never
//! one in use), and making one ready — GPT, an EFI system partition (or a
//! BIOS boot partition + /boot), the root filesystem, optionally inside LUKS2.

use std::path::Path;

use serde::Serialize;

use crate::sh::{Res, Runner};

#[derive(Debug, Clone, Serialize)]
pub struct Disk {
    pub path: String,
    pub size: u64,
    pub model: String,
    pub transport: String,
    pub removable: bool,
    /// why it can't be used (the boot medium, mounted, read-only, too small)
    pub unusable: Option<String>,
}

pub const MIN_SIZE: u64 = 20 * 1024 * 1024 * 1024;

/// Every whole disk, with why one can't be used.
pub fn list(r: &Runner) -> Res<Vec<Disk>> {
    let out = r.run("lsblk", &["-J", "-b", "-o", "PATH,TYPE,SIZE,MODEL,TRAN,RM,RO,MOUNTPOINTS,PKNAME"])?;
    let v: serde_json::Value = serde_json::from_str(&out).map_err(|e| format!("lsblk: {e}"))?;
    let boot_disk = boot_medium_disk(r);
    let mut disks = Vec::new();
    let devices = v["blockdevices"].as_array().cloned().unwrap_or_default();
    for d in &devices {
        if d["type"] != "disk" {
            continue;
        }
        let path = d["path"].as_str().unwrap_or("").to_string();
        if path.starts_with("/dev/zram") || path.starts_with("/dev/loop") {
            continue;
        }
        let size = d["size"].as_u64().unwrap_or(0);
        let mut unusable = None;
        if Some(&path) == boot_disk.as_ref() {
            unusable = Some("the disc VeloGuardOS is running from".to_string());
        } else if d["ro"].as_bool().unwrap_or(false) {
            unusable = Some("read-only".into());
        } else if size < MIN_SIZE {
            unusable = Some(format!("too small ({} GB; {} needed)", size / 1_000_000_000, MIN_SIZE / 1_000_000_000));
        } else if in_use(d) {
            unusable = Some("in use (something on it is mounted)".into());
        }
        disks.push(Disk {
            path,
            size,
            model: d["model"].as_str().unwrap_or("").trim().to_string(),
            transport: d["tran"].as_str().unwrap_or("").to_string(),
            removable: d["rm"].as_bool().unwrap_or(false),
            unusable,
        });
    }
    Ok(disks)
}

fn in_use(d: &serde_json::Value) -> bool {
    let mounted = |x: &serde_json::Value| {
        x["mountpoints"].as_array().is_some_and(|m| m.iter().any(|p| p.as_str().is_some_and(|s| !s.is_empty())))
    };
    if mounted(d) {
        return true;
    }
    d["children"].as_array().is_some_and(|c| c.iter().any(in_use))
}

/// The whole disk the live system booted from (archiso's boot medium).
pub fn boot_medium_disk(r: &Runner) -> Option<String> {
    let src = r.run("findmnt", &["-n", "-o", "SOURCE", "/run/archiso/bootmnt"]).ok()?;
    let src = src.trim();
    if src.is_empty() {
        return None;
    }
    let pk = r.run("lsblk", &["-no", "PKNAME", src]).ok()?;
    let pk = pk.lines().next().unwrap_or("").trim();
    if pk.is_empty() { Some(src.to_string()) } else { Some(format!("/dev/{pk}")) }
}

pub struct Layout {
    pub uefi: bool,
    /// the ESP (UEFI, mounted at /boot) or the separate /boot (BIOS)
    pub boot: String,
    /// the partition holding the root filesystem (the LUKS container when encrypted)
    pub root_part: String,
    /// where the root filesystem is: root_part, or /dev/mapper/veloguard-root
    pub root_dev: String,
    pub luks: bool,
}

/// GPT, from scratch. UEFI: 1 GiB ESP (mounted at /boot: systemd-boot reads
/// the kernel from it) + root. BIOS: a 1 MiB BIOS boot partition for GRUB, a
/// 1 GiB ext4 /boot (GRUB reads it even when root is encrypted) + root.
pub fn partition(r: &Runner, disk: &str, uefi: bool) -> Res<(String, String)> {
    // nothing of the old layout may survive: signatures first (wipefs), then a
    // fresh label
    r.run("wipefs", &["-a", "-q", disk]).map(|_| ()).or_else(|_| r.run("wipefs", &["-a", disk]).map(|_| ()))?;
    let root_type = match std::env::consts::ARCH {
        "aarch64" => "b921b045-1df0-41c3-af44-4c6f280d3fae",
        _ => "4f68bce3-e8cd-4db1-96e7-fbcaf984b709", // Linux root (x86-64), discoverable
    };
    let script = if uefi {
        format!("label: gpt\nsize=1GiB, type=uefi, name=\"VeloGuard EFI\"\ntype={root_type}, name=\"VeloGuard\"\n")
    } else {
        format!(
            "label: gpt\nsize=1MiB, type=21686148-6449-6e6f-744e-656564454649, name=\"BIOS boot\"\nsize=1GiB, type=linux, name=\"VeloGuard boot\"\ntype={root_type}, name=\"VeloGuard\"\n"
        )
    };
    r.run_stdin("sfdisk", &["--quiet", "--wipe", "always", "--wipe-partitions", "always", disk], script.as_bytes())?;
    let _ = r.run("udevadm", &["settle", "--timeout=10"]);
    let parts = partitions(r, disk)?;
    let want = if uefi { 2 } else { 3 };
    if parts.len() != want {
        return Err(format!("{disk}: expected {want} partitions after partitioning, found {}", parts.len()));
    }
    let n = parts.len();
    Ok((parts[n - 2].clone(), parts[n - 1].clone()))
}

/// The partitions of a disk, in order (/dev/sda1… or /dev/nvme0n1p1…).
pub fn partitions(r: &Runner, disk: &str) -> Res<Vec<String>> {
    let out = r.run("lsblk", &["-nr", "-o", "PATH,TYPE", disk])?;
    Ok(out
        .lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            match (it.next(), it.next()) {
                (Some(p), Some("part")) => Some(p.to_string()),
                _ => None,
            }
        })
        .collect())
}

pub const MAPPER: &str = "veloguard-root";

/// LUKS2 around the root partition, opened as /dev/mapper/veloguard-root.
/// The passphrase goes in on stdin, exactly as typed (no newline: what is
/// typed at boot must match).
pub fn luks(r: &Runner, part: &str, passphrase: &str) -> Res<String> {
    r.run_stdin(
        "cryptsetup",
        &["luksFormat", "--type", "luks2", "--batch-mode", "--pbkdf", "argon2id", "--label", "VeloGuard", "--key-file", "-", part],
        passphrase.as_bytes(),
    )?;
    r.run_stdin("cryptsetup", &["open", "--key-file", "-", part, MAPPER], passphrase.as_bytes())?;
    Ok(format!("/dev/mapper/{MAPPER}"))
}

pub fn mkfs(r: &Runner, fs: &str, dev: &str, boot: &str, uefi: bool) -> Res<()> {
    if uefi {
        r.run("mkfs.fat", &["-F", "32", "-n", "VELOGUARD", boot])?;
    } else {
        r.run("mkfs.ext4", &["-F", "-q", "-L", "vg-boot", boot])?;
    }
    match fs {
        "btrfs" => {
            r.run("mkfs.btrfs", &["-f", "-q", "-L", "VeloGuard", dev])?;
        }
        _ => {
            // lazy init: the inode tables and journal are zeroed in the
            // background after the first mount instead of now
            r.run("mkfs.ext4", &["-F", "-q", "-L", "VeloGuard", "-E", "lazy_itable_init=1,lazy_journal_init=1", dev])?;
        }
    }
    Ok(())
}

/// The btrfs subvolumes the system lives in (@ is /, @home…), for snapshots.
pub const SUBVOLS: [(&str, &str); 4] = [("@", "/"), ("@home", "/home"), ("@log", "/var/log"), ("@pkg", "/var/cache/pacman/pkg")];
pub const BTRFS_OPTS: &str = "noatime,compress=zstd:1";

pub fn mount(r: &Runner, fs: &str, dev: &str, boot: &str, target: &Path, uefi: bool) -> Res<()> {
    let t = target.to_string_lossy().to_string();
    std::fs::create_dir_all(target).map_err(|e| format!("{t}: {e}"))?;
    if fs == "btrfs" {
        r.run("mount", &[dev, &t])?;
        for (sv, _) in SUBVOLS {
            r.run("btrfs", &["subvolume", "create", &format!("{t}/{sv}")])?;
        }
        r.run("umount", &[&t])?;
        for (sv, mp) in SUBVOLS {
            let p = crate::sh::at(target, mp);
            std::fs::create_dir_all(&p).map_err(|e| format!("{}: {e}", p.display()))?;
            r.run("mount", &["-o", &format!("{BTRFS_OPTS},subvol={sv}"), dev, &p.to_string_lossy()])?;
        }
    } else {
        r.run("mount", &[dev, &t])?;
    }
    let b = crate::sh::at(target, "/boot");
    std::fs::create_dir_all(&b).map_err(|e| format!("{}: {e}", b.display()))?;
    let opts = if uefi { "fmask=0077,dmask=0077" } else { "defaults" };
    r.run("mount", &["-o", opts, boot, &b.to_string_lossy()])?;
    Ok(())
}

pub fn uuid(r: &Runner, dev: &str) -> Res<String> {
    let u = r.run("blkid", &["-s", "UUID", "-o", "value", dev])?;
    let u = u.trim().to_string();
    if u.is_empty() { Err(format!("{dev}: no UUID")) } else { Ok(u) }
}
