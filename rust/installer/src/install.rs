//! The installation, step by step — offline from start to end: nothing is
//! downloaded and nothing waits for a network. What needs one (a desktop not
//! on the disc, the AI agents, the default Flatpaks, the sandbox images,
//! drivers the depot doesn't carry) is queued for the first online boot.
//!
//! Where the time goes, and why it stays under a minute on an SSD: the copy
//! (unsquashfs, every core) of the live system minus what this machine doesn't
//! need (the hardware plan's drops and the live-only rescue tools are never
//! copied, then struck off pacman's database); the initramfs (one image,
//! zstd on every core). The rest is seconds.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Instant;

use crate::config::Config;
use crate::disk;
use crate::sh::{Res, Runner, at, write};

pub const TARGET: &str = "/mnt/veloguard-install";
const PROVISION: &str = "/opt/veloguard/provision";
/// The steps both installers share (rust/tools: veloguard-target STEP).
const STEPS: &str = "/opt/veloguard/bin/veloguard-target";
const DEPOT: &str = "/opt/veloguard/drivers";

/// What the live system is: where its squashfs is, the kernel it runs, UEFI or BIOS.
#[derive(Debug, Clone)]
pub struct Live {
    pub squashfs: PathBuf,
    pub kver: String,
    pub uefi: bool,
    pub cpus: usize,
}

impl Live {
    pub fn detect() -> Res<Live> {
        let candidates = [
            "/run/archiso/copytoram/airootfs.sfs",
            "/run/archiso/bootmnt/arch/x86_64/airootfs.sfs",
            "/run/archiso/bootmnt/arch/aarch64/airootfs.sfs",
        ];
        let squashfs = std::env::var("VELOGUARD_INSTALL_SQUASHFS")
            .ok()
            .map(PathBuf::from)
            .or_else(|| candidates.iter().map(PathBuf::from).find(|p| p.exists()))
            .ok_or("no live system image (airootfs.sfs) — run the installer from the VeloGuardOS disc")?;
        let kver = std::fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_string()).unwrap_or_default();
        if !Path::new(&format!("/usr/lib/modules/{kver}/vmlinuz")).exists() {
            return Err(format!("the running kernel {kver} isn't the disc's (no /usr/lib/modules/{kver}/vmlinuz)"));
        }
        Ok(Live {
            squashfs,
            kver,
            uefi: Path::new("/sys/firmware/efi").exists(),
            cpus: std::thread::available_parallelism().map(|n| n.get()).unwrap_or(2),
        })
    }
}

/// Packages the new system doesn't get: what the hardware plan drops, the
/// live-only rescue tools, and whatever only they needed.
/// Files the live session writes about itself, left out of the copy.
const LIVE_STATE: &[&str] = &[
    "var/lib/veloguard/localpkg-broken",
    "var/lib/veloguard/hardware-plan.json",
    "var/log/veloguard-installer.log",
    "var/log/veloguard-hardware.log",
];

pub fn removal_set(r: &Runner) -> Res<(Vec<String>, Vec<String>)> {
    let mut want: BTreeSet<String> = BTreeSet::new();
    let mut notes = Vec::new();
    // the hardware plan, measured on this machine with the disc's own rules
    let rules_path = "/usr/share/veloguard/hardware/plan.toml";
    match std::fs::read_to_string(rules_path).map_err(|e| e.to_string()).and_then(|t| toml_rules(&t)) {
        Ok(rules) => {
            let roots = veloguard_hw::probe::Roots::default();
            let kver = veloguard_hw::kmod::running_kver(&roots.proc_);
            let idx = veloguard_hw::kmod::Index::load(Path::new("/"), &kver).map_err(|e| format!("module index: {e}"))?;
            let db = veloguard_hw::pacdb::Db::load(Path::new("/")).map_err(|e| format!("pacman database: {e}"))?;
            let facts = veloguard_hw::probe::facts(&roots);
            let devs = veloguard_hw::probe::devices(&roots);
            let plan = veloguard_hw::plan::make(&facts, &devs, &idx, &db, &rules);
            notes.push(format!("hardware plan: {} packages not needed here ({} MiB)", plan.drop.len(), plan.drop_bytes >> 20));
            want.extend(plan.drop.keys().cloned());
            let _ = std::fs::create_dir_all("/run/veloguard-install");
            let _ = std::fs::write("/run/veloguard-install/hardware-plan.json", serde_json::to_string_pretty(&plan).unwrap_or_default());
        }
        Err(e) => notes.push(format!("no hardware plan ({e}) — every driver is kept")),
    }
    // the live-only list (shared with veloguard-target cleanup)
    if let Ok(t) = std::fs::read_to_string(format!("{PROVISION}/live-only.packages")) {
        want.extend(t.lines().map(|l| l.split('#').next().unwrap_or("").trim().to_string()).filter(|l| !l.is_empty()));
    }
    // only what's installed; pacman resolves what only they needed (-s)
    let installed: BTreeSet<String> = r.run("pacman", &["-Qq"])?.lines().map(|s| s.to_string()).collect();
    let mut list: Vec<String> = want.into_iter().filter(|p| installed.contains(p)).collect();
    let mut args = vec!["-Rsp", "--print-format", "%n"];
    args.extend(list.iter().map(|s| s.as_str()));
    match r.run("pacman", &args) {
        Ok(out) => {
            let more: Vec<String> = out.lines().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            if !more.is_empty() {
                list = more;
            }
        }
        Err(e) => notes.push(format!("pacman couldn't resolve their dependencies ({e}) — removing just those")),
    }
    list.sort();
    list.dedup();
    Ok((list, notes))
}

fn toml_rules(t: &str) -> Result<veloguard_hw::plan::Rules, String> {
    // the hw crate owns the format; parse through it
    veloguard_hw::plan::parse_rules(t)
}

/// The files of those packages (not their directories — shared ones stay),
/// relative to the root, for unsquashfs -exclude-file.
pub fn excluded_files(r: &Runner, pkgs: &[String]) -> Res<Vec<String>> {
    if pkgs.is_empty() {
        return Ok(vec![]);
    }
    let mut args = vec!["-Qlq"];
    args.extend(pkgs.iter().map(|s| s.as_str()));
    let out = r.run("pacman", &args)?;
    Ok(out
        .lines()
        .filter(|l| !l.ends_with('/'))
        .map(|l| l.trim_start_matches('/').to_string())
        .collect())
}

pub struct Summary {
    pub steps: Vec<(String, f64)>,
    pub total: f64,
}

struct Steps<'a> {
    r: &'a Runner,
    done: Vec<(String, f64)>,
}

impl Steps<'_> {
    fn run<T>(&mut self, id: &str, title: &str, f: impl FnOnce() -> Res<T>) -> Res<T> {
        self.r.event("step", serde_json::json!({ "id": id, "title": title, "state": "start" }));
        let t = Instant::now();
        match f() {
            Ok(v) => {
                let secs = t.elapsed().as_secs_f64();
                self.r.event("step", serde_json::json!({ "id": id, "title": title, "state": "done", "secs": (secs * 100.0).round() / 100.0 }));
                self.done.push((id.to_string(), secs));
                Ok(v)
            }
            Err(e) => {
                self.r.event("step", serde_json::json!({ "id": id, "title": title, "state": "failed", "error": e }));
                Err(format!("{title}: {e}"))
            }
        }
    }
}

pub fn install(cfg: &Config, r: &Runner) -> Res<Summary> {
    cfg.validate()?;
    if unsafe { libc_geteuid() } != 0 {
        return Err("run as root".into());
    }
    let mut s = Steps { r, done: vec![] };
    let live = s.run("preflight", "Checking the disc and the disk", || preflight(cfg, r))?;
    let target = PathBuf::from(TARGET);
    let result = run_all(cfg, r, &live, &target, &mut s);
    if result.is_err() {
        // leave nothing mounted or open, whatever step failed
        teardown(r, &target, cfg.encrypt_passphrase.is_some());
    }
    result?;
    let total = r.start.elapsed().as_secs_f64();
    r.event("done", serde_json::json!({ "secs": (total * 10.0).round() / 10.0 }));
    Ok(Summary { steps: s.done, total })
}

fn preflight(cfg: &Config, r: &Runner) -> Res<Live> {
    let live = Live::detect()?;
    let disks = disk::list(r)?;
    let d = disks.iter().find(|d| d.path == cfg.disk).ok_or(format!("{}: no such disk", cfg.disk))?;
    if let Some(why) = &d.unusable {
        return Err(format!("{}: {why}", cfg.disk));
    }
    if !live.uefi {
        r.note("this machine booted in BIOS mode: GRUB, with a small /boot partition");
    }
    r.note(&format!("{} on {} ({} GB, {}), {}", cfg.hostname, cfg.disk, d.size / 1_000_000_000,
        if d.model.is_empty() { "disk" } else { &d.model }, if live.uefi { "UEFI" } else { "BIOS" }));
    Ok(live)
}

fn run_all(cfg: &Config, r: &Runner, live: &Live, target: &Path, s: &mut Steps) -> Res<()> {
    let t = target.to_string_lossy().to_string();
    // nothing of an earlier, interrupted attempt may be in the way
    teardown(r, target, true);

    let (boot, root_part) = s.run("partition", "Partitioning", || disk::partition(r, &cfg.disk, live.uefi))?;
    let root_dev = match &cfg.encrypt_passphrase {
        Some(p) => s.run("encrypt", "Encrypting the disk (LUKS2)", || disk::luks(r, &root_part, p))?,
        None => root_part.clone(),
    };
    let layout = disk::Layout { uefi: live.uefi, boot, root_part, root_dev, luks: cfg.encrypt_passphrase.is_some() };
    s.run("format", "Creating the filesystems", || disk::mkfs(r, &cfg.filesystem, &layout.root_dev, &layout.boot, live.uefi))?;
    s.run("mount", "Mounting", || disk::mount(r, &cfg.filesystem, &layout.root_dev, &layout.boot, target, live.uefi))?;

    // what this machine doesn't need never lands on the disk
    let (drop, excl) = s.run("plan", "Choosing what this machine needs", || {
        let (drop, notes) = removal_set(r)?;
        for n in &notes {
            r.note(n);
        }
        let mut excl = excluded_files(r, &drop)?;
        // the driver depot stays on the disc: what the plan adds comes from it now
        excl.push(DEPOT.trim_start_matches('/').to_string());
        // the live session's own findings about itself (they'd be stale)
        for f in LIVE_STATE {
            excl.push(f.to_string());
        }
        Ok((drop, excl))
    })?;

    s.run("copy", "Copying the system", || {
        let list = PathBuf::from("/run/veloguard-install/exclude");
        write(&list, &(excl.join("\n") + "\n"))?;
        let cpus = live.cpus.to_string();
        let sq = live.squashfs.to_string_lossy().to_string();
        let mut last = -1i64;
        r.run_streaming(
            "unsquashfs",
            &["-f", "-d", &t, "-p", &cpus, "-percentage", "-no-xattrs", "-exclude-file", &list.to_string_lossy(), &sq],
            |line| {
                if let Ok(p) = line.trim().parse::<i64>()
                    && p != last
                {
                    last = p;
                    r.event("progress", serde_json::json!({ "id": "copy", "percent": p }));
                }
            },
        )
    })?;

    s.run("kernel", "Kernel", || {
        let src = format!("/usr/lib/modules/{}/vmlinuz", live.kver);
        std::fs::copy(&src, at(target, "/boot/vmlinuz-linux")).map_err(|e| format!("{src}: {e}"))?;
        Ok(())
    })?;
    s.run("chroot", "Preparing the new system", || pseudo_fs(r, target, live.uefi))?;

    s.run("packages", "Leaving out what isn't needed", || {
        if drop.is_empty() {
            return Ok(());
        }
        // their files were never copied: only pacman's records go
        let mut args = vec!["-Rdd", "--dbonly", "--noscriptlet", "--noconfirm"];
        args.extend(drop.iter().map(|s| s.as_str()));
        r.chroot(target, "pacman", &args, &[])?;
        r.note(&format!("{} packages left out", drop.len()));
        Ok(())
    })?;

    s.run("system", "Setting up the system", || system(cfg, r, target, &layout, live))?;
    s.run("users", "Creating your account", || users(cfg, r, target))?;
    s.run("hardware", "Drivers for this machine", || hardware(cfg, r, target))?;
    s.run("desktop", "Your desktop", || desktop(cfg, r, target))?;
    s.run("queue", "Queuing what needs a network", || queue(cfg, r, target))?;
    s.run("initramfs", "Building the initramfs", || initramfs(cfg, r, target, live, &layout))?;
    s.run("bootloader", "Installing the boot loader", || bootloader(cfg, r, target, live, &layout))?;
    s.run("finish", "Finishing", || {
        let _ = r.run(STEPS, &["finish", &t]);
        // the installed system keeps how it was installed (no secrets are logged)
        if let Some(log) = r.log_path() {
            let _ = std::fs::copy(log, at(target, "/var/log/veloguard-installer.log"));
        }
        let _ = r.run("sync", &[]);
        teardown(r, target, layout.luks);
        Ok(())
    })?;
    Ok(())
}

fn pseudo_fs(r: &Runner, target: &Path, uefi: bool) -> Res<()> {
    let t = |p: &str| at(target, p).to_string_lossy().to_string();
    for d in ["/proc", "/sys", "/dev", "/run", "/tmp"] {
        std::fs::create_dir_all(at(target, d)).map_err(|e| format!("{d}: {e}"))?;
    }
    r.run("mount", &["-t", "proc", "proc", &t("/proc")])?;
    r.run("mount", &["--rbind", "/sys", &t("/sys")])?;
    r.run("mount", &["--make-rslave", &t("/sys")])?;
    r.run("mount", &["--rbind", "/dev", &t("/dev")])?;
    r.run("mount", &["--make-rslave", &t("/dev")])?;
    r.run("mount", &["-t", "tmpfs", "-o", "mode=0755,nosuid,nodev", "tmpfs", &t("/run")])?;
    r.run("mount", &["-t", "tmpfs", "-o", "mode=1777,nosuid,nodev", "tmpfs", &t("/tmp")])?;
    if uefi && Path::new("/sys/firmware/efi/efivars").exists() {
        let _ = r.run("mount", &["-t", "efivarfs", "efivarfs", &t("/sys/firmware/efi/efivars")]);
    }
    // DNS for nothing: the installation stays offline on purpose
    Ok(())
}

/// Unmount everything under the target (deepest first) and close LUKS.
pub fn teardown(r: &Runner, target: &Path, luks: bool) {
    let t = target.to_string_lossy().to_string();
    if Path::new(&t).exists() {
        let _ = r.run("umount", &["-R", &t]);
        let _ = r.run("umount", &["-R", "-l", &t]);
    }
    if luks && Path::new(&format!("/dev/mapper/{}", disk::MAPPER)).exists() {
        let _ = r.run("cryptsetup", &["close", disk::MAPPER]);
    }
}

fn system(cfg: &Config, r: &Runner, target: &Path, l: &disk::Layout, _live: &Live) -> Res<()> {
    // the live session's keyring (made fresh at this boot by pacman-init) saves
    // making one (~5 s); the cleanup step keeps it. `start` waits if it's still
    // being made: half a keyring would refuse packages later.
    if r.run("timeout", &["90", "systemctl", "start", "pacman-init.service"]).is_ok() {
        r.run("cp", &["-a", "/etc/pacman.d/gnupg", &at(target, "/etc/pacman.d/").to_string_lossy()])?;
    }
    r.chroot(target, STEPS, &["cleanup"], &[("VELOGUARD_KEEP_KEYRING", "1")])?;

    // fstab: by UUID
    let root_uuid = disk::uuid(r, &l.root_dev)?;
    let boot_uuid = disk::uuid(r, &l.boot)?;
    let mut fstab = String::from("# /etc/fstab — written by the VeloGuardOS installer\n");
    if cfg.filesystem == "btrfs" {
        for (sv, mp) in disk::SUBVOLS {
            fstab.push_str(&format!("UUID={root_uuid}\t{mp}\tbtrfs\t{},subvol={sv}\t0 0\n", disk::BTRFS_OPTS));
        }
    } else {
        fstab.push_str(&format!("UUID={root_uuid}\t/\text4\trw,relatime\t0 1\n"));
    }
    if l.uefi {
        fstab.push_str(&format!("UUID={boot_uuid}\t/boot\tvfat\trw,relatime,fmask=0077,dmask=0077\t0 2\n"));
    } else {
        fstab.push_str(&format!("UUID={boot_uuid}\t/boot\text4\trw,relatime\t0 2\n"));
    }
    write(&at(target, "/etc/fstab"), &fstab)?;

    // name, language, keyboard, time
    write(&at(target, "/etc/hostname"), &format!("{}\n", cfg.hostname))?;
    write(&at(target, "/etc/hosts"), &format!("127.0.0.1\tlocalhost\n::1\t\tlocalhost\n127.0.1.1\t{h}.localdomain\t{h}\n", h = cfg.hostname))?;
    r.chroot(target, STEPS, &["language", &cfg.locale], &[])?;
    write(&at(target, "/etc/vconsole.conf"), &format!("KEYMAP={}\n", cfg.keymap))?;
    let variant = if cfg.xkb_variant.is_empty() { String::new() } else { format!("        Option \"XkbVariant\" \"{}\"\n", cfg.xkb_variant) };
    write(
        &at(target, "/etc/X11/xorg.conf.d/00-keyboard.conf"),
        &format!("Section \"InputClass\"\n        Identifier \"system-keyboard\"\n        MatchIsKeyboard \"on\"\n        Option \"XkbLayout\" \"{}\"\n{variant}EndSection\n", cfg.xkb_layout),
    )?;
    let zone = format!("/usr/share/zoneinfo/{}", cfg.timezone);
    if !at(target, &zone).exists() {
        return Err(format!("time zone {}: not found", cfg.timezone));
    }
    let lt = at(target, "/etc/localtime");
    let _ = std::fs::remove_file(&lt);
    std::os::unix::fs::symlink(&zone, &lt).map_err(|e| format!("/etc/localtime: {e}"))?;
    // a machine id of its own (the disc's would be every installation's)
    let _ = std::fs::remove_file(at(target, "/etc/machine-id"));
    r.chroot(target, "systemd-machine-id-setup", &[], &[])?;
    // the services an installed system runs (the display manager's link came with the copy)
    for u in ["NetworkManager.service", "veloguard-update.timer", "veloguard-wifi-autodetect.service", "veloguard-hardware.service", "fstrim.timer"] {
        if r.chroot(target, "systemctl", &["enable", u], &[]).is_err() {
            r.warn(&format!("couldn't enable {u}"));
        }
    }
    Ok(())
}

fn users(cfg: &Config, r: &Runner, target: &Path) -> Res<()> {
    let u = &cfg.user;
    let full = if u.full_name.is_empty() { u.name.clone() } else { u.full_name.clone() };
    r.chroot(target, "useradd", &["-m", "-G", "users,wheel", "-s", "/bin/bash", "-c", &full, &u.name], &[])?;
    let mut lines = format!("{}:{}\n", u.name, u.password);
    if let Some(rp) = &cfg.root_password {
        lines.push_str(&format!("root:{rp}\n"));
    }
    // chpasswd reads the passwords on stdin: never on a command line, never logged
    let r_root = target.to_string_lossy().to_string();
    r.run_stdin("chroot", &[&r_root, "chpasswd"], lines.as_bytes())?;
    if cfg.root_password.is_none() {
        r.chroot(target, "passwd", &["-l", "root"], &[])?;
    }
    write(&at(target, "/etc/sudoers.d/10-veloguard-wheel"), "%wheel ALL=(ALL:ALL) ALL\n")?;
    std::fs::set_permissions(at(target, "/etc/sudoers.d/10-veloguard-wheel"), std::os::unix::fs::PermissionsExt::from_mode(0o440))
        .map_err(|e| format!("sudoers: {e}"))?;
    Ok(())
}

fn hardware(cfg: &Config, r: &Runner, target: &Path) -> Res<()> {
    // the depot isn't copied: bind the disc's in while the plan's additions install
    let depot = at(target, DEPOT);
    let have_depot = Path::new(DEPOT).join("veloguard-drivers.db").exists();
    if have_depot {
        std::fs::create_dir_all(&depot).map_err(|e| format!("{}: {e}", depot.display()))?;
        r.run("mount", &["--bind", "-o", "ro", DEPOT, &depot.to_string_lossy()])?;
    }
    let out = r.chroot(target, STEPS, &["hardware", &cfg.user.name], &[]);
    if have_depot {
        let _ = r.run("umount", &[&depot.to_string_lossy()]);
        let _ = std::fs::remove_dir(&depot);
    }
    for l in out?.lines().filter(|l| l.starts_with("removed") || l.contains("from the depot") || l.contains("first online boot")) {
        r.note(l.trim());
    }
    Ok(())
}

fn desktop(cfg: &Config, r: &Runner, target: &Path) -> Res<()> {
    let flavour = std::fs::read_to_string("/usr/share/veloguard/flavour.conf").unwrap_or_default();
    let disc = flavour.lines().find_map(|l| l.strip_prefix("DESKTOP=")).unwrap_or("hyprland").trim_matches('"').to_string();
    let de = cfg.desktop.clone().unwrap_or(disc);
    let out = r.chroot(target, STEPS, &["desktop", &de, &cfg.user.name], &[("VELOGUARD_INSTALL_OFFLINE", "1")])?;
    if let Some(l) = out.lines().rev().find(|l| l.starts_with("desktop step done") || l.contains("first online boot")) {
        r.note(l.trim());
    }
    // a disc that starts in a session of its own (gaming: Steam) logs straight into it
    if let Ok(o) = r.chroot(target, STEPS, &["session", &cfg.user.name], &[])
        && let Some(l) = o.lines().find(|l| l.starts_with("automatic login"))
    {
        r.note(l.trim());
    }
    Ok(())
}

fn queue(cfg: &Config, r: &Runner, target: &Path) -> Res<()> {
    let p = |s: &str| format!("{PROVISION}/{s}");
    // (the provisioning steps are programs, not shell scripts: run by their paths)
    let mut args: Vec<String> = vec!["--queue-only".into(), "--user".into(), cfg.user.name.clone()];
    args.push("--prompt-b64".into());
    args.push(cfg.prompt_b64.clone().unwrap_or_else(|| "none".into()));
    args.extend(cfg.agents.iter().cloned());
    let a: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    if let Err(e) = r.chroot(target, &p("install-agents.sh"), &a, &[]) {
        r.warn(&format!("AI agents: {e}"));
    }
    if let Err(e) = r.chroot(target, &p("install-default-apps.sh"), &["--queue-only", &cfg.user.name], &[]) {
        r.warn(&format!("default apps: {e}"));
    }
    // the sandbox tiers + ClamAV's database: veloguard-sandbox-pending.service
    write(&at(target, "/var/lib/veloguard/sandbox-pending"), "queued by the installer\n")?;
    let _ = r.chroot(target, "systemctl", &["enable", "veloguard-sandbox-pending.service"], &[]);
    r.note("queued for the first online boot: AI agents, default apps, sandbox images, virus database");
    Ok(())
}

fn initramfs(cfg: &Config, r: &Runner, target: &Path, live: &Live, l: &disk::Layout) -> Res<()> {
    let enc = if l.luks { " sd-encrypt" } else { "" };
    let _ = cfg;
    write(
        &at(target, "/etc/mkinitcpio.conf.d/10-veloguard.conf"),
        &format!("# written by the VeloGuardOS installer\nHOOKS=(base systemd autodetect microcode modconf kms keyboard sd-vconsole block{enc} filesystems fsck)\nCOMPRESSION=\"zstd\"\nCOMPRESSION_OPTIONS=(-T0)\n"),
    )?;
    // one image now; the fallback comes with the first online boot's
    // `mkinitcpio -P` (veloguard-hardware.service) and every kernel update
    r.chroot(target, "mkinitcpio", &["-k", &live.kver, "-g", "/boot/initramfs-linux.img"], &[])?;
    Ok(())
}

fn cmdline(r: &Runner, cfg: &Config, l: &disk::Layout) -> Res<String> {
    let mut c = Vec::new();
    if l.luks {
        let luks_uuid = disk::uuid(r, &l.root_part)?;
        c.push(format!("rd.luks.name={luks_uuid}={}", disk::MAPPER));
        c.push(format!("root=/dev/mapper/{}", disk::MAPPER));
    } else {
        c.push(format!("root=UUID={}", disk::uuid(r, &l.root_dev)?));
    }
    if cfg.filesystem == "btrfs" {
        c.push("rootflags=subvol=@".into());
    }
    c.extend(["rw", "loglevel=3", "quiet"].map(String::from));
    Ok(c.join(" "))
}

fn bootloader(cfg: &Config, r: &Runner, target: &Path, live: &Live, l: &disk::Layout) -> Res<()> {
    let cmd = cmdline(r, cfg, l)?;
    if live.uefi {
        // systemd-boot on the ESP (/boot); the removable-media path too, so
        // firmware that forgets boot entries still finds it
        r.chroot(target, "bootctl", &["install", "--esp-path=/boot", "--graceful"], &[])?;
        write(&at(target, "/boot/loader/loader.conf"), "default veloguardos.conf\ntimeout 3\nconsole-mode keep\neditor no\n")?;
        write(
            &at(target, "/boot/loader/entries/veloguardos.conf"),
            &format!("title   VeloGuardOS\nlinux   /vmlinuz-linux\ninitrd  /initramfs-linux.img\noptions {cmd}\n"),
        )?;
        write(
            &at(target, "/boot/loader/entries/veloguardos-fallback.conf"),
            &format!("title   VeloGuardOS (fallback initramfs)\nlinux   /vmlinuz-linux\ninitrd  /initramfs-linux-fallback.img\noptions {cmd}\n"),
        )?;
    } else {
        let grub = at(target, "/etc/default/grub");
        let g = std::fs::read_to_string(&grub).unwrap_or_default();
        let mut out = String::new();
        let mut seen = false;
        for line in g.lines() {
            if line.starts_with("GRUB_CMDLINE_LINUX_DEFAULT=") {
                out.push_str(&format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{}\"\n", cmd));
                seen = true;
            } else if line.starts_with("GRUB_DISTRIBUTOR=") {
                out.push_str("GRUB_DISTRIBUTOR=\"VeloGuardOS\"\n");
            } else {
                out.push_str(line);
                out.push('\n');
            }
        }
        if !seen {
            out.push_str(&format!("GRUB_CMDLINE_LINUX_DEFAULT=\"{cmd}\"\n"));
        }
        if l.luks {
            out.push_str("GRUB_ENABLE_CRYPTODISK=n\n");
        }
        write(&grub, &out)?;
        r.chroot(target, "grub-install", &["--target=i386-pc", &cfg.disk], &[])?;
        r.chroot(target, "grub-mkconfig", &["-o", "/boot/grub/grub.cfg"], &[])?;
    }
    Ok(())
}

unsafe extern "C" {
    #[link_name = "geteuid"]
    fn libc_geteuid() -> u32;
}
