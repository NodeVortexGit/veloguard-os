//! veloguard-target STEP [ARGS] — the steps of an install that both installers
//! (Calamares' shellprocess modules and veloguard-installer) run as root:
//!
//!   net ROOT           (live) give the target's chroot DNS and the ranked mirrors
//!   stage-kernel ROOT  (live) put the kernel into the target's /boot
//!   finish ROOT        (live) stop what still runs in the target, before the unmount
//!   cleanup            (target) strip everything that makes the live ISO live
//!   language [LOCALE]  (target) the system's language
//!   hardware [USER]    (target) this machine's drivers, offline
//!   desktop [DESKTOP [USER [SSH-LINK]]]   (target) the chosen desktop; also how to add one later
//!   session [USER]     (target) a flavour that logs straight into its own session
//!
//! What a step prints, the installer shows.
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::dir;
use crate::{cmd, files};

mod cleanup;
mod desktop;
mod ssh_link;

pub fn main(args: &[String]) -> i32 {
    let rest = args.get(1..).unwrap_or_default();
    let first = rest.first().map_or("", String::as_str);
    match args.first().map_or("", String::as_str) {
        "net" => rooted("net", first, net),
        "stage-kernel" => rooted("stage-kernel", first, stage_kernel),
        "finish" => rooted("finish", first, finish),
        "cleanup" => cleanup::main(),
        "language" => language(first),
        "hardware" => hardware(first),
        "desktop" => desktop::main(rest),
        "session" => session(first),
        _ => {
            eprintln!("usage: veloguard-target net|stage-kernel|finish ROOT | cleanup | language [LOCALE] | hardware [USER] | \
                       desktop [DESKTOP [USER [SSH-LINK]]] | session [USER]");
            2
        }
    }
}

/// A step that is told where the target is.
fn rooted(step: &str, root: &str, run: fn(&str) -> i32) -> i32 {
    if root.is_empty() {
        eprintln!("veloguard-target {step}: target root path required");
        return 1;
    }
    if step != "finish" && !Path::new(root).is_dir() {
        eprintln!("ERROR: target root '{root}' is not a directory");
        return 1;
    }
    run(root)
}

/// The words of an error, as the system's tools print them.
fn why(e: &io::Error) -> String {
    let e = e.to_string();
    e.split(" (os error").next().unwrap_or_default().into()
}

/// Say what went wrong, as a failed redirection does, and go on.
fn check(path: &str, r: io::Result<()>) -> bool {
    r.map_err(|e| eprintln!("{path}: {}", why(&e))).is_ok()
}

/// `> path`
fn write(path: &str, text: &str) -> bool { check(path, fs::write(path, text)) }

/// `>> path`
fn append(path: &str, text: &str) -> bool { check(path, fs::OpenOptions::new().create(true).append(true).open(path).and_then(|mut f| f.write_all(text.as_bytes()))) }

/// `cp from to`: an existing file keeps its mode, a new one gets the source's.
fn cp(from: &str, to: &str) -> io::Result<()> {
    let data = fs::read(from)?;
    let mode = fs::metadata(from)?.permissions().mode() & 0o777;
    fs::OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(to)?.write_all(&data)
}

/// `install -D -m MODE from to`: a fresh file with exactly this mode.
fn install(from: &str, to: &str, mode: u32) -> bool {
    let data = match fs::read(from) {
        Ok(data) => data,
        Err(e) => {
            eprintln!("install: cannot stat '{from}': {}", why(&e));
            return false;
        }
    };
    let put = || -> io::Result<()> {
        if let Some(folder) = Path::new(to).parent() { fs::create_dir_all(folder)?; }
        let _ = fs::remove_file(to);
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(to)?;
        file.write_all(&data)?;
        file.set_permissions(fs::Permissions::from_mode(mode))
    };
    put().map_err(|e| eprintln!("install: cannot create regular file '{to}': {}", why(&e))).is_ok()
}

/// `readlink -f`: links followed; the last part need not exist. None when more is missing.
fn readlink_f(path: &str) -> Option<PathBuf> {
    let mut p = PathBuf::from(path);
    for _ in 0..40 {
        match fs::read_link(&p) {
            Ok(to) => p = p.parent().unwrap_or(Path::new("/")).join(to),
            Err(_) => break,
        }
    }
    fs::canonicalize(&p).ok().or_else(|| {
        let parent = p.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        Some(fs::canonicalize(parent).ok()?.join(p.file_name()?))
    })
}

/// Calamares' mount module puts a FRESH tmpfs on <target>/run, and resolv.conf is a
/// link into it: the chroot has no resolver at all, and every download fails DNS. It
/// shares the live system's network, so the live resolver's file is all it needs.
fn net(root: &str) -> i32 {
    let resolve = format!("{root}/run/systemd/resolve");
    check(&resolve, dir(&resolve, 0o755));
    let stub = format!("{resolve}/stub-resolv.conf");
    let servers = || files::read(&stub).lines().filter(|l| l.starts_with("nameserver")).count();
    if cp("/etc/resolv.conf", &stub).is_err() || servers() == 0 {
        write(&stub, "nameserver 1.1.1.1\nnameserver 9.9.9.9\n");
    }
    let copy = |from: &str, to: &str| {
        if let Err(e) = cp(from, to) { eprintln!("cp: cannot copy '{from}' to '{to}': {}", why(&e)) }
    };
    copy(&stub, &format!("{resolve}/resolv.conf"));
    // a mirrorlist the live session ranked (reflector, mirror=) beats the disc's
    let ranked = |f: &str| files::read(f).lines().any(|l| l.starts_with("Server"));
    let mirrors = format!("{root}/etc/pacman.d/mirrorlist");
    if ranked("/etc/pacman.d/mirrorlist") {
        copy("/etc/pacman.d/mirrorlist", &mirrors);
    } else if !ranked(&mirrors) {
        write(&mirrors, "Server = https://geo.mirror.pkgbuild.com/$repo/os/$arch\n");
    }
    println!("target network ready ({} resolver(s))", servers());
    0
}

/// archiso keeps the kernel on the boot medium, not in the squashfs: without a copy
/// in the target, mkinitcpio aborts.
fn stage_kernel(root: &str) -> i32 {
    let boot = format!("{root}/boot/vmlinuz-linux");
    let stage = |from: &str| {
        if !install(from, &boot, 0o644) {
            return 1;
        }
        println!("staged kernel: {from} -> {boot}");
        0
    };
    // first choice: the copy the `linux` package keeps beside its modules — it needs
    // no boot medium (copytoram unmounts the stick) and fits those modules
    for d in folders(&format!("{root}/usr/lib/modules")) {
        let image = format!("{d}//vmlinuz");
        if Path::new(&image).is_file() && files::read(format!("{d}/pkgbase")).trim_end_matches('\n') == "linux" {
            return stage(&image);
        }
    }
    let medium = "/run/archiso/bootmnt/arch/boot";
    let mut sources = vec![format!("{medium}/x86_64/vmlinuz-linux")];
    sources.extend(folders(medium).iter().map(|d| format!("{d}/vmlinuz-linux")));
    sources.push("/run/archiso/airootfs/boot/vmlinuz-linux".into());
    if let Some(from) = sources.iter().find(|s| Path::new(s).is_file()) {
        return stage(from);
    }
    eprintln!("ERROR: vmlinuz-linux not found on the live medium");
    1
}

/// `dir/*/`, in a shell's order.
fn folders(path: &str) -> Vec<String> {
    let entries = fs::read_dir(path).into_iter().flatten().flatten();
    let mut found: Vec<String> = entries.filter(|e| e.path().is_dir()).map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| !n.starts_with('.')).map(|n| format!("{path}/{n}")).collect();
    found.sort();
    found
}

/// The last step before the unmount: a step that ran out of time can leave processes
/// in the target (pacman, DKMS, a build) that keep it busy and fail the installation.
fn finish(target: &str) -> i32 {
    let Some(root) = readlink_f(target).filter(|r| r != Path::new("/")) else {
        eprintln!("refusing: target root resolves to '/'");
        return 0;
    };
    // the processes chrooted into the target
    let inside = || -> Vec<i32> {
        let mut pids: Vec<String> = fs::read_dir("/proc").into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(|c: char| c.is_ascii_digit()) && fs::read_link(format!("/proc/{n}/root")).is_ok_and(|r| r == root))
            .collect();
        pids.sort();
        pids.iter().filter_map(|p| p.parse().ok()).collect()
    };
    // SAFETY: kill only sends a signal
    let kill = |pid, signal| unsafe { libc::kill(pid, signal) };
    let left = inside();
    if !left.is_empty() {
        for &pid in &left {
            println!("stopping leftover process in the target: {pid} {}", command_line(&fs::read(format!("/proc/{pid}/cmdline")).unwrap_or_default()));
            kill(pid, libc::SIGINT);
        }
        for _ in 0..10 {
            if inside().is_empty() { break }
            cmd::sleep(1.0);
        }
        for pid in inside() { kill(pid, libc::SIGKILL); }
    }
    // nothing can hold the lock once no process is left in the target
    let lock = root.join("var/lib/pacman/db.lck");
    if lock.exists() {
        let _ = fs::remove_file(lock);
        println!("removed a stale pacman lock (a step was stopped mid-transaction)");
    }
    println!("target is idle");
    0
}

/// /proc/PID/cmdline on a line, each line of it cut at 100 bytes.
fn command_line(raw: &[u8]) -> String {
    let spaced: Vec<u8> = raw.iter().map(|&b| if b == 0 { b' ' } else { b }).collect();
    let lines: Vec<&[u8]> = spaced.split(|&b| b == b'\n').map(|l| &l[..l.len().min(100)]).collect();
    String::from_utf8_lossy(&lines.join(&b'\n')).trim_end_matches('\n').into()
}

/// The installed system's language, all of it (LANG only, no LC_* mix). Every one of
/// the three is generated, so switching later is one line. Stops at the first failure.
fn language(picked: &str) -> i32 {
    // nothing picked (or not substituted): English
    let lang = if ["en_US.UTF-8", "bg_BG.UTF-8", "ja_JP.UTF-8"].contains(&picked) { picked } else { "en_US.UTF-8" };
    let gen_file = "/etc/locale.gen";
    for l in ["en_US", "bg_BG", "ja_JP"] {
        let line = format!("{l}.UTF-8 UTF-8");
        let text = match fs::read_to_string(gen_file) {
            Ok(t) => t,
            Err(e) => {
                eprintln!("sed: can't read {gen_file}: {}", why(&e));
                return 2;
            }
        };
        let text = uncomment(&text, &line);
        if !write(gen_file, &text) || (!text.lines().any(|x| x.starts_with(&line)) && !append(gen_file, &format!("{line}\n"))) {
            return 1;
        }
    }
    // the disc ships them generated (the 40-veloguard-locale-gen hook): only if one is missing
    let (rc, have) = cmd::get(&["localedef", "--list-archive"]);
    if rc != 0 {
        return rc;
    }
    let have = have.to_ascii_lowercase();
    if !["en_us", "bg_bg", "ja_jp"].iter().all(|l| have.lines().any(|x| x == format!("{l}.utf8"))) {
        let (rc, _) = cmd::feed(&["locale-gen"], b"");
        if rc != 0 {
            return rc;
        }
    }
    if !write("/etc/locale.conf", &format!("LANG={lang}\n")) {
        return 1;
    }
    println!("system language: {lang}");
    0
}

/// `s/^#\s*(line)/\1/` on every line.
fn uncomment(text: &str, line: &str) -> String {
    text.split_inclusive('\n').map(|l| l.strip_prefix('#').map(str::trim_start).filter(|rest| rest.starts_with(line)).unwrap_or(l)).collect()
}

/// This machine's drivers during the installation, offline: the plan drops what this
/// machine doesn't need of what the disc carries, then the hardware layer adds from
/// the disc's depot and sets things up. The first online boot finishes the rest (so
/// .hardware-done is not stamped here). Never fails the installation.
fn hardware(user: &str) -> i32 {
    let layer = "/usr/share/veloguard/hardware/all.sh";
    let hwplan = "/opt/veloguard/bin/veloguard-hwplan";
    let log = "/var/log/veloguard-hardware.log";
    if !Path::new(layer).is_file() {
        println!("no hardware layer at {layer} — first boot will handle drivers");
        return 0;
    }
    let (_, probe) = cmd::feed(&["/opt/veloguard/provision/veloguard-hwprobe", "--human"], b"");
    println!("machine: {}", probe.lines().flat_map(|l| [l, ";"]).collect::<String>());
    if fs::metadata(hwplan).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) {
        plan(hwplan, log);
    } else {
        println!("no veloguard-hwplan on this disc — every driver stays");
    }
    // finish inside Calamares' deadline on our own terms: at it Calamares kills only this
    // step, and pacman would keep running in the target through the final unmount.
    // timeout(1) signals the whole group; SIGINT lets pacman abort and unlock.
    let status = Command::new("timeout").args(["-s", "INT", "-k", "60", "600", "veloguard-hardware"])
        .envs([("VELOGUARD_HW_USER", user), ("VELOGUARD_HW_SKIP_INITRAMFS", "1"), ("VELOGUARD_HW_OFFLINE", "1")]).status();
    match status.as_ref().map(|s| s.code().unwrap_or(137)) {
        Ok(0) => println!("drivers set up from the disc; the first online boot finishes the rest"),
        rc => println!("hardware step incomplete (rc={}) — veloguard-hardware.service retries on first boot", rc.unwrap_or(127)),
    }
    0
}

fn plan(hwplan: &str, log: &str) {
    let _ = fs::create_dir_all("/var/lib/veloguard");
    let json = "/var/lib/veloguard/hardware-plan.json";
    match fs::File::create(json) {
        Ok(f) => { let _ = Command::new(hwplan).arg("--json").stdout(f).stderr(std::process::Stdio::null()).status(); }
        Err(e) => eprintln!("{json}: {}", why(&e)),
    }
    let (_, text) = cmd::feed(&[hwplan], b"");
    for line in text.lines() { println!("  {line}") }
    let dropped = cmd::out(&[hwplan, "--drop"]);
    let drop: Vec<&str> = dropped.lines().collect();
    if drop.is_empty() {
        return;
    }
    // -dd: the plan already checked that nothing kept needs them
    let removed = fs::OpenOptions::new().create(true).append(true).open(log).and_then(|out| {
        let err = out.try_clone()?;
        Command::new("pacman").args(["-Rdd", "--noconfirm"]).args(&drop).stdout(out).stderr(err).status()
    });
    match removed {
        Ok(s) if s.success() => println!("removed (not needed here): {}", drop.join(" ")),
        _ => println!("couldn't remove the unneeded drivers — they stay (see {log})"),
    }
}

/// A disc whose flavour starts in a session of its own (gaming: Steam; TV: VeloGuard
/// TV) logs the installed system straight into it, like a console: flavour.conf's
/// AUTOLOGIN_SESSION, for the account just made. Nothing for the other discs.
fn session(user: &str) -> i32 {
    let conf = files::read("/usr/share/veloguard/flavour.conf");
    let Some(session) = conf.lines().find_map(autologin) else { return 0 };
    if !cmd::ok(&["getent", "passwd", user]) || user == "root" {
        println!("flavour-session: no user '{user}'");
        return 0;
    }
    if !Path::new(&format!("/usr/share/wayland-sessions/{session}.desktop")).is_file() {
        println!("flavour-session: no session {session}");
        return 0;
    }
    check("/etc/sddm.conf.d", dir("/etc/sddm.conf.d", 0o755));
    let flavour: Vec<&str> = conf.lines().filter_map(|l| l.strip_prefix("FLAVOUR=")).collect();
    write("/etc/sddm.conf.d/20-veloguard-session.conf", &format!(
        "# VeloGuardOS ({} disc): straight into its session, like a console.\n# Steam's \"Switch to Desktop\" / \"Return to Gaming Mode\" change Session=.\n\
         [Autologin]\nUser={user}\nSession={session}.desktop\nRelogin=true\n", flavour.join("\n").trim_end_matches('\n')));
    println!("automatic login: {user} into {session}");
    0
}

/// AUTOLOGIN_SESSION=name, quoted or not; nothing else on the line.
fn autologin(line: &str) -> Option<&str> {
    let v = line.strip_prefix("AUTOLOGIN_SESSION=")?;
    let v = v.strip_prefix('"').unwrap_or(v);
    let v = v.strip_suffix('"').unwrap_or(v);
    (!v.is_empty() && v.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')).then_some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locales_and_sessions() {
        assert_eq!(uncomment("#  bg_BG.UTF-8 UTF-8  \n# x\nbg_BG.UTF-8 UTF-8", "bg_BG.UTF-8 UTF-8"), "bg_BG.UTF-8 UTF-8  \n# x\nbg_BG.UTF-8 UTF-8");
        assert_eq!(["AUTOLOGIN_SESSION=\"a-1\"", "AUTOLOGIN_SESSION=tv", "AUTOLOGIN_SESSION=../x", "AUTOLOGIN_SESSION=", "X=1"].map(autologin),
                   [Some("a-1"), Some("tv"), None, None, None]);
        assert_eq!(command_line(b"a\0b\0"), "a b ");
    }
}
