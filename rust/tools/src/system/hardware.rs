//! veloguard-hardware — VeloGuardOS's hardware layer: detect the GPU, Wi-Fi,
//! touchpad, laptop… and set up the matching drivers. Safe to re-run. Root:
//!
//!   sudo veloguard-hardware          every step (veloguard-hardware.service too)
//!   veloguard-hardware STEP [ARGS]   one of them (STEPS below; drivers [--offline])
//!
//! Each step runs as a process of its own, so one failing (or irrelevant) never
//! stops the rest; what they print goes to the log. Exit 75: the upgrade failed
//! (offline?), so the service isn't marked done and tries again later.
//!
//! Environment: VELOGUARD_HW_LOG, VELOGUARD_HW_USER, VELOGUARD_HW_OFFLINE=1 (the
//! installer: no network), VELOGUARD_HW_SKIP_INITRAMFS=1, VELOGUARD_INPUT_GROUP=1,
//! VELOGUARD_PCI_DEVICES_PATH, VELOGUARD_DRIVER_DEPOT.
//!
//! The steps come from Omarchy's install/hardware/ and its omarchy-pkg-add and
//! omarchy-hw-nvidia-* helpers (MIT); see desktop/omarchy/PROVENANCE.md.
use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use super::{dir, quiet_err};
use crate::{cmd, files, util};

mod drivers;
mod pkg;
mod steps;

type Step = (&'static str, fn(&[String]) -> i32);

/// In this order (network first), after `drivers`.
const STEPS: [Step; 11] = [
    ("network", steps::network), ("input-group", steps::input_group), ("set-wireless-regdom", steps::regdom),
    ("fix-fkeys", steps::fkeys), ("fix-synaptic-touchpad", steps::synaptic), ("bluetooth", steps::bluetooth),
    ("nvidia", steps::nvidia), ("vulkan", steps::vulkan), ("video-accel", steps::video_accel),
    ("fix-bcm43xx", steps::bcm43xx), ("laptop", steps::laptop),
];

pub fn main(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("drivers") => drivers::main(&args[1..]),
        Some(name) if let Some((_, step)) = STEPS.iter().find(|s| s.0 == name) => step(&args[1..]),
        _ => all(),
    }
}

struct Log(String);

impl Log {
    /// `HH:MM:SS line` (UTC) on standard output and in the log.
    fn say(&self, line: &str) {
        let t = util::now() as u64 % 86400;
        let line = format!("{:02}:{:02}:{:02} {line}\n", t / 3600, t / 60 % 60, t % 60);
        print!("{line}");
        if let Err(e) = self.open().and_then(|mut f| f.write_all(line.as_bytes())) {
            eprintln!("tee: {}: {e}", self.0);
        }
    }

    fn open(&self) -> std::io::Result<std::fs::File> { std::fs::OpenOptions::new().create(true).append(true).open(&self.0) }

    /// `command >>LOG 2>&1`: its exit code (1 when there's no log to write to).
    fn run(&self, mut command: Command) -> i32 {
        let (out, err) = match self.open().and_then(|f| Ok((f.try_clone()?, f))) {
            Ok(files) => files,
            Err(e) => {
                eprintln!("{}: {e}", self.0);
                return 1;
            }
        };
        match command.stdout(Stdio::from(out)).stderr(Stdio::from(err)).status() {
            Ok(s) => s.code().unwrap_or(1),
            Err(_) => {
                let program = command.get_program().to_string_lossy();
                if let Ok(mut f) = self.open() { let _ = writeln!(f, "{program}: command not found"); }
                127
            }
        }
    }

    fn program(&self, argv: &[&str]) -> i32 {
        let mut c = Command::new(argv[0]);
        c.args(&argv[1..]);
        self.run(c)
    }

    /// One of our own steps, in its own process.
    fn step(&self, args: &[&str]) -> i32 {
        let mut c = Command::new("/proc/self/exe");
        c.arg0("veloguard-hardware").args(args);
        self.run(c)
    }
}

/// Every step's facts, from veloguard-hwprobe's `key=value` lines: VG_HW_<key>.
fn export_probe(probe: &str) {
    for line in cmd::out(&[probe]).lines() {
        let (key, value) = line.split_once('=').unwrap_or((line, ""));
        if !key.is_empty() {
            export(&format!("VG_HW_{key}"), &unquote(value));
        }
    }
}

fn export(name: &str, value: &str) {
    // SAFETY: this process has one thread
    unsafe { std::env::set_var(name, value) }
}

/// What `printf %q` did to a value.
fn unquote(s: &str) -> String {
    if s == "''" {
        return String::new();
    }
    let mut chars = s.chars();
    std::iter::from_fn(|| chars.next().and_then(|c| if c == '\\' { chars.next() } else { Some(c) })).collect()
}

fn all() -> i32 {
    let log = Log(cmd::env_or("VELOGUARD_HW_LOG", "/var/log/veloguard-hardware.log"));
    // the desktop user: sudo's caller, else the first human account (the installed
    // system's user is named in the installer; "veloguard" is only the live user)
    let user = cmd::env("VELOGUARD_HW_USER").or_else(|| cmd::env("SUDO_USER")).or_else(files::first_person).unwrap_or_else(|| "veloguard".into());
    export("VELOGUARD_HW_USER", &user);
    // one probe for every step: they decide from the same facts
    let probe = util::which("veloguard-hwprobe").map_or("/opt/veloguard/provision/veloguard-hwprobe".into(), |p| p.to_string_lossy().into_owned());
    let probed = util::which(&probe).is_some();
    if probed { export_probe(&probe) }

    if !cmd::is_root() {
        eprintln!("run as root: sudo veloguard-hardware");
        return 1;
    }
    if let Some(folder) = Path::new(&log.0).parent() { let _ = std::fs::create_dir_all(folder); }
    log.say("VeloGuardOS hardware setup starting");
    if probed {
        for line in cmd::feed(&[&probe, "--human"], b"").1.lines() { log.say(&format!("   {}", line.trim())) }
    }
    let before = initramfs_settings(Path::new("/etc"));
    let offline = pkg::offline();
    if !upgrade(&log, offline) {
        return 75;
    }

    // what this machine's hardware plan adds: NVIDIA's driver, broadcom-wl,
    // firmware for hardware plugged in since — from the depot, else the network
    log.say("── drivers");
    if offline {
        if log.step(&["drivers", "--offline"]) != 0 { log.say("   WARN: drivers (offline) incomplete") }
    } else if log.step(&["drivers"]) != 0 {
        log.say("   WARN: drivers exited non-zero (continuing)");
    }
    for (step, _) in STEPS {
        log.say(&format!("── {step}"));
        match log.step(&[step]) {
            0 => log.say(&format!("   ok: {step}")),
            _ => log.say(&format!("   WARN: {step} exited non-zero (continuing)")),
        }
    }
    if initramfs_settings(Path::new("/etc")) != before { initramfs(&log) }
    let _ = files::flush("/boot"); // what the upgrade's own hooks wrote, too
    pending_desktop(&log);
    log.say(&format!("VeloGuardOS hardware setup complete → {}", log.0));
    0
}

/// Drivers come from the network, so offline (no Wi-Fi yet, or its driver is what's
/// missing) means: try again later, don't stamp this run as done.
fn upgrade(log: &Log, offline: bool) -> bool {
    // a lock with no pacman running is left from a killed run (power loss, a timeout
    // mid-transaction) and would block every package operation forever
    if Path::new("/var/lib/pacman/db.lck").exists() && !cmd::ok(&["pgrep", "-x", "pacman"]) {
        let _ = std::fs::remove_file("/var/lib/pacman/db.lck");
        log.say("removed a stale pacman lock");
    }
    if offline {
        log.say("offline run (the installer): no system upgrade, the driver depot only");
        return true;
    }
    // Keyring first (the one sanctioned partial update): the disc's predates every
    // packager who joined since. Then a FULL -Syu, never a bare -Sy: that is a partial
    // upgrade, and DKMS needs headers matching the kernel that's actually installed.
    let keyring = if cfg!(target_arch = "aarch64") { "archlinuxarm-keyring" } else { "archlinux-keyring" };
    cmd::pacman(|| log.program(&["pacman", "-Sy", "--noconfirm", "--needed", keyring]));
    if cmd::pacman(|| log.program(&["pacman", "-Syu", "--noconfirm"])) != 0 {
        log.say("system sync/upgrade failed (offline?) — will retry");
        return false;
    }
    true
}

/// The settings an initramfs is made from: NVIDIA's early KMS, an Apple keyboard's
/// options… Packages bring pacman's hook, which makes one itself.
fn initramfs_settings(etc: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    let mut paths = vec![etc.join("mkinitcpio.conf")];
    for folder in ["mkinitcpio.conf.d", "modprobe.d"] {
        paths.extend(std::fs::read_dir(etc.join(folder)).into_iter().flatten().flatten().map(|e| e.path()));
    }
    paths.sort();
    paths.into_iter().map(|p| { let text = std::fs::read(&p).unwrap_or_default(); (p, text) }).collect()
}

/// A step changed one of them. The installer skips this: its own initramfs step
/// comes right after.
fn initramfs(log: &Log) {
    if cmd::env("VELOGUARD_HW_SKIP_INITRAMFS").as_deref() != Some("1") && cmd::have("mkinitcpio") {
        log.say("── regenerating initramfs (mkinitcpio -P)");
        if log.program(&["mkinitcpio", "-P"]) != 0 { log.say("   WARN: mkinitcpio failed") }
    }
}

/// A desktop picked in the installer that couldn't be downloaded then is finished
/// here, on the first boot with a network (the unit runs until the file is gone).
fn pending_desktop(log: &Log) {
    let pending = "/var/lib/veloguard/desktop-pending";
    let text = files::read(pending);
    // as `read -r de user`: only a whole line counts
    let Some((line, _)) = text.split_once('\n') else { return };
    let line = line.trim();
    let (de, user) = line.split_once([' ', '\t']).unwrap_or((line, ""));
    let user = user.trim();
    log.say(&format!("── finishing the installer's desktop choice: {de} (user {})", if user.is_empty() { "?" } else { user }));
    log.program(&["/opt/veloguard/bin/veloguard-target", "desktop", de, user]);
    if Path::new(pending).exists() {
        log.say("   desktop still pending — retried next boot");
    } else {
        log.say(&format!("   ok: {de} installed (it opens at the next login)"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probe_values_come_back_unquoted() {
        assert_eq!(["''", "none", "8086:2723\\ 14e4:43a0", "a\\\\b"].map(unquote), ["", "none", "8086:2723 14e4:43a0", "a\\b"]);
        assert_eq!(STEPS.len(), 11);
    }

    #[test]
    fn a_new_initramfs_only_for_new_settings() {
        let etc = files::Temp::folder("veloguard-etc-").unwrap();
        let of = |name: &str| etc.path().join(name);
        std::fs::create_dir_all(of("modprobe.d")).unwrap();
        std::fs::write(of("mkinitcpio.conf"), "HOOKS=(base)\n").unwrap();
        let before = initramfs_settings(etc.path());
        std::fs::write(of("mkinitcpio.conf"), "HOOKS=(base)\n").unwrap(); // the same again
        assert!(initramfs_settings(etc.path()) == before);
        std::fs::write(of("modprobe.d/nvidia.conf"), "options nvidia_drm modeset=1\n").unwrap();
        assert!(initramfs_settings(etc.path()) != before);
    }

    #[test]
    fn no_video_packages_without_a_gpu_for_them() {
        assert_eq!(steps::video_accel(&[]), 0); // it would have asked pacman
    }
}
