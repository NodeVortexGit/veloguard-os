//! veloguard-fleet — your main computer controls your other machines over
//! SSH, one way: the main computer holds the fleet's certificate authority
//! and the other machines trust only certificates it signs. Nothing else
//! holds the authority, so no other machine can control another, or the
//! main computer, which never runs a fleet login at all.
//!
//! On the main computer (the controller):
//!   sudo veloguard-fleet init              make this the controller: the authority
//!                                          (/etc/veloguard/fleet/ca, root only) and
//!                                          your operator key with a 12-hour certificate
//!   veloguard-fleet join-info              the line a device needs to join
//!   veloguard-fleet add NAME HOST [--port N] [--user U] [--fingerprint SHA256:…]
//!                                          remember a device (its host key is checked
//!                                          against the fingerprint its join printed)
//!   veloguard-fleet list | status          the devices · who answers
//!   veloguard-fleet run NAME|all -- CMD…   run a command on one device or all
//!   veloguard-fleet shell NAME             a shell on a device
//!   veloguard-fleet update NAME|all        veloguard-update on them
//!   sudo veloguard-fleet renew             a fresh 12-hour certificate (run asks for one)
//!   veloguard-fleet remove NAME
//!
//! On a device:
//!   sudo veloguard-fleet join 'ssh-ed25519 AAAA… veloguard-fleet-ca@main' [--user U]
//!                                          trust the controller; sshd keys/certificates
//!                                          only, port 22 open, prints this machine's
//!                                          host key fingerprint for the controller's add
//!   sudo veloguard-fleet leave             trust nothing again
//!
//! A controller can't join (it never takes fleet logins); a device can't
//! init. The guard asks the person before an AI agent runs a fleet command
//! on other machines (cmdguard), and the authority's key is root's alone.
//! (c) VeloGuardOS — IVELINYTBG1

use std::collections::BTreeMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

const FLEET_DIR: &str = "/etc/veloguard/fleet";
const ROLE: &str = "/etc/veloguard/fleet/role";
const CA: &str = "/etc/veloguard/fleet/ca";
const DEVICE_CA: &str = "/etc/ssh/veloguard-fleet-ca.pub";
const PRINCIPALS_DIR: &str = "/etc/ssh/veloguard-fleet-principals";
const SSHD_DROPIN: &str = "/etc/ssh/sshd_config.d/30-veloguard-fleet.conf";
const SUDOERS: &str = "/etc/sudoers.d/30-veloguard-fleet";
const PORTS: &str = "/etc/veloguard/open-ports";
const PRINCIPAL: &str = "vg-fleet";
const CERT_VALIDITY: &str = "+12h";

type Res<T> = Result<T, String>;

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
struct Device {
    host: String,
    #[serde(default = "port22")]
    port: u16,
    user: String,
    fingerprint: String,
}

fn port22() -> u16 {
    22
}

fn run(prog: &str, args: &[&str]) -> Res<String> {
    let o = Command::new(prog).args(args).stdin(Stdio::null()).output().map_err(|e| format!("{prog}: {e}"))?;
    if !o.status.success() {
        return Err(format!("{prog}: {}", String::from_utf8_lossy(&o.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&o.stdout).to_string())
}

fn is_root() -> bool {
    unsafe extern "C" {
        fn geteuid() -> u32;
    }
    unsafe { geteuid() == 0 }
}

fn role() -> String {
    std::fs::read_to_string(ROLE).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}
fn user_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.chars().next().is_some_and(|c| c.is_ascii_lowercase() || c == '_')
        && s.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') && s != "root"
}
fn host_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 253 && !s.starts_with('-')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || ".-:[]".contains(c))
}
/// "ssh-ed25519 AAAA… comment" with nothing that could become a second line
fn ca_line_ok(s: &str) -> bool {
    let mut it = s.split_whitespace();
    matches!(it.next(), Some("ssh-ed25519"))
        && it.next().is_some_and(|k| k.len() >= 60 && k.chars().all(|c| c.is_ascii_alphanumeric() || "+/=".contains(c)))
        && !s.contains(['\n', '\r'])
}

/// Who asked: sudo's caller (the operator), else the user running us.
fn operator() -> Res<(String, PathBuf)> {
    let u = std::env::var("SUDO_USER").ok().filter(|u| !u.is_empty() && u != "root")
        .or_else(|| std::env::var("USER").ok())
        .ok_or("who is the operator? (run with sudo from your account)")?;
    let home = run("getent", &["passwd", &u])?.split(':').nth(5).unwrap_or("").trim().to_string();
    if home.is_empty() {
        return Err(format!("no home for {u}"));
    }
    Ok((u, PathBuf::from(home)))
}

fn fleet_home() -> Res<PathBuf> {
    let (_, home) = operator()?;
    Ok(home.join(".config/veloguard/fleet"))
}

fn devices() -> Res<BTreeMap<String, Device>> {
    let f = fleet_home()?.join("devices.json");
    match std::fs::read_to_string(&f) {
        Ok(t) => serde_json::from_str(&t).map_err(|e| format!("{}: {e}", f.display())),
        Err(_) => Ok(BTreeMap::new()),
    }
}

fn save_devices(d: &BTreeMap<String, Device>) -> Res<()> {
    let dir = fleet_home()?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let f = dir.join("devices.json");
    std::fs::write(&f, serde_json::to_string_pretty(d).unwrap()).map_err(|e| format!("{}: {e}", f.display()))
}

fn key_paths() -> Res<(PathBuf, PathBuf)> {
    let (_, home) = operator()?;
    Ok((home.join(".ssh/veloguard-fleet"), home.join(".ssh/veloguard-fleet-cert.pub")))
}

/// Sign the operator's key for 12 hours (root: the authority is root's).
fn sign(user: &str, key: &Path) -> Res<()> {
    let host = run("uname", &["-n"])?.trim().to_string();
    let pubk = format!("{}.pub", key.display());
    run("ssh-keygen", &["-q", "-s", CA, "-I", &format!("{user}@{host}"), "-n", PRINCIPAL, "-V", CERT_VALIDITY, &pubk])?;
    let (uid, gid) = ids(user)?;
    let cert = format!("{}-cert.pub", key.display());
    std::os::unix::fs::chown(&cert, Some(uid), Some(gid)).map_err(|e| format!("{cert}: {e}"))?;
    Ok(())
}

fn ids(user: &str) -> Res<(u32, u32)> {
    let p = run("getent", &["passwd", user])?;
    let f: Vec<&str> = p.trim().split(':').collect();
    Ok((f.get(2).and_then(|x| x.parse().ok()).ok_or("uid")?, f.get(3).and_then(|x| x.parse().ok()).ok_or("gid")?))
}

fn init() -> Res<()> {
    if !is_root() {
        return Err("run as root: sudo veloguard-fleet init".into());
    }
    if role() == "device" {
        return Err("this machine is a fleet device; a device can't be the controller (sudo veloguard-fleet leave first)".into());
    }
    std::fs::create_dir_all(FLEET_DIR).map_err(|e| e.to_string())?;
    // the directory is readable (the operator's commands read the role); the
    // authority's private key is ssh-keygen's 0600, root's alone
    std::fs::set_permissions(FLEET_DIR, std::os::unix::fs::PermissionsExt::from_mode(0o755)).map_err(|e| e.to_string())?;
    if !Path::new(CA).exists() {
        let host = run("uname", &["-n"])?.trim().to_string();
        run("ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-C", &format!("veloguard-fleet-ca@{host}"), "-f", CA])?;
        println!("the fleet's authority: {CA} (root only)");
    }
    std::fs::write(ROLE, "controller\n").map_err(|e| e.to_string())?;
    // a controller never takes fleet logins
    for f in [SSHD_DROPIN, DEVICE_CA, SUDOERS] {
        let _ = std::fs::remove_file(f);
    }
    let (user, home) = operator()?;
    let (key, _) = key_paths()?;
    if !key.exists() {
        std::fs::create_dir_all(home.join(".ssh")).map_err(|e| e.to_string())?;
        let (uid, gid) = ids(&user)?;
        let _ = std::os::unix::fs::chown(home.join(".ssh"), Some(uid), Some(gid));
        run("ssh-keygen", &["-q", "-t", "ed25519", "-N", "", "-C", &format!("veloguard-fleet-operator@{user}"), "-f", &key.to_string_lossy()])?;
        for f in [key.clone(), PathBuf::from(format!("{}.pub", key.display()))] {
            std::os::unix::fs::chown(&f, Some(uid), Some(gid)).map_err(|e| e.to_string())?;
        }
    }
    sign(&user, &key)?;
    println!("this machine is the fleet's controller; {user}'s operator certificate is good for 12 hours");
    println!("on each device:  sudo veloguard-fleet join '{}'", ca_pub()?);
    Ok(())
}

fn ca_pub() -> Res<String> {
    let p = format!("{CA}.pub");
    std::fs::read_to_string(&p).map(|s| s.trim().to_string()).map_err(|_| "not the controller (sudo veloguard-fleet init)".to_string())
}

fn join(ca: &str, user: Option<String>) -> Res<()> {
    if !is_root() {
        return Err("run as root: sudo veloguard-fleet join '<the line from the controller>'".into());
    }
    if role() == "controller" {
        return Err("this machine is the fleet's controller — it never takes fleet logins".into());
    }
    if !ca_line_ok(ca) {
        return Err("that isn't the controller's line (ssh-ed25519 AAAA… veloguard-fleet-ca@…)".into());
    }
    let user = match user {
        Some(u) => u,
        None => operator()?.0,
    };
    if !user_ok(&user) {
        return Err(format!("user '{user}': not an account the fleet can log in as"));
    }
    run("getent", &["passwd", &user]).map_err(|_| format!("no account '{user}' here"))?;
    std::fs::create_dir_all(FLEET_DIR).map_err(|e| e.to_string())?;
    std::fs::write(DEVICE_CA, format!("{ca}\n")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(PRINCIPALS_DIR).map_err(|e| e.to_string())?;
    std::fs::write(Path::new(PRINCIPALS_DIR).join(&user), format!("{PRINCIPAL}\n")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all("/etc/ssh/sshd_config.d").map_err(|e| e.to_string())?;
    std::fs::write(
        SSHD_DROPIN,
        format!("# VeloGuardOS fleet (veloguard-fleet join): logins with a certificate from the\n# fleet's controller, as {user}; no passwords for anyone over SSH.\nTrustedUserCAKeys {DEVICE_CA}\nAuthorizedPrincipalsFile {PRINCIPALS_DIR}/%u\nPubkeyAuthentication yes\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\n"),
    )
    .map_err(|e| e.to_string())?;
    // the controller may update this machine — veloguard-update only, no other root command
    std::fs::write(SUDOERS, format!("# VeloGuardOS fleet: the controller can update this machine (veloguard-update only)\n{user} ALL=(root) NOPASSWD: /usr/local/bin/veloguard-update\n"))
        .map_err(|e| e.to_string())?;
    std::fs::set_permissions(SUDOERS, std::os::unix::fs::PermissionsExt::from_mode(0o440)).map_err(|e| e.to_string())?;
    run("visudo", &["-cf", SUDOERS]).map_err(|e| {
        let _ = std::fs::remove_file(SUDOERS);
        format!("sudoers: {e}")
    })?;
    // the firewall: port 22, marked as the fleet's so leave can take it back
    let ports = std::fs::read_to_string(PORTS).unwrap_or_default();
    if !ports.lines().any(|l| l.trim().starts_with("tcp 22")) {
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(PORTS).map_err(|e| e.to_string())?;
        writeln!(f, "tcp 22    # veloguard-fleet").map_err(|e| e.to_string())?;
    }
    let _ = run("systemctl", &["reload", "veloguard-firewall"]);
    // remember whether SSH was ours to turn on, so leave turns it off again
    if run("systemctl", &["is-enabled", "sshd.service"]).map(|o| o.trim() != "enabled").unwrap_or(true) {
        let _ = std::fs::write(Path::new(FLEET_DIR).join("sshd-ours"), "");
    }
    run("systemctl", &["enable", "--now", "sshd.service"])?;
    let _ = run("systemctl", &["reload", "sshd.service"]);
    honeypot_refresh();
    std::fs::write(ROLE, "device\n").map_err(|e| e.to_string())?;
    if Path::new("/etc/ssh/sshd_config.d/20-veloguard-link.conf").exists() {
        println!("note: this machine's SSH link keeps sshd on localhost — the controller reaches it through the link's tunnel");
    }
    let fp = run("ssh-keygen", &["-lf", "/etc/ssh/ssh_host_ed25519_key.pub"])?;
    let fp = fp.split_whitespace().nth(1).unwrap_or("?").to_string();
    println!("joined: the controller can log in as {user} (certificates only) and run veloguard-update");
    println!("on the controller:  veloguard-fleet add {} {} --user {user} --fingerprint {fp}",
        run("uname", &["-n"])?.trim().to_lowercase().replace('.', "-"), local_ip().unwrap_or_else(|| "<this machine's address>".into()));
    Ok(())
}

fn local_ip() -> Option<String> {
    let o = run("ip", &["-4", "-o", "route", "get", "1.1.1.1"]).ok()?;
    let mut it = o.split_whitespace();
    while let Some(w) = it.next() {
        if w == "src" {
            return it.next().map(|s| s.to_string());
        }
    }
    None
}

/// VeloGuard's honeypot answers port 22 with a decoy (and blocks whoever
/// knocks) unless a real SSH server runs: after SSH starts or stops here,
/// it re-decides — otherwise the controller would reach the decoy and be
/// blocked as a prober.
fn honeypot_refresh() {
    let net = "/opt/veloguard/provision/veloguard-honeypot-net";
    if Path::new(net).exists() && run("systemctl", &["is-active", "veloguard-honeypot.service"]).map(|o| o.trim() == "active").unwrap_or(false) {
        let _ = run(net, &["up"]);
    }
}

fn leave() -> Res<()> {
    if !is_root() {
        return Err("run as root: sudo veloguard-fleet leave".into());
    }
    if role() != "device" {
        return Err("this machine isn't a fleet device".into());
    }
    for f in [SSHD_DROPIN, DEVICE_CA, SUDOERS] {
        let _ = std::fs::remove_file(f);
    }
    let _ = std::fs::remove_dir_all(PRINCIPALS_DIR);
    if let Ok(t) = std::fs::read_to_string(PORTS) {
        let kept: Vec<&str> = t.lines().filter(|l| !l.contains("# veloguard-fleet")).collect();
        let _ = std::fs::write(PORTS, kept.join("\n") + "\n");
        let _ = run("systemctl", &["reload", "veloguard-firewall"]);
    }
    let ours = Path::new(FLEET_DIR).join("sshd-ours");
    if ours.exists() {
        let _ = run("systemctl", &["disable", "--now", "sshd.service"]);
        let _ = std::fs::remove_file(&ours);
    } else {
        let _ = run("systemctl", &["reload", "sshd.service"]);
    }
    honeypot_refresh();
    let _ = std::fs::remove_file(ROLE);
    println!("left the fleet: no certificate logs in here any more");
    Ok(())
}

fn add(name: &str, host: &str, port: u16, user: &str, want_fp: Option<String>) -> Res<()> {
    if role() != "controller" {
        return Err("only the controller adds devices (sudo veloguard-fleet init)".into());
    }
    if !name_ok(name) || !host_ok(host) || !user_ok(user) {
        return Err("name: lowercase letters, digits, '-'; host: a name or address; user: an account name".into());
    }
    let scan = run("ssh-keyscan", &["-T", "5", "-p", &port.to_string(), "-t", "ed25519", host])?;
    let line = scan.lines().find(|l| l.contains("ssh-ed25519")).ok_or(format!("{host} didn't answer on SSH"))?;
    let key: Vec<&str> = line.split_whitespace().collect();
    let entry = format!("{name} {} {}", key[1], key[2]);
    // its fingerprint, computed by ssh-keygen from the key we got
    let tmp = std::env::temp_dir().join(format!("vg-fleet-{}.pub", std::process::id()));
    std::fs::write(&tmp, format!("{} {}\n", key[1], key[2])).map_err(|e| e.to_string())?;
    let fp = run("ssh-keygen", &["-lf", &tmp.to_string_lossy()]);
    let _ = std::fs::remove_file(&tmp);
    let fp = fp?.split_whitespace().nth(1).unwrap_or("").to_string();
    match want_fp {
        Some(w) if w == fp => {}
        Some(w) => return Err(format!("{host}'s host key is {fp}, not {w} — someone may be in between; not added")),
        None => {
            eprint!("{host}'s host key is {fp}. Is that what its join printed? [y/N] ");
            let _ = std::io::stderr().flush();
            let mut a = String::new();
            std::io::stdin().lock().read_line(&mut a).map_err(|e| e.to_string())?;
            if !a.trim().eq_ignore_ascii_case("y") {
                return Err("not added".into());
            }
        }
    }
    let dir = fleet_home()?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let kh = dir.join("known_hosts");
    let old = std::fs::read_to_string(&kh).unwrap_or_default();
    let mut lines: Vec<String> = old.lines().filter(|l| !l.starts_with(&format!("{name} "))).map(|s| s.to_string()).collect();
    lines.push(entry);
    std::fs::write(&kh, lines.join("\n") + "\n").map_err(|e| e.to_string())?;
    let mut d = devices()?;
    d.insert(name.to_string(), Device { host: host.to_string(), port, user: user.to_string(), fingerprint: fp });
    save_devices(&d)?;
    println!("added {name} ({user}@{host})");
    Ok(())
}

fn cert_fresh() -> bool {
    let Ok((_, cert)) = key_paths() else { return false };
    let Ok(out) = run("ssh-keygen", &["-Lf", &cert.to_string_lossy()]) else { return false };
    // "Valid: from 2026-12-30T10:00:00 to 2026-12-30T22:00:00"
    let to = out.lines().find_map(|l| l.trim().strip_prefix("Valid: from ").and_then(|r| r.split(" to ").nth(1)).map(|s| s.trim().to_string()));
    let Some(to) = to else { return false };
    let now = run("date", &["+%Y-%m-%dT%H:%M:%S"]).unwrap_or_default();
    now.trim() < to.as_str()
}

fn ssh_args(name: &str, d: &Device) -> Res<Vec<String>> {
    let (key, cert) = key_paths()?;
    let kh = fleet_home()?.join("known_hosts");
    Ok(vec![
        "-F".into(), "/dev/null".into(),
        "-i".into(), key.to_string_lossy().into(),
        "-o".into(), format!("CertificateFile={}", cert.display()),
        "-o".into(), "IdentitiesOnly=yes".into(),
        "-o".into(), format!("UserKnownHostsFile={}", kh.display()),
        "-o".into(), "StrictHostKeyChecking=yes".into(),
        "-o".into(), format!("HostKeyAlias={name}"),
        "-o".into(), "ConnectTimeout=8".into(),
        "-p".into(), d.port.to_string(),
        "-l".into(), d.user.clone(),
        d.host.clone(),
    ])
}

fn ensure_cert() -> Res<()> {
    if cert_fresh() {
        return Ok(());
    }
    eprintln!("your operator certificate has expired — a fresh one (sudo):");
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let ok = Command::new("sudo").arg(me).arg("renew").status().map(|s| s.success()).unwrap_or(false);
    if ok { Ok(()) } else { Err("no fresh certificate".into()) }
}

fn targets(which: &str) -> Res<Vec<(String, Device)>> {
    let d = devices()?;
    if which == "all" {
        if d.is_empty() {
            return Err("no devices yet (veloguard-fleet add)".into());
        }
        return Ok(d.into_iter().collect());
    }
    d.get(which).map(|x| vec![(which.to_string(), x.clone())]).ok_or(format!("no device '{which}' (veloguard-fleet list)"))
}

/// What the device's shell runs. ssh hands the remote shell ONE string, so
/// several words are quoted one by one (they arrive as exactly those
/// arguments); a single word is a shell line of its own, as with plain ssh
/// (`run all -- 'df -h | grep /home'`).
fn remote_line(cmd: &[String]) -> String {
    if cmd.len() == 1 {
        return cmd[0].clone();
    }
    cmd.iter()
        .map(|a| {
            if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@%+,".contains(c)) {
                a.clone()
            } else {
                format!("'{}'", a.replace('\'', "'\\''"))
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn remote(which: &str, cmd: &[String], batch: bool) -> Res<bool> {
    ensure_cert()?;
    let t = targets(which)?;
    let many = t.len() > 1;
    let handles: Vec<_> = t
        .into_iter()
        .map(|(name, d)| {
            let mut args = ssh_args(&name, &d).unwrap_or_default();
            if batch {
                args.insert(0, "BatchMode=yes".into());
                args.insert(0, "-o".into());
            }
            args.push("--".into());
            args.push(remote_line(cmd));
            std::thread::spawn(move || {
                let out = Command::new("ssh").args(&args).output();
                (name, out)
            })
        })
        .collect();
    let mut all_ok = true;
    for h in handles {
        let (name, out) = h.join().map_err(|_| "a thread failed")?;
        match out {
            Ok(o) => {
                let ok = o.status.success();
                all_ok &= ok;
                for l in String::from_utf8_lossy(&o.stdout).lines() {
                    if many { println!("{name}: {l}") } else { println!("{l}") }
                }
                for l in String::from_utf8_lossy(&o.stderr).lines() {
                    eprintln!("{name}: {l}");
                }
                if many && !ok {
                    eprintln!("{name}: exit {}", o.status.code().unwrap_or(-1));
                }
            }
            Err(e) => {
                all_ok = false;
                eprintln!("{name}: {e}");
            }
        }
    }
    Ok(all_ok)
}

fn usage() -> ExitCode {
    eprintln!("usage: veloguard-fleet init | join-info | add NAME HOST [--port N] [--user U] [--fingerprint FP] | list | status |");
    eprintln!("       run NAME|all -- CMD… | shell NAME | update NAME|all | renew | remove NAME | join 'CA-LINE' [--user U] | leave");
    ExitCode::from(2)
}

fn main() -> ExitCode {
    // a reader that goes away (`… | head -1`) ends us quietly, as for any tool
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        if p.payload().downcast_ref::<String>().is_some_and(|m| m.starts_with("failed printing to std")) { std::process::exit(141); }
        usual(p);
    }));
    let args: Vec<String> = std::env::args().skip(1).collect();
    // options may come anywhere before "--"; what follows "--" is the remote command
    let (head, tail): (&[String], Option<&[String]>) = match args.iter().position(|a| a == "--") {
        Some(i) => (&args[..i], Some(&args[i + 1..])),
        None => (&args[..], None),
    };
    let opt = |f: &str| head.iter().position(|a| a == f).and_then(|i| head.get(i + 1)).cloned();
    let mut pos: Vec<String> = Vec::new();
    let mut i = 0;
    while i < head.len() {
        if ["--user", "--port", "--fingerprint"].contains(&head[i].as_str()) {
            i += 2;
            continue;
        }
        pos.push(head[i].clone());
        i += 1;
    }
    let r: Res<bool> = match pos.first().map(|s| s.as_str()) {
        Some("init") => init().map(|_| true),
        Some("renew") => {
            if !is_root() {
                Err("run as root: sudo veloguard-fleet renew".into())
            } else if role() != "controller" {
                Err("not the controller".into())
            } else {
                operator().and_then(|(u, _)| key_paths().and_then(|(k, _)| sign(&u, &k))).map(|_| {
                    println!("a fresh operator certificate, good for 12 hours");
                    true
                })
            }
        }
        Some("join-info") => ca_pub().map(|l| {
            println!("on each device:  sudo veloguard-fleet join '{l}'");
            true
        }),
        Some("join") => match pos.get(1) {
            Some(l) => join(l, opt("--user")).map(|_| true),
            None => return usage(),
        },
        Some("leave") => leave().map(|_| true),
        Some("add") => match (pos.get(1), pos.get(2)) {
            (Some(n), Some(h)) => {
                let u = opt("--user").or_else(|| operator().ok().map(|x| x.0)).unwrap_or_default();
                let port = match opt("--port").map(|p| p.parse::<u16>()) {
                    Some(Ok(p)) if p > 0 => p,
                    Some(_) => return usage(),
                    None => 22,
                };
                add(n, h, port, &u, opt("--fingerprint")).map(|_| true)
            }
            _ => return usage(),
        },
        Some("remove") => match pos.get(1) {
            Some(n) => devices().and_then(|mut d| {
                if d.remove(n).is_none() {
                    return Err(format!("no device '{n}'"));
                }
                save_devices(&d).map(|_| {
                    println!("removed {n}");
                    true
                })
            }),
            None => return usage(),
        },
        Some("list") => devices().map(|d| {
            if d.is_empty() {
                println!("no devices yet — on a device: sudo veloguard-fleet join '…' (veloguard-fleet join-info)");
            }
            for (n, x) in d {
                println!("{n:<20} {}@{}:{}  {}", x.user, x.host, x.port, x.fingerprint);
            }
            true
        }),
        Some("status") => remote("all", &["sh".into(), "-c".into(), "echo \"$(uname -n): $(uptime -p 2>/dev/null || true), VeloGuard $(cut -d\\  -f1 /opt/veloguard/VERSION 2>/dev/null)\"".into()], true),
        Some("run") => {
            let Some(t) = pos.get(1) else { return usage() };
            let cmd: Vec<String> = match tail {
                Some(t) => t.to_vec(),
                None => pos.get(2..).map(|x| x.to_vec()).unwrap_or_default(),
            };
            if cmd.is_empty() {
                return usage();
            }
            remote(t, &cmd, true)
        }
        Some("update") => match pos.get(1) {
            Some(t) => remote(t, &["sudo".into(), "-n".into(), "/usr/local/bin/veloguard-update".into()], true),
            None => return usage(),
        },
        Some("shell") => match pos.get(1) {
            Some(n) => (|| -> Res<bool> {
                ensure_cert()?;
                let t = targets(n)?;
                let (name, d) = &t[0];
                let st = Command::new("ssh").args(ssh_args(name, d)?).status().map_err(|e| e.to_string())?;
                Ok(st.success())
            })(),
            None => return usage(),
        },
        _ => return usage(),
    };
    match r {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(e) => {
            eprintln!("veloguard-fleet: {e}");
            ExitCode::from(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_values_get_through() {
        assert!(name_ok("pi-kitchen") && !name_ok("Pi") && !name_ok("a b") && !name_ok("x;y"));
        assert!(user_ok("ivelin") && !user_ok("root") && !user_ok("-x") && !user_ok("a$b"));
        assert!(host_ok("192.168.1.20") && host_ok("pi.local") && host_ok("[fe80::1]") && !host_ok("-oProxyCommand=x") && !host_ok("a b"));
    }

    #[test]
    fn words_arrive_as_themselves() {
        let v = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(remote_line(&v(&["df -h | grep /home"])), "df -h | grep /home");
        assert_eq!(remote_line(&v(&["sh", "-c", "echo \"$HOME\"; id"])), "sh -c 'echo \"$HOME\"; id'");
        assert_eq!(remote_line(&v(&["echo", "it's"])), "echo 'it'\\''s'");
        assert_eq!(remote_line(&v(&["ls", ""])), "ls ''");
    }

    #[test]
    fn the_controllers_line_is_one_ed25519_key() {
        let k = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIKl9cJ3mJx7k1Q0aR3e4f5g6h7i8j9k0l1m2n3o4p5q6 veloguard-fleet-ca@laptop";
        assert!(ca_line_ok(k));
        assert!(!ca_line_ok("ssh-rsa AAAAB3NzaC1yc2E short"));
        assert!(!ca_line_ok(&format!("{k}\nssh-ed25519 AAAA evil")));
        assert!(!ca_line_ok("command=\"sh\" ssh-ed25519 AAAA"));
    }
}
