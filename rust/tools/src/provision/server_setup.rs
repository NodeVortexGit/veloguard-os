//! veloguard-server-setup — the first start of a server card (the Raspberry
//! Pi's image, iso/build-pi.sh): there is no installer, so what an installer
//! asks comes from veloguard.txt on the card's boot partition, which any
//! computer can edit. Run by veloguard-server-setup.service, on the screen,
//! until it has succeeded once (/var/lib/veloguard/server-ready).
//!
//! What happened is written beside veloguard.txt, to veloguard-status.txt —
//! often the only thing a machine without a screen can say — and the passwords
//! in veloguard.txt are emptied. A step that fails is said and the rest goes on;
//! without settings it can use or an account there is no "ready", and the next
//! start tries again.
use std::collections::BTreeMap;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use crate::{cmd, files, util};

const CONF: &str = "/boot/veloguard.txt";
const STATUS: &str = "/boot/veloguard-status.txt";
const ISSUE: &str = "/etc/issue.d/40-veloguard-server.issue";
const STATE: &str = "/var/lib/veloguard";
const READY: &str = "/var/lib/veloguard/server-ready";
/// The card has its id: a second try keeps it.
const CARD: &str = "/var/lib/veloguard/server-card";
const PORTS: &str = "/etc/veloguard/open-ports";
const WIFI: &str = "/etc/NetworkManager/system-connections/veloguard-wifi.nmconnection";
const REGDOM: &str = "/etc/conf.d/wireless-regdom";
const SSHD: &str = "# VeloGuardOS server (veloguard-server-setup): SSH takes keys only, never a password\n\
                    PubkeyAuthentication yes\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nPermitRootLogin no\n";

/// veloguard.txt's keys and what each is when left empty.
const KEYS: [(&str, &str); 13] = [
    ("name", "veloguard-pi"), ("user", ""), ("password", ""), ("ssh_key", ""), ("fleet", ""), ("wifi", ""), ("wifi_password", ""),
    ("country", ""), ("language", "en_US.UTF-8"), ("keyboard", "us"), ("timezone", "UTC"), ("agents", "none"), ("home_assistant", "no"),
];
const SECRETS: [&str; 2] = ["password", "wifi_password"];
const AGENTS: [&str; 5] = ["claude-code", "codex", "kimi", "hermes", "openclaw"];

#[derive(Default)]
struct Settings {
    values: BTreeMap<&'static str, String>,
    ssh_keys: Vec<String>,
    /// keys we don't know, and lines that aren't `key = value` — by name or
    /// number only: a mistyped line may hold a password
    unknown: Vec<String>,
}

impl Settings {
    fn get(&self, key: &str) -> &str {
        let default = || KEYS.iter().find(|k| k.0 == key).map_or("", |k| k.1);
        self.values.get(key).map(String::as_str).filter(|v| !v.is_empty()).unwrap_or_else(default)
    }
}

/// A line's key and value: the value is everything after the first `=`.
fn line(l: &str) -> Option<(&str, &str)> {
    let l = l.trim_start_matches('\u{feff}').trim();
    if l.starts_with('#') { return None; }
    l.split_once('=').map(|(k, v)| (k.trim(), v.trim()))
}

fn parse(text: &str) -> Settings {
    let mut s = Settings::default();
    for (n, l) in text.lines().enumerate() {
        match line(l) {
            Some((key, value)) => match KEYS.iter().find(|k| k.0 == key) {
                Some(("ssh_key", _)) => s.ssh_keys.extend((!value.is_empty()).then(|| value.to_string())),
                Some((key, _)) => { s.values.insert(key, value.into()); }
                None => s.unknown.push(format!("'{}'", key.chars().take(30).collect::<String>())),
            },
            None => {
                let l = l.trim_start_matches('\u{feff}').trim();
                if !l.is_empty() && !l.starts_with('#') { s.unknown.push(format!("line {}", n + 1)); }
            }
        }
    }
    s
}

/// veloguard.txt with the passwords taken out; everything else byte for byte.
fn erased(text: &str) -> String {
    text.split_inclusive('\n').map(|l| {
        let end = &l[l.trim_end_matches(['\r', '\n']).len()..];
        let bom = if l.starts_with('\u{feff}') { "\u{feff}" } else { "" };
        match line(l) {
            Some((key, _)) if SECRETS.contains(&key) => format!("{bom}{key} ={end}"),
            _ => l.to_string(),
        }
    }).collect()
}

// --- the installer's rules (rust/installer/src/config.rs validate) -------------

fn word(s: &str, max: usize, extra: &str) -> bool {
    !s.is_empty() && s.len() <= max && s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

fn name_ok(n: &str) -> bool { word(n, 63, "-") && !n.starts_with('-') && !n.ends_with('-') }

fn user_ok(n: &str) -> bool {
    n.len() <= 32 && n.starts_with(|c: char| c.is_ascii_lowercase() || c == '_')
        && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-') && !["root", "veloguard"].contains(&n)
}

/// At least 4 characters, or a hash as `openssl passwd -6` prints it.
fn password_ok(p: &str) -> bool { (p.len() >= 4 || p.starts_with('$')) && !p.contains([':', '\n', '\r']) }

/// A public key on one line, as ~/.ssh/id_*.pub has it.
fn ssh_key_ok(k: &str) -> bool {
    const TYPES: [&str; 7] = ["ssh-ed25519", "ssh-rsa", "ecdsa-sha2-nistp256", "ecdsa-sha2-nistp384", "ecdsa-sha2-nistp521",
                              "sk-ssh-ed25519@openssh.com", "sk-ecdsa-sha2-nistp256@openssh.com"];
    let mut words = k.split_whitespace();
    !k.chars().any(char::is_control) && words.next().is_some_and(|t| TYPES.contains(&t))
        && words.next().is_some_and(|b| b.len() >= 40 && b.starts_with("AAAA") && word(b, 8192, "+/="))
}

/// The controller's line out of what `veloguard-fleet join-info` printed, pasted whole or not.
fn fleet_line(pasted: &str) -> Option<&str> {
    let line = pasted[pasted.find("ssh-ed25519 ")?..].trim_end_matches(['\'', '"', ' ']);
    ssh_key_ok(line).then_some(line)
}

fn wifi_password_ok(p: &str) -> bool { p.is_empty() || (8..=63).contains(&p.len()) || (p.len() == 64 && p.bytes().all(|b| b.is_ascii_hexdigit())) }

/// A value in a GKeyFile.
fn escaped(v: &str) -> String {
    let v = v.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "\\r").replace('\t', "\\t");
    match v.strip_prefix(' ') { Some(rest) => format!("\\s{rest}"), None => v }
}

/// NetworkManager's profile. The SSID as a list of bytes: any name works.
fn keyfile(ssid: &str, password: &str) -> String {
    let bytes: String = ssid.bytes().map(|b| format!("{b};")).collect();
    let security = if password.is_empty() { String::new() } else { format!("[wifi-security]\nkey-mgmt=wpa-psk\npsk={}\n\n", escaped(password)) };
    format!("[connection]\nid=veloguard-wifi\ntype=wifi\n\n[wifi]\nmode=infrastructure\nssid={bytes}\n\n{security}[ipv4]\nmethod=auto\n\n[ipv6]\nmethod=auto\n")
}

/// cmdline.txt or fstab, pointed at the disk's new id; None when it didn't name the old one.
fn retargeted(text: &str, old: u32, new: u32) -> Option<String> {
    let from = format!("PARTUUID={old:08x}-");
    text.contains(&from).then(|| text.replace(&from, &format!("PARTUUID={new:08x}-")))
}

fn new_id(old: u32) -> std::io::Result<u32> {
    let mut b = [0u8; 4];
    loop {
        std::io::Read::read_exact(&mut std::fs::File::open("/dev/urandom")?, &mut b)?;
        let id = u32::from_ne_bytes(b);
        if id != 0 && id != old { return Ok(id); }
    }
}

/// The first address in `ip -o addr show scope global` that isn't a container's, IPv4 first.
fn address(ip: &str) -> Option<String> {
    let mine = ip.lines().filter(|l| !l.split_whitespace().nth(1).is_some_and(|d| ["docker", "br-", "veth"].iter().any(|p| d.starts_with(p))));
    let of = |family: &str| mine.clone().find_map(|l| {
        let mut words = l.split_whitespace().skip_while(|w| *w != family);
        words.nth(1).map(|a| a.split('/').next().unwrap_or(a).to_string())
    });
    of("inet").or_else(|| of("inet6"))
}

/// Written beside, then moved over it. The boot partition is FAT: no modes to
/// set there (util::write_atomic's chmod is refused).
fn write_fat(path: &Path, text: &str) -> std::io::Result<()> {
    let new = path.with_extension("new");
    let mut f = std::fs::File::create(&new)?;
    f.write_all(text.as_bytes())?;
    f.sync_all()?;
    std::fs::rename(&new, path)?;
    std::fs::File::open(path.parent().unwrap_or(Path::new("/")))?.sync_all()
}

// --- the steps ------------------------------------------------------------------

struct Setup {
    /// "/" but in the tests
    root: PathBuf,
    lines: Vec<String>,
    name: String,
    user: String,
    address: String,
}

impl Setup {
    fn new(root: impl Into<PathBuf>) -> Setup {
        Setup { root: root.into(), lines: Vec::new(), name: "veloguard-pi".into(), user: String::new(), address: String::new() }
    }

    fn p(&self, path: &str) -> PathBuf { self.root.join(path.trim_start_matches('/')) }

    /// On the screen, and (standard error) in the journal.
    fn say(&self, text: &str) {
        println!("{text}");
        if !std::io::IsTerminal::is_terminal(&std::io::stderr()) { eprintln!("{text}"); }
    }

    fn report(&mut self, kind: &str, text: &str) {
        let line = format!("{kind:<7}{text}");
        self.say(&line);
        self.lines.push(line);
    }
    fn ok(&mut self, text: &str) { self.report("ok", text) }
    fn warn(&mut self, text: &str) { self.report("warn", text) }
    fn failed(&mut self, text: &str) { self.report("FAILED", text) }
    /// ok when it did, else warn with the second text.
    fn check(&mut self, done: bool, yes: &str, no: &str) { if done { self.ok(yes) } else { self.warn(no) } }

    fn write(&mut self, path: &str, text: &str, mode: u32) -> bool {
        let done = util::write_atomic(&self.p(path), text, mode);
        if let Err(e) = &done { self.warn(&format!("{path}: {e}")); }
        done.is_ok()
    }

    /// 0 when everything that must be there is.
    fn run(&mut self) -> i32 {
        let _ = std::fs::create_dir_all(self.p(STATE));
        self.card();
        let text = files::read(self.p(CONF));
        let mut s = parse(&text);
        for u in &s.unknown.clone() { self.warn(&format!("veloguard.txt: {u} isn't something I know — left alone")); }
        if !self.settings(&mut s) { return self.finish(false); }
        self.identity(&s);
        if !self.account(&s) { return self.finish(false); }
        self.wifi(&s);
        self.network();
        self.ssh(&s);
        self.keyring();
        self.services(&s);
        let sealed = cmd::ok(&["veloguard", "integrity", "update"]);
        self.check(sealed, "integrity: the guard's files are sealed as they are now", "integrity: no baseline yet — the first check takes one");
        self.finish(true)
    }

    /// The root partition fills the disk, and the disk gets an id of its own:
    /// two cards from one image in one Pi would confuse the kernel.
    fn card(&mut self) {
        let part = cmd::out(&["findmnt", "-n", "-o", "SOURCE", "/"]);
        let name = crate::base(&part).to_string();
        let number = files::read(self.p(&format!("/sys/class/block/{name}/partition"))).trim().to_string();
        let disk = cmd::out(&["lsblk", "-n", "-d", "-o", "PKNAME", &part]).trim().to_string();
        if number.is_empty() || disk.is_empty() {
            return self.warn("card: can't tell which disk this is — left as it is");
        }
        let disk = format!("/dev/{disk}");
        let grown = cmd::feed(&["sfdisk", "--no-reread", "--force", "-N", &number, &disk], b", +\n").0 == 0
            && cmd::ok(&["partx", "-u", &disk]) && cmd::ok(&["resize2fs", &part]);
        self.check(grown, "card: the system fills it", "card: couldn't grow the system to fill it");
        if self.p(CARD).exists() { return; }
        match self.own_id(&disk) {
            Ok(()) => { let _ = std::fs::write(self.p(CARD), "has an id of its own\n"); self.ok("card: an id of its own"); }
            Err(e) => self.warn(&format!("card: keeps the image's id ({e})")),
        }
        cmd::ok(&["udevadm", "settle"]);
    }

    fn own_id(&mut self, disk: &str) -> Result<(), String> {
        let old = cmd::out(&["sfdisk", "--disk-id", disk]);
        let old = old.trim().strip_prefix("0x").and_then(|h| u32::from_str_radix(h, 16).ok()).ok_or("its id can't be read")?;
        let new = new_id(old).map_err(|e| e.to_string())?;
        let (cmdline, fstab) = (self.p("/boot/cmdline.txt"), self.p("/etc/fstab"));
        let (was_cmdline, was_fstab) = (files::read(&cmdline), files::read(&fstab));
        let (Some(now_cmdline), Some(now_fstab)) = (retargeted(&was_cmdline, old, new), retargeted(&was_fstab, old, new)) else {
            return Err("cmdline.txt or fstab names something else".into());
        };
        let set = |id: u32| cmd::ok(&["sfdisk", "--no-reread", "--force", "--disk-id", disk, &format!("0x{id:08x}")]);
        if !set(new) { return Err("sfdisk couldn't write it".into()); }
        let written = write_fat(&cmdline, &now_cmdline).and_then(|()| util::write_atomic(&fstab, &now_fstab, 0o644));
        written.map_err(|e| {
            set(old);
            let _ = write_fat(&cmdline, &was_cmdline);
            e.to_string()
        })
    }

    /// Checked by the installer's rules; a user name or password that is missing
    /// or wrong is asked for here. False: nobody could say.
    fn settings(&mut self, s: &mut Settings) -> bool {
        // the keyboard first: what is typed below goes through it
        let keyboard = s.get("keyboard").to_string();
        if !word(&keyboard, 40, "-_.") || !cmd::ok(&["loadkeys", "--parse", &keyboard]) {
            self.warn(&format!("keyboard: there is no layout '{keyboard}' — us instead"));
            s.values.insert("keyboard", "us".into());
        }
        cmd::ok(&["loadkeys", s.get("keyboard")]);
        let tz = s.get("timezone").to_string();
        let checks = [
            ("name", name_ok(s.get("name")), "letters, digits and '-'", "veloguard-pi"),
            ("language", ["en_US.UTF-8", "bg_BG.UTF-8", "ja_JP.UTF-8"].contains(&s.get("language")), "en_US.UTF-8, bg_BG.UTF-8 or ja_JP.UTF-8", "en_US.UTF-8"),
            ("timezone", word(&tz, 64, "/_-+") && !tz.contains("..") && self.p(&format!("/usr/share/zoneinfo/{tz}")).is_file(), "e.g. Europe/Sofia", "UTC"),
        ];
        for (key, good, what, instead) in checks {
            if !good {
                self.warn(&format!("{key}: not usable ({what}) — {instead} instead"));
                s.values.insert(key, instead.into());
            }
        }
        // an account of the system's own is nobody's to take over
        let free = |u: &str| user_ok(u) && files::account(u).is_none_or(|a| a.uid >= 1000);
        if !free(s.get("user")) || !password_ok(s.get("password")) {
            self.warn("veloguard.txt: user or password is missing or not usable — asking on the screen");
            self.status("waiting at the screen for a user name and password (or fill them into veloguard.txt and restart)");
        }
        while !free(s.get("user")) {
            self.say("User name (lowercase letters, digits, - _; not root):");
            let Some(user) = files::ask("") else { break };
            s.values.insert("user", user.trim().into());
        }
        while free(s.get("user")) && !password_ok(s.get("password")) {
            self.say("Password (at least 4 characters, no ':'), then once more:");
            let ask = |prompt| cmd::get(&["systemd-ask-password", "--timeout=0", prompt]);
            let ((first, a), (second, b)) = (ask("Password:"), ask("Again:"));
            if first != 0 || second != 0 { break; }
            if a == b { s.values.insert("password", a); } else { self.say("They differ."); }
        }
        let good = free(s.get("user")) && password_ok(s.get("password"));
        if !good { self.failed("account: no usable user name and password — fill them into veloguard.txt and restart"); }
        (self.name, self.user) = (s.get("name").into(), s.get("user").into());
        good
    }

    fn identity(&mut self, s: &Settings) {
        let name = self.name.clone();
        let named = self.write("/etc/hostname", &format!("{name}\n"), 0o644)
            && self.write("/etc/hosts", &format!("127.0.0.1\tlocalhost\n::1\t\tlocalhost\n127.0.1.1\t{name}.localdomain\t{name}\n"), 0o644)
            && std::fs::write(self.p("/proc/sys/kernel/hostname"), &name).is_ok();
        self.check(named, &format!("name: {name} ({name}.local)"), "name: not set");
        let target = self.p("/opt/veloguard/bin/veloguard-target").to_string_lossy().into_owned();
        let spoken = cmd::ok(&[&target, "language", s.get("language")]);
        self.check(spoken, &format!("language: {}", s.get("language")), "language: not set");
        let keyed = self.write("/etc/vconsole.conf", &format!("KEYMAP={}\n", s.get("keyboard")), 0o644);
        cmd::ok(&["systemctl", "restart", "systemd-vconsole-setup.service"]);
        self.check(keyed, &format!("keyboard: {}", s.get("keyboard")), "keyboard: not set");
        let local = self.p("/etc/localtime");
        let _ = std::fs::remove_file(&local);
        let zoned = std::os::unix::fs::symlink(format!("/usr/share/zoneinfo/{}", s.get("timezone")), &local).is_ok();
        self.check(zoned, &format!("timezone: {}", s.get("timezone")), "timezone: not set");
    }

    /// An account that exists is kept, its password set again (a second try).
    fn account(&mut self, s: &Settings) -> bool {
        let user = self.user.clone();
        if files::account(&user).is_none() && !cmd::ok(&["useradd", "-m", "-G", "users,wheel", "-s", "/bin/bash", &user]) {
            self.failed(&format!("account: {user} couldn't be made"));
            return false;
        }
        // on standard input: never on a command line, never in a log
        let password = s.get("password");
        let how: &[&str] = if password.starts_with('$') { &["chpasswd", "-e"] } else { &["chpasswd"] };
        if cmd::feed(how, format!("{user}:{password}\n").as_bytes()).0 != 0 {
            self.failed(&format!("account: {user}'s password couldn't be set"));
            return false;
        }
        // its services (the agent, the guard's watch) run without a login
        let lingers = cmd::ok(&["loginctl", "enable-linger", &user]);
        self.check(lingers, &format!("account: {user} (sudo)"), &format!("account: {user}; its services wait for a login"));
        true
    }

    fn wifi(&mut self, s: &Settings) {
        let country = s.get("country").to_ascii_uppercase();
        if country.len() == 2 && country.bytes().all(|b| b.is_ascii_uppercase()) {
            let others: String = files::read(self.p(REGDOM)).lines().filter(|l| !l.starts_with("WIRELESS_REGDOM=")).map(|l| format!("{l}\n")).collect();
            self.write(REGDOM, &format!("{others}WIRELESS_REGDOM=\"{country}\"\n"), 0o644);
            cmd::ok(&["iw", "reg", "set", &country]);
        } else if !country.is_empty() {
            self.warn("country: two letters, e.g. BG — not set");
        }
        let (ssid, password) = (s.get("wifi"), s.get("wifi_password"));
        if ssid.is_empty() { return; }
        if ssid.len() > 32 || !wifi_password_ok(password) {
            return self.warn("Wi-Fi: not set — a name is up to 32 bytes, a password 8 to 63 characters");
        }
        if !self.write(WIFI, &keyfile(ssid, password), 0o600) { return; }
        // the owner typed it in: trusted, as veloguard-wifi-trust records it — before
        // it comes up, so auto-protect never puts a VPN on it
        cmd::ok(&["veloguard", "net", "--ssid", ssid, "--security", if password.is_empty() { "open" } else { "WPA2" }, "--remember", "trusted"]);
        let list = format!("{STATE}/trusted-ssids");
        let mut trusted = files::read(self.p(&list));
        if !trusted.lines().any(|l| l == ssid) {
            trusted.push_str(&format!("{ssid}\n"));
            self.write(&list, &trusted, 0o644);
        }
        cmd::ok(&["nmcli", "radio", "wifi", "on"]);
        cmd::ok(&["nmcli", "connection", "reload"]);
        let up = cmd::ok(&["nmcli", "-w", "45", "connection", "up", "id", "veloguard-wifi"]);
        self.check(up, &format!("Wi-Fi: joined '{ssid}'"), &format!("Wi-Fi: couldn't join '{ssid}' yet (password? in range?) — it keeps trying"));
    }

    fn network(&mut self) {
        for second in 0..90 {
            if let Some(a) = address(&cmd::out(&["ip", "-o", "addr", "show", "scope", "global"])) {
                self.address = a;
                break;
            }
            if second == 0 { self.say("waiting for the network (up to 90 s)…"); }
            cmd::sleep(1.0);
        }
        let a = self.address.clone();
        self.check(!a.is_empty(), &format!("network: {a}"), "network: no address (cable? Wi-Fi?)");
    }

    /// Lines of /etc/veloguard/open-ports, once each.
    fn open(&mut self, ports: &[&str]) {
        let mut text = files::read(self.p(PORTS));
        if !text.is_empty() && !text.ends_with('\n') { text.push('\n'); }
        for port in ports {
            let has = text.lines().any(|l| l.split_whitespace().take(2).eq(port.split_whitespace()));
            if !has { text.push_str(&format!("{port}\n")); }
        }
        let opened = self.write(PORTS, &text, 0o644) && cmd::ok(&["systemctl", "reload", "veloguard-firewall.service"]);
        if !opened { self.warn(&format!("firewall: {} not opened", ports.join(", "))); }
    }

    fn ssh(&mut self, s: &Settings) {
        let made = cmd::ok(&["ssh-keygen", "-A"]);
        if !made { self.warn("SSH: no host keys"); }
        let (good, bad): (Vec<&String>, Vec<&String>) = s.ssh_keys.iter().partition(|k| ssh_key_ok(k));
        if !bad.is_empty() { self.warn(&format!("SSH: {} ssh_key line(s) aren't public keys — left out", bad.len())); }
        let mut reachable = false;
        if !good.is_empty() {
            reachable = self.authorize(&good);
            self.check(reachable, &format!("SSH: {} key(s) for {}", good.len(), self.user.clone()), "SSH: the key(s) couldn't be saved");
        }
        if !s.get("fleet").is_empty() {
            match fleet_line(s.get("fleet")) {
                Some(line) => {
                    let (rc, out) = cmd::both(&["veloguard-fleet", "join", line, "--user", &self.user]);
                    match out.lines().find(|l| l.starts_with("on the controller:")) {
                        Some(add) if rc == 0 => { reachable = true; self.ok(&format!("fleet: joined. {add}")); }
                        _ => self.warn(&format!("fleet: not joined ({})", out.lines().last().unwrap_or("no answer"))),
                    }
                }
                None => self.warn("fleet: that isn't the line veloguard-fleet join-info prints"),
            }
        }
        if !reachable {
            self.open(&["udp 5353"]);
            return self.warn("SSH: off (no ssh_key or fleet) — a screen and keyboard are the only way in");
        }
        let dropped = self.write("/etc/ssh/sshd_config.d/30-veloguard-server.conf", SSHD, 0o644);
        let on = dropped && cmd::ok(&["systemctl", "enable", "sshd.service"]) && cmd::ok(&["systemctl", "restart", "--no-block", "sshd.service"]);
        // after sshd is on: the honeypot then leaves port 22 to it
        self.open(&["tcp 22", "udp 5353"]);
        self.check(on, &format!("SSH: on (keys only) — ssh {}@{}.local", self.user, self.name), "SSH: sshd didn't start");
    }

    /// ~/.ssh/authorized_keys, written as the user (no link in a home leads root astray).
    fn authorize(&self, keys: &[&String]) -> bool {
        let Some(account) = files::account(&self.user) else { return false };
        let dir = self.p(&account.home).join(".ssh");
        let file = dir.join("authorized_keys");
        let mut all = files::read(&file);
        if !all.is_empty() && !all.ends_with('\n') { all.push('\n'); }
        for k in keys {
            if !all.lines().any(|l| l == *k) { all.push_str(&format!("{k}\n")); }
        }
        let (dir, file) = (dir.to_string_lossy().into_owned(), file.to_string_lossy().into_owned());
        let run = |argv: &[&str], input: &[u8]| cmd::feed(&[&["runuser", "-u", &self.user, "--"], argv].concat(), input).0 == 0;
        run(&["install", "-d", "-m", "700", &dir], b"") && run(&["install", "-m", "600", "/dev/null", &file], b"") && run(&["tee", &file], all.as_bytes())
    }

    fn keyring(&mut self) {
        self.say("making this machine's package keys (a minute or two)…");
        let made = cmd::ok(&["pacman-key", "--init"]) && cmd::ok(&["pacman-key", "--populate", "archlinuxarm"]);
        self.check(made, "packages: signatures can be checked", "packages: no keyring — later: sudo pacman-key --init && sudo pacman-key --populate archlinuxarm");
    }

    /// As the user, who has no session here: a clean environment.
    fn brain(&self, agent: &str) -> bool {
        let Some(account) = files::account(&self.user) else { return false };
        let env = [format!("HOME={}", account.home), format!("USER={}", self.user), format!("LOGNAME={}", self.user), "PATH=/usr/local/bin:/usr/bin".into()];
        let set = self.p("/usr/local/bin/veloguard-agent").to_string_lossy().into_owned();
        let mut argv = vec!["runuser", "-u", &self.user, "--", "env", "-i"];
        argv.extend(env.iter().map(String::as_str));
        argv.extend([&*set, "set", agent]);
        cmd::ok(&argv)
    }

    /// What the installer queues for the first online boot, and Home Assistant.
    fn services(&mut self, s: &Settings) {
        let asked: Vec<&str> = s.get("agents").split([' ', ',']).filter(|a| !a.is_empty() && *a != "none").collect();
        let (agents, unknown): (Vec<&str>, Vec<&str>) = asked.into_iter().partition(|a| AGENTS.contains(a));
        if !unknown.is_empty() { self.warn(&format!("agents: no such agent: {} (have: {})", unknown.join(" "), AGENTS.join(" "))); }
        let mut start = vec!["veloguard-sandbox-pending.service"];
        if !agents.is_empty() {
            let queue = self.p("/opt/veloguard/provision/install-agents.sh").to_string_lossy().into_owned();
            let queued = cmd::ok(&[&[&queue, "--queue-only", "--user", &self.user, "--prompt-b64", "none"], &agents[..]].concat());
            self.check(queued, &format!("agents: {} install once online", agents.join(" ")), "agents: not queued");
            if queued {
                start.push("veloguard-agents-pending.service");
                // no desktop to pick it on: the first one named is the guard's brain
                let brain = self.brain(agents[0]);
                self.check(brain, &format!("agents: the guard asks {}", agents[0]), "agents: the guard has no brain yet — later: veloguard-agent set <agent>");
            }
        }
        let marked = self.write(&format!("{STATE}/sandbox-pending"), "queued by the first start\n", 0o644)
            && cmd::ok(&["systemctl", "enable", "veloguard-sandbox-pending.service"]);
        self.check(marked, "sandbox images and virus database: once online", "sandbox: not queued");
        match s.get("home_assistant").to_ascii_lowercase().as_str() {
            "yes" => {
                self.open(&["tcp 8123"]);
                let on = cmd::ok(&["systemctl", "enable", "veloguard-home-assistant.service"]);
                self.check(on, &format!("Home Assistant: downloading — soon at http://{}.local:8123", self.name), "Home Assistant: not switched on");
                if on { start.push("veloguard-home-assistant.service"); }
            }
            "no" => {}
            _ => self.warn("home_assistant: yes or no — left off"),
        }
        // they weren't part of this boot
        cmd::ok(&["systemctl", "daemon-reload"]);
        for unit in start { cmd::ok(&["systemctl", "start", "--no-block", unit]); }
    }

    /// veloguard-status.txt, for Windows' Notepad too.
    fn status(&mut self, result: &str) {
        let address = if self.address.is_empty() { "none yet" } else { &self.address };
        let mut all = vec![format!("VeloGuardOS server, first start — {}", util::utc_date()), result.into(),
                           format!("name: {0} ({0}.local)   address: {address}", self.name), String::new()];
        all.extend(self.lines.iter().cloned());
        let text: String = all.iter().map(|l| format!("{l}\r\n")).collect();
        if let Err(e) = write_fat(&self.p(STATUS), &text) { self.say(&format!("{STATUS}: {e}")); }
    }

    fn finish(&mut self, ready: bool) -> i32 {
        // the new id may have let go of it
        if !cmd::ok(&["mountpoint", "-q", &self.p("/boot").to_string_lossy()]) { cmd::ok(&["mount", "/boot"]); }
        if ready {
            let text = files::read(self.p(CONF));
            if !text.is_empty() {
                let gone = write_fat(&self.p(CONF), &erased(&text)).is_ok();
                self.check(gone, "veloguard.txt: the passwords are erased", "veloguard.txt: erase the passwords yourself, it can't be written");
            }
            self.write(ISSUE, &format!("VeloGuardOS server: {}.local  \\4\n\n", self.name), 0o644);
            if !self.write(READY, "done\n", 0o644) { self.failed("the next start would do this again"); }
        }
        self.status(if ready { "Ready." } else { "NOT ready: see FAILED below. The next start tries again." });
        self.say(&format!("\nThis is also in {STATUS}."));
        i32::from(!ready)
    }
}

pub fn main(_: &[String]) -> i32 {
    if !cmd::is_root() {
        eprintln!("veloguard-server-setup: run as root");
        return 1;
    }
    let _ = std::fs::set_permissions(STATE, std::fs::Permissions::from_mode(0o711));
    Setup::new("/").run()
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIGb9KZ1mKd7oGvQ3m6m0x1ByBqk0m8m4Yf0m3o6pJfQy me@laptop";

    #[test]
    fn the_file_as_windows_saves_it() {
        let s = parse("\u{feff}name = pi\r\n# user = no\r\nuser=ann\r\npassword =  a#b=c d \r\nssh_key = one\r\nssh_key = two\r\nssh_key =\r\npasword = x\r\nhunter2\r\n\r\ntimezone =\r\n");
        assert_eq!([s.get("name"), s.get("user"), s.get("password"), s.get("timezone"), s.get("agents"), s.get("keyboard")],
                   ["pi", "ann", "a#b=c d", "UTC", "none", "us"]);
        assert_eq!(s.ssh_keys, ["one", "two"]);
        assert_eq!(s.unknown, ["'pasword'", "line 9"]);
    }

    #[test]
    fn only_the_passwords_go() {
        let before = "\u{feff}password = a=b\r\n# password = kept\r\nuser = ann\r\n wifi_password= x y \r\nwifi = w";
        assert_eq!(erased(before), "\u{feff}password =\r\n# password = kept\r\nuser = ann\r\nwifi_password =\r\nwifi = w");
    }

    #[test]
    fn nothing_odd_gets_through() {
        assert!(user_ok("ann") && !["", "root", "veloguard", "Ann", "1a", "a b", "a:b"].iter().any(|u| user_ok(u)));
        assert!(name_ok("veloguard-pi") && !["", "-a", "a-", "a.b", "a b"].iter().any(|n| name_ok(n)));
        assert!(password_ok("abcd") && password_ok("$6$x") && !["", "abc", "a:bcd", "ab\ncd"].iter().any(|p| password_ok(p)));
        assert!(ssh_key_ok(KEY) && !["", "ssh-ed25519", "ssh-dss AAAAB3NzaC1kc3MAAACBAPxxxxxxxxxxxxxxxxxxxxxxxxxxxx", "command=\"x\" ssh-rsa AAAA"].iter().any(|k| ssh_key_ok(k)));
        assert!(!ssh_key_ok(&format!("{KEY}\nssh-ed25519 AAAA")));
        assert!(wifi_password_ok("") && wifi_password_ok("12345678") && !wifi_password_ok("short") && !wifi_password_ok(&"x".repeat(64)));
        let ca = KEY.replace("me@laptop", "veloguard-fleet-ca@main");
        assert_eq!(fleet_line(&format!("on each device:  sudo veloguard-fleet join '{ca}'")), Some(ca.as_str()));
        assert_eq!(fleet_line(&ca), Some(ca.as_str()));
        assert_eq!(fleet_line("ssh-rsa AAAA"), None);
    }

    #[test]
    fn the_wifi_profile_takes_any_name() {
        let k = keyfile("Café; #1", " p\\a;ss #");
        assert!(k.contains("\nssid=67;97;102;195;169;59;32;35;49;\n"), "{k}");
        assert!(k.contains("\npsk=\\sp\\\\a;ss #\n"), "{k}");
        assert!(!keyfile("open", "").contains("wifi-security"));
    }

    #[test]
    fn a_new_id_in_cmdline_and_fstab() {
        let fstab = "PARTUUID=0000beef-02\t/\text4\nPARTUUID=0000beef-01\t/boot\tvfat\n";
        assert_eq!(retargeted(fstab, 0xbeef, 0x1234abcd).unwrap(), "PARTUUID=1234abcd-02\t/\text4\nPARTUUID=1234abcd-01\t/boot\tvfat\n");
        assert_eq!(retargeted("root=/dev/sda2", 0xbeef, 1), None);
        assert_ne!(new_id(1).unwrap(), 1);
    }

    #[test]
    fn the_address_to_tell() {
        let ip = "3: docker0    inet 172.17.0.1/16 brd x\n2: end0    inet6 fd00::2/64 scope global\n2: end0    inet 192.168.1.7/24 brd x";
        assert_eq!(address(ip), Some("192.168.1.7".into()));
        assert_eq!(address("2: end0 inet6 fd00::2/64 scope global"), Some("fd00::2".into()));
        assert_eq!(address("3: docker0    inet 172.17.0.1/16"), None);
    }

    #[test]
    fn the_status_reads_in_notepad() {
        let d = files::Temp::folder("vg-server-").unwrap();
        std::fs::create_dir(d.path().join("boot")).unwrap();
        let mut s = Setup::new(d.path());
        s.ok("card: fine");
        s.failed("account: none");
        s.status("NOT ready");
        let text = files::read(d.path().join("boot/veloguard-status.txt"));
        assert!(text.contains("\r\nNOT ready\r\nname: veloguard-pi (veloguard-pi.local)   address: none yet\r\n"), "{text}");
        assert!(text.ends_with("ok     card: fine\r\nFAILED account: none\r\n"), "{text}");
    }

    /// A card's tree and stand-ins for every program the steps call: each
    /// writes its arguments (and what it was fed) to `calls`.
    fn stand_ins(root: &Path, conf: &str) {
        let write = |path: &str, text: &str| {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, text).unwrap();
            p
        };
        write("boot/veloguard.txt", conf);
        write("boot/cmdline.txt", "root=PARTUUID=0000beef-02 rw\n");
        write("etc/fstab", "PARTUUID=0000beef-02\t/\text4\nPARTUUID=0000beef-01\t/boot\tvfat\n");
        write("etc/veloguard/open-ports", "# none yet\n");
        write("sys/class/block/mmcblk0p2/partition", "2\n");
        write("usr/share/zoneinfo/Europe/Sofia", "");
        write("proc/sys/kernel/hostname", "veloguard-pi\n");
        write("passwd", "root:x:0:0::/root:/bin/bash\n");
        let r = root.display();
        let stub = |path: &str, then: &str| {
            let name = path.rsplit('/').next().unwrap();
            let p = write(path, &format!("#!/bin/sh\necho \"{name} $*\" >> {r}/calls\n{then}\n"));
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        for name in ["sfdisk", "partx", "resize2fs", "udevadm", "loadkeys", "systemctl", "loginctl", "iw", "nmcli", "veloguard", "ssh-keygen", "pacman-key", "mountpoint", "mount"] {
            stub(&format!("bin/{name}"), "");
        }
        stub("opt/veloguard/bin/veloguard-target", "");
        stub("opt/veloguard/provision/install-agents.sh", "");
        stub("usr/local/bin/veloguard-agent", &format!("echo \"$HOME\" >> {r}/calls"));
        stub("bin/sfdisk", &format!("case \"$*\" in '--disk-id /dev/mmcblk0') echo 0x0000beef;; *' -N '*) cat >> {r}/calls;; esac"));
        stub("bin/findmnt", "echo /dev/mmcblk0p2");
        stub("bin/lsblk", "echo mmcblk0");
        stub("bin/getent", &format!("grep \"^$3:\" {r}/passwd"));
        stub("bin/useradd", &format!("for u; do :; done; echo \"$u:x:1000:1000::/home/$u:/bin/bash\" >> {r}/passwd"));
        stub("bin/chpasswd", &format!("cat > {r}/chpasswd"));
        stub("bin/runuser", "shift 3; exec \"$@\"");
        stub("bin/ip", "echo '2: end0    inet 192.168.1.7/24 brd 192.168.1.255 scope global'");
        stub("bin/veloguard-fleet", "echo 'on the controller:  veloguard-fleet add pi 192.168.1.7 --user ann'");
    }

    /// The steps, in a process of their own whose PATH finds the stand-ins first.
    fn first_start(test: &str, conf: &str) -> Option<(files::Temp, i32)> {
        if let Some(root) = std::env::var_os("VG_SETUP_TEST") {
            std::process::exit(Setup::new(root).run() + 40);
        }
        let d = files::Temp::folder("vg-server-").unwrap();
        stand_ins(d.path(), conf);
        let path = format!("{}:/usr/bin:/bin", d.path().join("bin").display());
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &format!("provision::server_setup::tests::{test}"), "--nocapture"])
            .env("VG_SETUP_TEST", d.path()).env("PATH", path).stdin(std::process::Stdio::null()).output().unwrap();
        let code = out.status.code().unwrap() - 40;
        assert!(code == 0 || code == 1, "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Some((d, code))
    }

    #[test]
    fn a_first_start_from_the_file() {
        let conf = format!("name = pi5\nuser = ann\npassword = se=cret #1\nssh_key = {KEY}\nssh_key = junk\nfleet = {}\nwifi = Home\nwifi_password = wifipass1\n\
                            country = bg\ntimezone = Europe/Sofia\nagents = hermes, nonsense\nhome_assistant = yes\n", KEY.replace("me@laptop", "veloguard-fleet-ca@main"));
        let Some((d, code)) = first_start("a_first_start_from_the_file", &conf) else { return };
        let read = |p: &str| files::read(d.path().join(p));
        let (status, calls) = (read("boot/veloguard-status.txt"), read("calls"));
        assert_eq!(code, 0, "{status}");
        assert!(status.contains("Ready.\r\n") && !status.contains("FAILED") && !status.contains("cret"), "{status}");
        assert!(status.contains("veloguard-fleet add pi 192.168.1.7 --user ann"), "{status}");
        assert_eq!(read("chpasswd"), "ann:se=cret #1\n");
        assert!(!calls.contains("cret") && !calls.contains("wifipass1"), "{calls}");
        for call in ["sfdisk --no-reread --force -N 2 /dev/mmcblk0\n, +\n", "resize2fs /dev/mmcblk0p2", "useradd -m -G users,wheel -s /bin/bash ann", "chpasswd \n",
                     "install-agents.sh --queue-only --user ann --prompt-b64 none hermes\n", "veloguard-agent set hermes\n/home/ann\n", "veloguard net --ssid Home --security WPA2 --remember trusted",
                     "pacman-key --populate archlinuxarm", "systemctl enable sshd.service", "systemctl start --no-block veloguard-home-assistant.service", "veloguard integrity update"] {
            assert!(calls.contains(call), "{call}: {calls}");
        }
        let fstab = read("etc/fstab");
        assert!(!fstab.contains("0000beef") && read("boot/cmdline.txt").contains(&fstab[..20]), "{fstab}");
        assert_eq!(read("etc/veloguard/open-ports"), "# none yet\ntcp 22\nudp 5353\ntcp 8123\n");
        assert_eq!(read("home/ann/.ssh/authorized_keys"), format!("{KEY}\n"));
        assert!(read("etc/ssh/sshd_config.d/30-veloguard-server.conf").contains("PasswordAuthentication no"));
        assert_eq!((read("etc/hostname"), read("var/lib/veloguard/trusted-ssids")), ("pi5\n".into(), "Home\n".into()));
        assert!(read("boot/veloguard.txt").contains("password =\nssh_key") && !read("boot/veloguard.txt").contains("wifipass1"));
        assert!(read("etc/conf.d/wireless-regdom").contains("WIRELESS_REGDOM=\"BG\""));
        assert_eq!(std::fs::read_link(d.path().join("etc/localtime")).unwrap(), Path::new("/usr/share/zoneinfo/Europe/Sofia"));
        assert!(d.path().join("var/lib/veloguard/server-ready").exists() && read("etc/issue.d/40-veloguard-server.issue").contains("pi5.local  \\4"));
    }

    #[test]
    fn nobody_to_ask_is_not_ready() {
        let Some((d, code)) = first_start("nobody_to_ask_is_not_ready", "user = root\nwifi_password = wifipass1\n") else { return };
        let read = |p: &str| files::read(d.path().join(p));
        assert_eq!(code, 1);
        assert!(read("boot/veloguard-status.txt").contains("FAILED account"));
        assert!(!d.path().join("var/lib/veloguard/server-ready").exists() && !read("calls").contains("useradd"));
        assert!(read("boot/veloguard.txt").contains("wifipass1"), "kept for the next try");
    }
}
