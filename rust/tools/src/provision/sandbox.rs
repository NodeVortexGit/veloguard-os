//! veloguard-install-sandbox — the sandbox's tiers. The default 'light' one
//! (bubblewrap + RAM overlay) needs only bubblewrap; these are the stronger
//! ones the AI can escalate to for riskier apps.
//!   install-sandbox.sh              # ensure bubblewrap (light tier)
//!   install-sandbox.sh --gvisor     # + gVisor runsc (strong tier)
//!   install-sandbox.sh --firecracker / --all   # + the Firecracker micro-VM (vm tier)
//! Not root, it asks sudo for each step that needs it.
use std::path::Path;
use std::process::Command;

use sha2::{Digest, Sha512};

use super::{Step, check, file, must, say, status, veloguard, warn};
use crate::{cmd, files};

const GCS: &str = "https://storage.googleapis.com/gvisor/releases/release";
const LIST: &str = "https://storage.googleapis.com/gvisor?prefix=releases/release/&delimiter=/";
const S3: &str = "https://s3.amazonaws.com/spec.ccfc.min"; // path-style: the bucket has dots
const VM: &str = "/var/lib/veloguard/microvm";

/// Through sudo unless we're root already.
fn privileged(argv: &[&str]) -> bool { cmd::run(&cmd::as_root(argv)) == 0 }

fn must_privileged(argv: &[&str]) -> Step { must(&cmd::as_root(argv)) }

fn light() -> Step {
    if !cmd::have("bwrap") {
        if cmd::have("dnf") {
            must_privileged(&["dnf", "install", "-y", "bubblewrap"])?;
        } else if cmd::have("apt-get") {
            // (a failed update goes on: the tiers below say what there is)
            if privileged(&["apt-get", "update"]) { must_privileged(&["apt-get", "install", "-y", "bubblewrap"])?; }
        } else if cmd::have("pacman") {
            check(cmd::pacman(|| cmd::run(&cmd::as_root(&["pacman", "-S", "--noconfirm", "--needed", "bubblewrap"]))))?;
        } else {
            warn("install 'bubblewrap' manually");
        }
    }
    if cmd::have("bwrap") { say("light tier ready (bubblewrap)"); }
    Ok(())
}

/// The newest four dated releases in the bucket's listing.
fn releases(listing: &str) -> Vec<&str> {
    let mut dates: Vec<&str> = listing.split("releases/release/").skip(1)
        .filter_map(|s| s.split_once('/').map(|(date, _)| date)).filter(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_digit())).collect();
    dates.sort_unstable_by(|a, b| b.cmp(a));
    dates.dedup();
    dates.truncate(4);
    dates
}

/// Every line of the .sha512 names `name` and is the file's own sum (at least one).
fn sha512_matches(sums: &str, name: &str, content: &[u8]) -> bool {
    let actual: String = Sha512::digest(content).iter().map(|b| format!("{b:02x}")).collect();
    let mut lines = sums.lines().filter(|l| !l.trim().is_empty()).peekable();
    lines.peek().is_some() && lines.all(|l| {
        l.split_once(' ').is_some_and(|(sum, file)| sum.eq_ignore_ascii_case(&actual) && file.strip_prefix([' ', '*']) == Some(name))
    })
}

fn in_folder(dir: &Path, argv: &[&str]) -> bool { status(Command::new(argv[0]).args(&argv[1..]).current_dir(dir)) == 0 }

fn download(dir: &Path, url: &str, limit: &str, to: &str) -> bool { in_folder(dir, &["curl", "-fsSL", "-m", limit, url, "-o", to]) }

/// Is the download what its published sum says? Nothing is unpacked or run before.
fn verified(dir: &Path, file: &str, sum: &str, name: &str) -> bool {
    let (Ok(content), Ok(sums)) = (std::fs::read(dir.join(file)), std::fs::read(dir.join(sum))) else { return false };
    let good = sha512_matches(&String::from_utf8_lossy(&sums), name, &content);
    if !good { eprintln!("{file}: the sha512 doesn't match"); }
    good
}

/// Releases ship as gvisor.tar.bz2 (+ .sha512) holding runsc; older ones as a
/// bare runsc. Either way checked before anything is installed: x/ then holds it.
fn fetch_runsc(dir: &Path, base: &str) -> bool {
    let x = || std::fs::create_dir_all(dir.join("x")).is_ok();
    let tarball = || {
        download(dir, &format!("{base}/gvisor.tar.bz2"), "600", "gvisor.tar.bz2")
            && download(dir, &format!("{base}/gvisor.tar.bz2.sha512"), "60", "gvisor.tar.bz2.sha512")
            && verified(dir, "gvisor.tar.bz2", "gvisor.tar.bz2.sha512", "gvisor.tar.bz2")
            && x()
            && in_folder(dir, &["tar", "-xjf", "gvisor.tar.bz2", "-C", "x"])
            && dir.join("x/runsc").is_file()
    };
    let bare = || {
        download(dir, &format!("{base}/runsc"), "600", "runsc.bin")
            && download(dir, &format!("{base}/runsc.sha512"), "60", "runsc.sha512")
            && verified(dir, "runsc.bin", "runsc.sha512", "runsc")
            && x()
            && std::fs::rename(dir.join("runsc.bin"), dir.join("x/runsc")).is_ok()
    };
    tarball() || bare()
}

/// runsc looks for its helpers in gvisor-bin/ next to itself.
fn install_runsc(x: &Path) -> bool {
    let root = ["install", "-m755", "-o", "root", "-g", "root"];
    let runsc = x.join("runsc").to_string_lossy().into_owned();
    if !privileged(&[&root[..], &[&runsc, "/usr/local/bin/runsc"]].concat()) { return false; }
    let helpers = x.join("gvisor-bin");
    if !helpers.is_dir() { return true; }
    let mut inside: Vec<String> = std::fs::read_dir(&helpers).into_iter().flatten().flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.')).map(|e| e.path().to_string_lossy().into_owned()).collect();
    inside.sort();
    let mut argv = root.to_vec();
    argv.extend(inside.iter().map(String::as_str));
    argv.push("/usr/local/bin/gvisor-bin/");
    privileged(&["install", "-d", "-m755", "/usr/local/bin/gvisor-bin"]) && privileged(&argv)
}

fn gvisor() -> Step {
    say("installing gVisor (runsc) for the 'strong' tier…");
    let arch = cmd::out(&["uname", "-m"]);
    // a private folder: a fixed /tmp path could be swapped by another local
    // user between the checksum and the root-owned install
    let folder = file("/tmp", files::Temp::folder("vg-gvisor-"))?;
    let (_, listing) = cmd::feed(&["curl", "-fsSL", "-m", "30", LIST], b"");
    let dated = releases(&listing).into_iter().map(|d| format!("{GCS}/{d}/{arch}"));
    let got = std::iter::once(format!("{GCS}/latest/{arch}")).chain(dated).any(|base| fetch_runsc(folder.path(), &base));
    if got && install_runsc(&folder.path().join("x")) {
        let version = cmd::out(&["/usr/local/bin/runsc", "--version"]);
        say(&format!("gVisor installed (strong tier): {}", version.lines().next().unwrap_or("")));
    } else {
        warn("gVisor install failed — strong tier will keep degrading to light");
    }
    Ok(())
}

/// "a.b" from `firecracker --version`: the first number with a dot in it.
fn version_of(text: &str) -> (String, u32) {
    let mut words = text.split(|c: char| !c.is_ascii_digit() && c != '.');
    let found = words.find_map(|w| {
        let mut parts = w.split('.');
        let (a, b) = (parts.next()?, parts.next()?);
        (!a.is_empty()).then_some(())?;
        Some((a.to_string(), b.parse().ok()?))
    });
    found.unwrap_or_default()
}

/// `sort -V`: runs of digits compare as numbers.
fn natural(s: &str) -> Vec<(u64, String)> {
    let mut parts = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let text = rest.find(|c: char| c.is_ascii_digit()).unwrap_or(rest.len());
        let digits = rest[text..].find(|c: char| !c.is_ascii_digit()).map_or(rest.len(), |i| text + i);
        parts.push((0, rest[..text].to_string()));
        parts.push((rest[text..digits].parse().unwrap_or(0), String::new()));
        rest = &rest[digits..];
    }
    parts
}

/// The newest key of a listing that is firecracker-ci/vN…/ARCH/START<version>END.
fn newest<'a>(listing: &'a str, arch: &str, start: &str, end: &str) -> Option<&'a str> {
    let dotted = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let ours = |key: &&str| {
        let parts: Vec<&str> = key.split('/').collect();
        matches!(parts[..], ["firecracker-ci", v, a, name] if v.strip_prefix('v').is_some_and(dotted) && a == arch
            && name.strip_prefix(start).and_then(|n| n.strip_suffix(end)).is_some_and(dotted))
    };
    listing.split("<Key>").skip(1).filter_map(|s| s.split_once("</Key>").map(|k| k.0)).filter(ours).max_by_key(|k| natural(k))
}

/// The newest published kernel and rootfs at or below this Firecracker version.
fn images(arch: &str) -> (Option<String>, Option<String>) {
    let (major, minor) = version_of(&cmd::out(&["firecracker", "--version"]));
    let (mut kernel, mut rootfs) = (None, None);
    for m in (0..=minor).rev() {
        let url = format!("{S3}/?prefix=firecracker-ci/v{major}.{m}/{arch}/&list-type=2");
        // (a version with no published images is the normal case, not an error)
        let (_, list) = cmd::feed(&["curl", "-fsSL", "-m", "30", &url], b"");
        kernel = newest(&list, arch, "vmlinux-6.1.", "").map(String::from);
        rootfs = newest(&list, arch, "ubuntu-", ".squashfs").map(String::from);
        if kernel.is_some() && rootfs.is_some() { break; }
    }
    (kernel, rootfs)
}

/// Download both, put /vg-init in and make the ext4 image in `work`; false when a step fails.
fn build(work: &Path, kernel: &str, rootfs: &str, init: &str) -> bool {
    let at = |n: &str| work.join(n).to_string_lossy().into_owned();
    let (vmlinux, squash, root, ext4) = (at("vmlinux"), at("rootfs.squashfs"), at("root"), at("rootfs.ext4"));
    let get = |limit: &str, to: &str, key: &str| cmd::run(&["curl", "-fsSL", "-m", limit, "-o", to, &format!("{S3}/{key}")]) == 0;
    if !(get("900", &vmlinux, kernel) && get("1800", &squash, rootfs)) { return false; }
    let unsquash = cmd::as_root(&["unsquashfs", "-q", "-d", &root, &squash]);
    if super::mute(&unsquash) != 0 || !privileged(&["install", "-m", "755", "-o", "root", "-g", "root", init, &format!("{root}/vg-init")]) {
        return false;
    }
    let (code, used) = cmd::feed(&cmd::as_root(&["du", "-sm", &root]), b"");
    let Some(megabytes) = used.split_whitespace().next().and_then(|n| n.parse::<u64>().ok()).filter(|_| code == 0) else { return false };
    let sized = std::fs::OpenOptions::new().create(true).append(true).open(&ext4).and_then(|f| f.set_len((megabytes + 256) << 20));
    sized.is_ok() && privileged(&["mkfs.ext4", "-q", "-F", "-L", "vg-detonate", "-d", &root, &ext4])
}

fn keep(work: &Path, kernel: &str, rootfs: &str) -> Step {
    let at = |n: &str| work.join(n).to_string_lossy().into_owned();
    must_privileged(&["install", "-d", "-m", "755", VM])?;
    for name in ["vmlinux", "rootfs.ext4"] {
        must_privileged(&["install", "-m", "644", "-o", "root", "-g", "root", &at(name), &format!("{VM}/{name}")])?;
    }
    let source = format!("{VM}/SOURCE");
    let tee = cmd::as_root(&["tee", &source]);
    check(cmd::feed(&tee, format!("{kernel}\n{rootfs}\n").as_bytes()).0)?;
    must_privileged(&["rm", "-rf", &at("root")])?;
    say(&format!("vm tier ready ({}, {})", crate::base(kernel), crate::base(rootfs)));
    Ok(())
}

/// A separate kernel, no network device, a read-only root: `veloguard detonate`
/// runs a suspicious file in it. Guest images: Firecracker's own published CI
/// kernel + Ubuntu rootfs, with VeloGuard's /vg-init added.
fn firecracker() -> Step {
    say("installing Firecracker + the detonation VM for the 'vm' tier…");
    if cmd::have("pacman") {
        cmd::pacman(|| cmd::run(&cmd::as_root(&["pacman", "-S", "--noconfirm", "--needed", "firecracker", "squashfs-tools", "e2fsprogs"])));
    }
    if !cmd::have("firecracker") {
        warn("firecracker isn't installed — the vm tier stays off");
        return Ok(());
    }
    let init = veloguard().join("bin/veloguard-tools"); // as /vg-init it is the guest's init
    let (kernel, rootfs) = images(&cmd::out(&["uname", "-m"]));
    let (Some(kernel), Some(rootfs), Ok(_)) = (kernel, rootfs, std::fs::File::open(&init)) else {
        warn("couldn't find Firecracker's guest images — the vm tier stays off");
        return Ok(());
    };
    let work = file("/tmp", files::Temp::folder("vg-microvm-"))?;
    if build(work.path(), &kernel, &rootfs, &init.to_string_lossy()) {
        keep(work.path(), &kernel, &rootfs)
    } else {
        warn("building the detonation VM failed — the vm tier stays off");
        Ok(())
    }
}

pub fn main(args: &[String]) -> Step {
    let what = args.first().map_or("", String::as_str);
    light()?;
    if what == "--gvisor" || what == "--all" { gvisor()?; }
    if what == "--firecracker" || what == "--all" { firecracker()?; }
    say("tiers available now:");
    println!("  light : {}", if cmd::have("bwrap") { "yes" } else { "no" });
    println!("  strong: {}", if cmd::have("runsc") { "yes" } else { "no  (re-run with --gvisor)" });
    let vm = cmd::have("firecracker") && Path::new(VM).join("rootfs.ext4").is_file();
    println!("  vm    : {}", if vm { "yes" } else { "no  (re-run with --firecracker)" });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_published_sum_passes() {
        let sum: String = Sha512::digest(b"runsc").iter().map(|b| format!("{b:02x}")).collect();
        let ok = |s: String| sha512_matches(&s, "runsc", b"runsc");
        assert!(ok(format!("{sum}  runsc\n")) && ok(format!("{sum} *runsc\n")));
        for bad in [String::new(), "\n".into(), format!("{sum}  other\n"), format!("{}  runsc", "0".repeat(128)), format!("{sum}  runsc\nx  runsc")] {
            assert!(!ok(bad.clone()), "{bad}");
        }
    }

    #[test]
    fn the_newest_releases_and_images() {
        let list = "releases/release/20260101/ releases/release/20261201/ releases/release/latest/ releases/release/20260101/ \
                    releases/release/20250101/ releases/release/20260601/ releases/release/20240101/";
        assert_eq!(releases(list), ["20261201", "20260601", "20260101", "20250101"]);
        let keys = "<Key>firecracker-ci/v1.7/x86_64/vmlinux-6.1.9</Key><Key>firecracker-ci/v1.7/x86_64/vmlinux-6.1.102</Key>\
                    <Key>firecracker-ci/v1.7/x86_64/vmlinux-6.1.200.config</Key><Key>firecracker-ci/v1.7/aarch64/vmlinux-6.1.300</Key>";
        assert_eq!(newest(keys, "x86_64", "vmlinux-6.1.", ""), Some("firecracker-ci/v1.7/x86_64/vmlinux-6.1.102"));
        assert_eq!(version_of("Firecracker v1.10.1\n"), ("1".into(), 10));
        assert_eq!(version_of("no"), (String::new(), 0));
    }
}
