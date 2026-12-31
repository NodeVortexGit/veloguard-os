//! veloguard-vpn — manage the VPN exit (WireGuard profiles + Tor fallback).
//!
//! A real endpoint you control or trust: Proton VPN (its official app, or its
//! WireGuard configs) or your own WireGuard server — Proton is the one provider
//! VeloGuard supports. The guard's default profile is named "veloguard";
//! `connect <provider>` keeps that default pointing (by a symlink) at whichever
//! you used last, so the guard, netwatch auto-protect and the quick-settings
//! toggle all follow your choice.
//!
//!   veloguard-vpn import <wg.conf> [name]       # install a config (default name: veloguard)
//!   veloguard-vpn connect [name]                # bring <name> up + make it the default;
//!                                               #   refuses endpoint-less configs and rolls
//!                                               #   back a tunnel with no connectivity
//!   veloguard-vpn connect proton                # no WireGuard profile by that name? → the
//!                                               #   provider's OFFICIAL app does it, as you:
//!                                               #   sign in to the app once, and from then on
//!                                               #   every connect (menu, auto-protect on
//!                                               #   untrusted Wi-Fi) uses that signed-in app
//!   veloguard-vpn app proton install|open|installed
//!                                               # Proton's app + CLI, from Arch's repos
//!   veloguard-vpn disconnect                    # tear down ALL active WireGuard tunnels
//!                                               #   and the provider app's connection
//!   veloguard-vpn default <name>                # set the default without connecting
//!   veloguard-vpn url proton                    # where to get a config (for scripts/UI)
//!   veloguard-vpn proton                        # human hint for the same
//!   veloguard-vpn tor                           # install + enable the Tor fallback
//!   veloguard-vpn status
//!   (autoconnect [label] | drop-auto | active | mark-auto [label]: auto-protect's)
//!
//! Exit codes (the menu / GNOME extension branch on these):
//!   2 = no config for that profile (proton: and no Proton app either)
//!   3 = config has no Endpoint   4 = dead tunnel, rolled back
//!   5 = the provider's app needs you — sign in, or connect from the app itself
//!
//! Resolution: a named WireGuard profile /etc/wireguard/<name>.conf always wins
//! over an app of that name. The DEFAULT ("connect" with no name / the guard's
//! auto-protect) is whichever was connected last — an app, or the WireGuard
//! default; an app default falls back to the WireGuard default when the app
//! can't connect (no one logged in yet, not signed in). `default <name>` or
//! importing a new "veloguard" profile makes WireGuard the default again.
//!
//! The polkit rule lets wheel users run this as root WITHOUT a password: every
//! name, file and owner that comes from them is checked.
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use super::{install, merged, vpn_active};
use crate::{base, cmd, files, util};

/// Ok, or the exit code to leave with.
type Done = Result<(), i32>;

const LOCK: &str = "/run/veloguard-vpn.lock";
const PROTON_GUI: &str = "proton.vpn.app.gtk";
const GUI_RUNNING: &str = "desktop app is currently running";
const APP_USAGE: &str = "usage: veloguard-vpn app proton install|open|installed (Proton is the one provider app)";
const HELP: &str = "usage: veloguard-vpn import <wg.conf> [name] | connect [name] | disconnect |
       autoconnect [label] | drop-auto | active | mark-auto [label] |
       app proton install|open|installed |
       default <name> | url proton | tor | proton | status";

fn say(line: &str) { cmd::say("veloguard-vpn", line); }
fn warn(line: &str) { cmd::warn("veloguard-vpn", line); }

/// `argv…`, through sudo unless we're root already.
fn privileged(argv: &[&str]) -> i32 { cmd::run(&cmd::as_root(argv)) }

fn need(argv: &[&str]) -> Done {
    match privileged(argv) { 0 => Ok(()), rc => Err(rc) }
}

fn io(path: &str, r: std::io::Result<()>) -> Done { r.map_err(|e| { warn(&format!("{path}: {e}")); 1 }) }

// Files under /etc/wireguard are root's alone: not root yet, sudo does the asking.
fn is_file(path: &str) -> bool { if cmd::is_root() { Path::new(path).is_file() } else { privileged(&["test", "-f", path]) == 0 } }
fn is_link(path: &str) -> bool { if cmd::is_root() { Path::new(path).is_symlink() } else { privileged(&["test", "-L", path]) == 0 } }
fn exists(path: &str) -> bool { if cmd::is_root() { Path::new(path).exists() } else { privileged(&["test", "-e", path]) == 0 } }

fn remove(path: &str) -> Done {
    if !cmd::is_root() { return need(&["rm", "-f", path]); }
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => io(path, Err(e)),
        _ => Ok(()),
    }
}

fn rename(from: &str, to: &str) -> Done {
    if cmd::is_root() { io(from, std::fs::rename(from, to)) } else { need(&["mv", from, to]) }
}

/// `ln -sfn`
fn link(target: &str, at: &str) -> Done {
    if !cmd::is_root() { return need(&["ln", "-sfn", target, at]); }
    remove(at)?;
    io(at, std::os::unix::fs::symlink(target, at))
}

fn read_privileged(path: &str) -> Vec<u8> {
    if cmd::is_root() { return std::fs::read(path).unwrap_or_default(); }
    Command::new("sudo").args(["cat", "--", path]).stderr(Stdio::null()).output().map(|o| o.stdout).unwrap_or_default()
}

/// What C's isspace calls a space.
fn space(b: u8) -> bool { matches!(b, b' ' | b'\t'..=b'\r') }

fn trimmed(line: &[u8]) -> &[u8] { &line[line.iter().position(|b| !space(*b)).unwrap_or(line.len())..] }

/// A profile with AllowedIPs=0.0.0.0/0 and no or a dead Endpoint replaces the
/// default route with a black hole ("connected but nothing works"). The same
/// invariant the guard's executor enforces.
fn has_endpoint(conf: &[u8]) -> bool {
    conf.split(|b| *b == b'\n').any(|line| {
        let line = trimmed(line);
        let named = line.len() > 8 && line[..8].eq_ignore_ascii_case(b"endpoint");
        named && trimmed(&line[8..]).strip_prefix(b"=").is_some_and(|v| !trimmed(v).is_empty())
    })
}

/// wg-quick runs PreUp/PostUp/PreDown/PostDown as root and SaveConfig rewrites
/// the file — so an imported config with hooks would be passwordless root for any
/// process in the user's session. Only plain WireGuard keys pass. The reason
/// (never a value from the file) when it doesn't.
fn check_conf(conf: &[u8]) -> Result<(), String> {
    const KEYS: &[&str] = &["privatekey", "address", "dns", "mtu", "listenport", "table", "fwmark", "publickey", "presharedkey", "allowedips", "endpoint",
                            "persistentkeepalive"];
    let lines = conf.strip_suffix(b"\n").unwrap_or(conf).split(|b| *b == b'\n').filter(|_| !conf.is_empty());
    let mut sections = 0;
    for (number, line) in lines.enumerate() {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let text = trimmed(line);
        if text.is_empty() || matches!(text[0], b'#' | b';') { continue; }
        if text[0] == b'[' {
            let header = &text[..text.len() - text.iter().rev().take_while(|b| space(**b)).count()];
            if matches!(header, b"[Interface]" | b"[Peer]") {
                sections += 1;
                continue;
            }
            return Err(format!("unknown section: {}", String::from_utf8_lossy(line)));
        }
        let Some(equals) = line.iter().position(|b| *b == b'=') else { return Err(format!("line {} is not key = value", number + 1)) };
        let before = &line[..equals];
        let key = trimmed(&before[..before.len() - before.iter().rev().take_while(|b| space(**b)).count()]);
        if !KEYS.iter().any(|k| key.eq_ignore_ascii_case(k.as_bytes())) {
            return Err(format!("key \"{}\" is not allowed (hooks like PostUp run as root)", String::from_utf8_lossy(key)));
        }
    }
    if sections == 0 { return Err("no [Interface]/[Peer] section".into()); }
    Ok(())
}

/// Profile names become /etc/wireguard/<name>.conf and a wg-quick interface:
/// wg-quick's own rule, minus a leading '.' or '-'. Without it, `import x
/// ../modprobe.d/evil` was an arbitrary root file write.
fn name_allowed(name: &str) -> bool {
    let ok = |b: u8| b.is_ascii_alphanumeric() || b"_=+.-".contains(&b);
    (1..=15).contains(&name.len()) && !name.starts_with(['.', '-']) && name.bytes().all(ok)
}

fn valid_name(name: &str) -> Done {
    if name_allowed(name) { return Ok(()); }
    warn(&format!("invalid profile name '{name}' (letters, digits, _=+.-; max 15 chars)"));
    Err(1)
}

fn provider_url(provider: &str) -> Option<&'static str> { (provider == "proton").then_some("https://account.protonvpn.com/downloads") }

// --- the provider's app ------------------------------------------------------
// Proton is the only one. A default left from an older VeloGuard that named
// another app is no app now: "connect" then uses the WireGuard default.
fn is_app(name: &str) -> bool { name == "proton" }
fn label(app: &str) -> &'static str { if is_app(app) { "Proton VPN" } else { "" } }

fn app_installed(provider: &str) -> bool { is_app(provider) && cmd::have("protonvpn") }

/// The person whose app (and app sign-in) this is: pkexec's or sudo's caller,
/// the invoking user, or — when root runs us with no caller (the NM
/// dispatcher's auto-protect, the guard) — whoever has the active graphical session.
fn session_user() -> Option<String> {
    let id = |argv: &[&str]| Some(cmd::out(argv)).filter(|u| !u.is_empty());
    if let Some(uid) = cmd::env("PKEXEC_UID") { return id(&["id", "-nu", &uid]); }
    if !cmd::is_root() { return id(&["id", "-nu"]); }
    if let Some(u) = cmd::env("SUDO_USER").filter(|u| u != "root") { return Some(u); }
    let sessions = cmd::out(&["loginctl", "list-sessions", "--no-legend"]);
    sessions.lines().filter_map(|l| l.split_whitespace().next()).find_map(|s| {
        graphical_user(&cmd::out(&["loginctl", "show-session", s, "-p", "Active", "-p", "Class", "-p", "Type", "-p", "Name"]))
    })
}

/// The name, if `loginctl show-session` describes a person's active desktop.
fn graphical_user(session: &str) -> Option<String> {
    let value = |key: &str| session.lines().rev().find_map(|l| l.split_once('=').filter(|(k, _)| *k == key)).map_or("", |(_, v)| v.split('=').next().unwrap_or(""));
    let desktop = value("Active") == "yes" && value("Class") == "user" && matches!(value("Type"), "wayland" | "x11");
    Some(value("Name")).filter(|n| desktop && !n.is_empty()).map(str::to_string)
}

/// A command as that user, inside their D-Bus session: the apps keep their
/// sign-in in the user's keyring and talk to NetworkManager as the user. polkit
/// maps a process outside a logind session to the user's graphical session, so
/// NM's allow_active rules apply from the dispatcher too.
fn as_user(user: &str, argv: &[&str]) -> Option<Vec<String>> {
    let (rc, uid) = cmd::get(&["id", "-u", user]);
    if rc != 0 { return None; }
    let mut all: Vec<String> = argv.iter().map(|a| a.to_string()).collect();
    // SAFETY: geteuid can't fail and touches nothing
    if uid != unsafe { libc::geteuid() }.to_string() {
        let passwd = cmd::out(&["getent", "passwd", user]);
        let home = passwd.split(':').nth(5).unwrap_or("");
        let session = [format!("XDG_RUNTIME_DIR=/run/user/{uid}"), format!("DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{uid}/bus"), format!("HOME={home}")];
        all.splice(0..0, ["runuser", "-u", user, "--", "env"].map(str::to_string).into_iter().chain(session));
    }
    Some(all)
}

fn user_ok(user: &str, argv: &[&str]) -> bool { as_user(user, argv).is_some_and(|a| cmd::ok(&a)) }

/// `$(as_user … 2>/dev/null)`
fn user_out(user: &str, argv: &[&str]) -> (i32, String) { as_user(user, argv).map_or((1, String::new()), |a| cmd::get(&a)) }

/// `$(as_user … 2>&1)`
fn user_both(user: &str, argv: &[&str]) -> (i32, String) {
    let Some(a) = as_user(user, argv) else { return (1, String::new()) };
    let (rc, out) = merged(&a);
    (rc, String::from_utf8_lossy(&out).trim_end_matches('\n').to_string())
}

/// Active NetworkManager VPN connections' names, unescaped. TYPE is asked for
/// FIRST: nmcli -t only escapes ':' inside the name, so fields after a free-text
/// NAME could be spoofed by a Wi-Fi called e.g. "Cafe:vpn".
fn vpn_names(listed: &str) -> impl Iterator<Item = String> + '_ {
    listed.split('\n').filter_map(|l| l.split_once(':')).filter(|(t, _)| matches!(*t, "vpn" | "wireguard" | "tun")).map(|(_, n)| util::unescape(n))
}

/// Proton's tunnels (from its app or its CLI) are NetworkManager connections
/// named after it, e.g. "ProtonVPN IT#23".
fn proton_active() -> Vec<String> {
    let listed = cmd::out(&["nmcli", "-t", "-f", "TYPE,NAME", "connection", "show", "--active"]);
    vpn_names(&listed).filter(|n| n.to_lowercase().contains("proton")).map(|n| n.trim_matches('\t').to_string()).collect()
}

fn gui_running(user: &str) -> bool {
    let (rc, out) = user_out(user, &["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus",
                                     "--method", "org.freedesktop.DBus.NameHasOwner", PROTON_GUI]);
    rc == 0 && out.contains("true")
}

/// The number in gdbus's "(uint32 1234,)".
fn bus_pid(reply: &str) -> Option<i32> {
    let digits: String = reply.split("uint32 ").nth(1)?.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|p| *p > 1)
}

/// The Proton CLI refuses to run while its GUI is open (it checks the GUI's
/// session-bus name), so a menu click that should quick connect only reopened the
/// GUI. Close it the way its own menu does: the window's Quit action, which quits
/// at once when disconnected. SIGTERM to the bus name's own process (never a
/// process-name match) if it is still there. True: the GUI is gone.
fn quit_gui(user: &str) -> bool {
    if !gui_running(user) { return true; }
    let gone = || (0..20).any(|_| !gui_running(user) || { cmd::sleep(0.25); false });
    let (_, tree) = user_out(user, &["gdbus", "introspect", "--session", "--dest", PROTON_GUI, "--object-path", "/proton/vpn/app/gtk/window"]);
    let window = tree.lines().find_map(|l| {
        let mut f = l.split_whitespace();
        (f.next() == Some("node")).then(|| f.next()).flatten().filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
    });
    if let Some(w) = window {
        user_ok(user, &["gdbus", "call", "--session", "--dest", PROTON_GUI, "--object-path", &format!("/proton/vpn/app/gtk/window/{w}"),
                        "--method", "org.gtk.Actions.Activate", "quit", "[]", "{}"]);
    }
    if gone() { return true; }
    let (_, reply) = user_out(user, &["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus",
                                      "--method", "org.freedesktop.DBus.GetConnectionUnixProcessID", PROTON_GUI]);
    // only a process that is theirs
    if let Some(pid) = bus_pid(&reply)
        && files::account(user).is_some_and(|a| std::fs::metadata(format!("/proc/{pid}")).is_ok_and(|m| m.uid() == a.uid))
    {
        // SAFETY: a signal to one process
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    gone()
}

fn wg_interfaces() -> Vec<String> { cmd::out(&cmd::as_root(&["wg", "show", "interfaces"])).split_whitespace().map(str::to_string).collect() }

fn wg_quick(what: &str, name: &str) -> bool { cmd::ok(&cmd::as_root(&["wg-quick", what, name])) }

/// Proton's connection, taken down: "proton" or "nm:<connection>", so that a
/// failed WireGuard connect can bring it back.
fn app_disconnect_all() -> Vec<String> {
    let mut down = Vec::new();
    let Some(user) = session_user().filter(|_| cmd::have("protonvpn")) else { return down };
    let (_, status) = user_both(&user, &["protonvpn", "status"]);
    if status.contains(GUI_RUNNING) {
        // the CLI won't run beside the GUI: end the GUI's tunnel through NetworkManager
        for c in proton_active() {
            if cmd::ok(&cmd::as_root(&["nmcli", "connection", "down", "id", &c])) { down.push(format!("nm:{c}")); }
        }
    } else if status.contains("Status: Connected") && user_ok(&user, &["protonvpn", "disconnect"]) {
        down.push("proton".into());
    }
    down
}

fn app_restore(down: &[String]) {
    let user = session_user();
    for t in down {
        if let Some(c) = t.strip_prefix("nm:") {
            cmd::ok(&cmd::as_root(&["nmcli", "connection", "up", "id", c]));
        } else if t == "proton" && let Some(u) = &user {
            user_ok(u, &["protonvpn", "connect"]);
        }
    }
}

struct Vpn { wg: String, default_app: String, mark: String }

impl Vpn {
    /// pkexec's clean environment can't override these.
    fn new() -> Vpn {
        Vpn {
            wg: cmd::env_or("VELOGUARD_WG_DIR", "/etc/wireguard"),
            default_app: cmd::env_or("VELOGUARD_VPN_DEFAULT_APP", "/etc/veloguard/vpn-default-app"),
            // Present while the VPN is up BECAUSE auto-protect raised it: trusting the
            // network then takes it down again. Any manual connect or disconnect clears
            // it, so a VPN the user chose is never dropped by a trust change.
            mark: cmd::env_or("VELOGUARD_VPN_AUTO_MARK", "/var/lib/veloguard/vpn-auto"),
        }
    }

    fn conf(&self, name: &str) -> String { format!("{}/{name}.conf", self.wg) }

    /// A name for a profile that was preserved: vg-imported, vg-imported1…
    fn free_name(&self, taken: impl Fn(&str) -> bool) -> String {
        let mut name = "vg-imported".to_string();
        let mut k = 1;
        while taken(&self.conf(&name)) {
            name = format!("vg-imported{k}");
            k += 1;
        }
        name
    }

    /// Installs that met an old bug have their default preserved as
    /// "veloguard-imported" — 18 characters, a name wg-quick refuses. Renamed once.
    fn rename_preserved(&self) -> Done {
        let old = self.conf("veloguard-imported");
        if !Path::new(&old).is_file() { return Ok(()); }
        let n = self.free_name(|p| Path::new(p).exists());
        rename(&old, &self.conf(&n))?;
        say(&format!("renamed the preserved profile veloguard-imported → {n} (veloguard-vpn connect {n})"));
        Ok(())
    }

    /// Point veloguard.conf (the guard's default) at <name>'s config. `strict`:
    /// a step that fails ends it (after a connect that worked, it doesn't).
    fn set_default(&self, name: &str, strict: bool) -> Done {
        valid_name(name)?;
        // connecting the default itself (also the fallback when the default app
        // can't connect) changes nothing about which default is chosen
        if name == "veloguard" { return Ok(()); }
        if !is_file(&self.conf(name)) {
            warn(&format!("no config for '{name}' — import one first"));
            return Err(1);
        }
        let check = |r: Done| if strict { r } else { Ok(()) };
        check(remove(&self.default_app))?; // a named WireGuard profile becomes the default
        let slot = self.conf("veloguard");
        if is_file(&slot) && !is_link(&slot) {
            // a real imported file is in the default slot: keep it, under a name wg-quick accepts
            let n = self.free_name(exists);
            check(rename(&slot, &self.conf(&n)))?;
            say(&format!("previous default preserved as '{n}' (veloguard-vpn connect {n})"));
        }
        check(link(&self.conf(name), &slot))?;
        say(&format!("default profile → {name}"));
        Ok(())
    }

    /// The app that is the default (set by the last app connect).
    fn chosen_app(&self) -> Option<&'static str> {
        let text = files::read(&self.default_app);
        is_app(text.split('\n').next().unwrap_or("").trim_matches([' ', '\t'])).then_some("proton")
    }

    /// Make the app the default. The WireGuard default is LEFT IN PLACE as the
    /// fallback: an app can only connect inside someone's desktop session, so at
    /// boot auto-protect still has the tunnel it always had.
    fn app_default(&self, app: &str, strict: bool) -> Done {
        let folder = Path::new(&self.default_app).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let text = format!("{app}\n");
        let done = if cmd::is_root() {
            let made = std::fs::create_dir_all(folder).and_then(|()| std::fs::set_permissions(folder, std::os::unix::fs::PermissionsExt::from_mode(0o755)));
            io(&self.default_app, made.and_then(|()| std::fs::write(&self.default_app, text)))
        } else {
            need(&["install", "-d", "-m755", &folder.to_string_lossy()]).and_then(|()| {
                match cmd::feed(&["sudo", "tee", &self.default_app], text.as_bytes()).0 { 0 => Ok(()), rc => Err(rc) }
            })
        };
        if strict { done } else { Ok(()) }
    }

    /// Take down every wg-quick tunnel (one tunnel at a time); their names, so a
    /// failed app connect can bring them back. An NM-managed one (a provider app's
    /// own interface) has no config here and is left to the app.
    fn wg_down_all(&self) -> Vec<String> {
        wg_interfaces().into_iter().filter(|i| is_file(&self.conf(i)) && wg_quick("down", i)).collect()
    }

    fn app_connect(&self, app: &str, strict: bool) -> Done {
        let label = label(app);
        let Some(user) = session_user() else {
            warn(&format!("{label}: no one is signed in to a desktop session, so its app can't be used"));
            return Err(5);
        };
        if !app_installed(app) {
            let url = provider_url(app).map_or_else(String::new, |u| format!(": {u}"));
            warn(&format!("no {label} app and no WireGuard config — install the app: veloguard-vpn app {app} install"));
            warn(&format!("  (or use a WireGuard config{url}, then: veloguard-vpn import <file> {app})"));
            return Err(2);
        }
        let status = || user_both(&user, &["protonvpn", "status"]).1;
        let mut out = status();
        if out.contains(GUI_RUNNING) {
            // The CLI refuses to run beside the GUI (and still exits 0). A tunnel the
            // GUI already holds counts as connected; otherwise close the GUI, so that
            // the click quick connects (fastest server) as it should.
            if !proton_active().is_empty() {
                self.app_default(app, strict)?;
                say(&format!("already connected: {label} (from its app)"));
                return Ok(());
            }
            quit_gui(&user);
            out = status();
            if out.contains(GUI_RUNNING) {
                warn("the Proton VPN app is open and wouldn't close — connect from it");
                return Err(5);
            }
        }
        if out.contains("Status: Connected") {
            self.app_default(app, strict)?;
            say(&format!("already connected: {label}"));
            return Ok(());
        }
        let down = self.wg_down_all();
        let (rc, out) = user_both(&user, &["protonvpn", "connect"]);
        if rc == 0 && out.contains("Connected to") {
            self.app_default(app, strict)?;
            say(&format!("connected: {label} — {}", out.split('\n').next().unwrap_or("")));
            return Ok(());
        }
        for i in &down { wg_quick("up", i); }
        if out.contains("Authentication required") || out.contains("sign in") {
            warn(&format!("{label}: not signed in — open the app once and sign in"));
            return Err(5);
        }
        warn(&format!("{label}: connect failed: {}", out.rsplit('\n').next().unwrap_or("")));
        Err(1)
    }

    fn wg_connect(&self, name: &str) -> Done {
        if !has_endpoint(&read_privileged(&self.conf(name))) {
            warn(&format!("{name}.conf has no Endpoint — bringing it up would black-hole all routing; refusing"));
            return Err(3);
        }
        // one tunnel at a time: tear down anything active first — wg-quick tunnels and
        // the app's connection alike (remembered: if this tunnel can't carry traffic,
        // the app's comes back instead of leaving no VPN)
        let apps = app_disconnect_all();
        for i in wg_interfaces() { wg_quick("down", &i); }
        let rc = privileged(&["wg-quick", "up", name]);
        if rc != 0 {
            app_restore(&apps);
            return Err(rc);
        }
        cmd::sleep(1.5); // the first WireGuard handshake is async
        let reaches = |ip: [u8; 4]| TcpStream::connect_timeout(&SocketAddr::from((Ipv4Addr::from(ip), 443)), Duration::from_secs(3)).is_ok();
        if !reaches([1, 1, 1, 1]) && !reaches([9, 9, 9, 9]) {
            wg_quick("down", name);
            app_restore(&apps);
            warn(&format!("tunnel '{name}' came up but has no connectivity (dead endpoint?) — rolled back"));
            return Err(4);
        }
        let _ = self.set_default(name, false); // don't fail a working connection over the symlink
        say(&format!("connected: {name}"));
        Ok(())
    }

    fn connect(&self, name: &str) -> Done {
        self.clear_auto()?; // a chosen VPN: never auto-dropped
        let name = if name.is_empty() { "veloguard" } else { name };
        valid_name(name)?;
        if let Some(app) = self.chosen_app().filter(|_| name == "veloguard") {
            // The default is the app (it was used last). If it can't connect — nobody
            // logged in yet, not signed in, its GUI open — the WireGuard default, when
            // there is one, still protects.
            let Err(rc) = self.app_connect(app, false) else { return Ok(()) };
            if vpn_active() {
                // e.g. the GUI is open AND connected: already protected, don't swap that tunnel out
                say("a VPN already carries the traffic — leaving it as it is");
                return Ok(());
            }
            if !is_file(&self.conf("veloguard")) { return Err(rc); }
            say(&format!("the {} app couldn't connect (code {rc}) — using the WireGuard default", label(app)));
            self.wg_connect("veloguard")
        } else if is_file(&self.conf(name)) {
            self.wg_connect(name) // a WireGuard profile always wins
        } else if is_app(name) {
            self.app_connect(name, true)
        } else {
            let url = provider_url(name).map_or_else(String::new, |u| format!(" — get one: {u}"));
            warn(&format!("no config for '{name}'{url}; then: veloguard-vpn import <file> {name}"));
            Err(2)
        }
    }

    fn disconnect(&self) -> Done {
        self.clear_auto()?;
        let mut down: Vec<String> = app_disconnect_all().iter().map(|t| t.strip_prefix("nm:").unwrap_or(t).to_string()).collect();
        down.sort();
        down.dedup();
        down.extend(wg_interfaces().into_iter().filter(|i| wg_quick("down", i)));
        if down.is_empty() { say("no active tunnel") } else { say(&format!("VPN off ({})", down.join(" "))) }
        Ok(())
    }

    /// The config, copied into a file of our own to be checked and installed.
    fn copy_source(&self, source: &OsStr, to: &Path) -> Done {
        let shown = source.to_string_lossy();
        let out = std::fs::OpenOptions::new().write(true).truncate(true).open(to).map_err(|_| 1)?;
        if let Some(uid) = cmd::env("PKEXEC_UID") {
            // Read with the CALLER's rights, not root's — otherwise `import /etc/shadow x`
            // copies root-only data on the caller's behalf.
            let (rc, caller) = cmd::feed(&["id", "-nu", &uid], b""); // id says why itself
            let caller = caller.trim_end().to_string();
            if rc != 0 {
                warn("unknown calling user");
                return Err(1);
            }
            let cat = Command::new("runuser").args(["-u", &caller, "--", "cat", "--"]).arg(source).stdout(out).stderr(Stdio::null()).status();
            if !cat.is_ok_and(|s| s.success()) {
                warn(&format!("cannot read {shown} as {caller}"));
                return Err(1);
            }
            return Ok(());
        }
        if !Path::new(source).is_file() {
            warn(&format!("no such file: {shown}"));
            return Err(1);
        }
        let mut out = out;
        io(&shown, std::fs::File::open(source).and_then(|mut f| std::io::copy(&mut f, &mut out)).map(drop))
    }

    fn import(&self, source: &OsStr, name: &str) -> Done {
        valid_name(name)?;
        let tmp = files::Temp::file(std::env::temp_dir(), "veloguard-vpn.").map_err(|_| 1)?;
        self.copy_source(source, tmp.path())?;
        let mut conf = Vec::new();
        std::fs::File::open(tmp.path()).and_then(|mut f| f.read_to_end(&mut conf)).map_err(|_| 1)?;
        if let Err(why) = check_conf(&conf) {
            warn(&format!("refusing {}: {why}", source.to_string_lossy()));
            return Err(1);
        }
        let dest = self.conf(name);
        if cmd::is_root() {
            io(&dest, std::fs::create_dir_all(&self.wg).and_then(|()| install(&conf, &dest, 0o600)))?;
        } else {
            need(&["install", "-m600", "-D", &tmp.path().to_string_lossy(), &dest])?;
        }
        // a new config in the default slot is a deliberate choice of default
        if name == "veloguard" { remove(&self.default_app)?; }
        say(&format!("installed {dest} (chmod 600)"));
        say(&format!("connect it:  veloguard-vpn connect {name}"));
        Ok(())
    }

    fn mark_auto(&self, label: &str) -> Done {
        let text = format!("{label}\n");
        if cmd::is_root() {
            let folder = Path::new(&self.mark).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
            io(&self.mark, std::fs::create_dir_all(folder).and_then(|()| install(text.as_bytes(), &self.mark, 0o600)))
        } else {
            need(&["install", "-D", "-m", "600", "/dev/null", &self.mark]).map_err(|_| 1)?;
            match cmd::feed(&["sudo", "tee", &self.mark], text.as_bytes()).0 { 0 => Ok(()), _ => Err(1) }
        }
    }

    fn clear_auto(&self) -> Done { remove(&self.mark) }

    /// Auto-protect's connect: the default VPN, marked as auto-started — unless a
    /// tunnel already carries the traffic (then it's the user's; leave it).
    fn autoconnect(&self, label: &str) -> Done {
        if vpn_active() {
            say("a VPN already carries the traffic — leaving it as it is");
            return Ok(());
        }
        // no lock here: the connect of its own takes it
        match cmd::run(&[own().as_os_str(), "connect".as_ref(), "veloguard".as_ref()]) {
            0 => self.mark_auto(label),
            rc => Err(rc),
        }
    }

    /// A trust change: take down the VPN only if auto-protect raised it.
    fn drop_auto(&self) -> Done {
        if is_file(&self.mark) && vpn_active() {
            let off = Command::new(own()).arg("disconnect").stdout(Stdio::null()).status();
            if !off.is_ok_and(|s| s.success()) { return Err(1); }
            println!("dropped");
            return Ok(());
        }
        self.clear_auto()?;
        println!("kept");
        Ok(())
    }

    fn status(&self) -> Done {
        let active = cmd::out(&cmd::as_root(&["wg", "show", "interfaces"]));
        if active.is_empty() { say("no WireGuard tunnel up") } else { say(&format!("active tunnel(s): {active}")) }
        let slot = self.conf("veloguard");
        let fallback = if is_link(&slot) {
            let target = if cmd::is_root() {
                std::fs::read_link(&slot).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default()
            } else {
                cmd::get(&["sudo", "readlink", &slot]).1
            };
            let file = base(&target);
            file.strip_suffix(".conf").filter(|n| !n.is_empty()).unwrap_or(file).to_string()
        } else if is_file(&slot) {
            "veloguard (imported file)".into()
        } else {
            String::new()
        };
        match self.chosen_app() {
            Some(app) if !fallback.is_empty() => say(&format!("default: the {} app — WireGuard '{fallback}' is the fallback (veloguard-vpn default veloguard: make it the default)", label(app))),
            Some(app) => say(&format!("default: the {} app", label(app))),
            None if !fallback.is_empty() => say(&format!("default profile: {fallback}")),
            None => say("no default profile — veloguard-vpn connect proton (app) or import a WireGuard config"),
        }
        if app_installed("proton") { say("Proton VPN app: installed"); }
        if !proton_active().is_empty() { say("Proton VPN: connected"); }
        if cmd::ok(&["systemctl", "is-active", "tor"]) { say("tor: active"); }
        Ok(())
    }
}

/// This program, to run it again.
fn own() -> std::path::PathBuf { std::env::current_exe().unwrap_or_else(|_| "/opt/veloguard/bin/veloguard-vpn".into()) }

fn app_command(app: &str, what: &str) -> Done {
    if !is_app(app) {
        warn(APP_USAGE);
        return Err(1);
    }
    match what {
        "installed" => if app_installed(app) { Ok(()) } else { Err(1) },
        "install" => {
            // the official app and CLI, both in Arch's own repos; the keyring keeps
            // the sign-in (SDDM's PAM unlocks it at login)
            let wanted = ["pacman", "-S", "--noconfirm", "--needed", "proton-vpn-gtk-app", "proton-vpn-cli", "gnome-keyring"];
            match cmd::pacman(|| privileged(&wanted)) { 0 => (), rc => return Err(rc) }
            say(&format!("{} app installed — sign in once: veloguard-vpn app {app} open", label(app)));
            Ok(())
        }
        "open" => {
            // GUIs need the desktop session's environment: run from it, not pkexec
            if cmd::is_root() {
                warn(&format!("run from your desktop session (not as root): veloguard-vpn app {app} open"));
                return Err(1);
            }
            cmd::detached(&["protonvpn-app"]);
            Ok(())
        }
        _ => {
            warn(&format!("usage: veloguard-vpn app {app} install|open|installed"));
            Err(1)
        }
    }
}

fn tor() -> Done {
    if cmd::have("pacman") {
        need(&["pacman", "-S", "--noconfirm", "--needed", "tor"])?;
    } else if cmd::have("dnf") {
        need(&["dnf", "install", "-y", "tor"])?;
    } else if cmd::have("apt-get") {
        if privileged(&["apt-get", "update"]) == 0 { need(&["apt-get", "install", "-y", "tor"])?; }
    } else {
        warn("install 'tor' manually");
        return Err(1);
    }
    need(&["systemctl", "enable", "--now", "tor"])?;
    say("Tor fallback ready (use profile 'tor')");
    Ok(())
}

/// One change at a time: the NM dispatcher, the login hook and the menu can all
/// ask at once — interleaved they'd tear down each other's tunnels.
fn lock(path: &str, patience: Duration) -> Result<std::fs::File, i32> {
    io(path, std::fs::OpenOptions::new().create(true).append(true).open(path).map(drop))?;
    let start = Instant::now();
    loop {
        if let Some(held) = files::lock(path, false) { return Ok(held); }
        if start.elapsed() >= patience {
            warn("another VPN change is still running");
            return Err(1);
        }
        cmd::sleep(0.1);
    }
}

/// `${1:?usage: …}`
fn given<'a>(value: &'a str, usage: &str) -> Result<&'a str, i32> {
    if !value.is_empty() { return Ok(value); }
    eprintln!("veloguard-vpn: usage: veloguard-vpn {usage}");
    Err(1)
}

fn command(args: &[String], raw: &[OsString]) -> Done {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    let (what, first) = (args.first().map_or("help", |a| a.as_str()), arg(1));
    let what = if what.is_empty() { "help" } else { what };
    let vpn = Vpn::new();
    let mut _held = None;
    if cmd::is_root() {
        if matches!(what, "connect" | "disconnect" | "default" | "import") { _held = Some(lock(LOCK, Duration::from_secs(120))?); }
        vpn.rename_preserved()?;
    }
    match what {
        "autoconnect" => vpn.autoconnect(first),
        "drop-auto" => vpn.drop_auto(),
        "active" => if vpn_active() { Ok(()) } else { Err(1) }, // 0 = a tunnel carries the default route
        "mark-auto" => vpn.mark_auto(first), // the guard's own WireGuard auto-protect
        "import" => {
            given(first, "import <wg.conf> [name]")?;
            vpn.import(&raw[1], if arg(2).is_empty() { "veloguard" } else { arg(2) })
        }
        "connect" => vpn.connect(first),
        "disconnect" => vpn.disconnect(),
        "app" => app_command(first, arg(2)),
        "default" => {
            let name = given(first, "default <name>")?;
            valid_name(name)?;
            remove(&vpn.default_app)?; // explicit: this WireGuard profile, not an app
            vpn.set_default(name, true)
        }
        "url" => match provider_url(given(first, "url <provider>")?) {
            Some(url) => { println!("{url}"); Ok(()) }
            None => {
                warn(&format!("unknown provider '{first}' (proton — or any WireGuard server: veloguard-vpn import <file>)"));
                Err(1)
            }
        },
        "tor" => tor(),
        "proton" => {
            say(&format!("proton: {} → download a WireGuard config → veloguard-vpn import <file> proton", provider_url("proton").unwrap_or("")));
            Ok(())
        }
        "status" => vpn.status(),
        _ => {
            println!("{HELP}");
            Ok(())
        }
    }
}

pub fn main(args: &[String]) -> i32 {
    // a file's name may hold any byte: the import takes it as it came
    let all: Vec<OsString> = std::env::args_os().collect();
    let raw = &all[all.len().saturating_sub(args.len())..];
    command(args, raw).err().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_wireguard_is_imported() {
        let good = "# c\n ; d\n[Interface]  \r\nPrivateKey = a=b\n  address=10.0.0.2/32\nDNS = 1.1.1.1 # x\n\n[Peer]\nPublicKey=k\nAllowedIPs = 0.0.0.0/0\nEndpoint = h:51820\n";
        assert_eq!(check_conf(good.as_bytes()), Ok(()));
        let why = |c: &str| check_conf(c.as_bytes()).unwrap_err();
        assert_eq!(why("[Interface]\nPostUp = id\n"), "key \"PostUp\" is not allowed (hooks like PostUp run as root)");
        assert!(why("[Interface]\n  SaveConfig=true").contains("SaveConfig") && why("[Interface]\nPost\0Up=x").contains("not allowed"));
        assert!(why("[Interface]\nAddress\u{a0}= x").contains("not allowed") && why("= x\n").contains("\"\""));
        assert_eq!(why("[Interface]\njunk\n"), "line 2 is not key = value");
        assert_eq!(why("[Interface] # x\n"), "unknown section: [Interface] # x");
        assert_eq!(why("Address = x\n"), "no [Interface]/[Peer] section");
        assert_eq!(why(""), "no [Interface]/[Peer] section");
    }

    #[test]
    fn names_endpoints_and_sessions() {
        assert!(["veloguard", "a", "wg0", "a.b-c=+_", "123456789012345"].iter().all(|n| name_allowed(n)));
        assert!(!["", ".a", "-a", "a b", "../x", "a/b", "1234567890123456", "é"].iter().any(|n| name_allowed(n)));
        assert!(has_endpoint(b"[Peer]\n  EndPoint =h:1") && has_endpoint(b"endpoint\t=\tx"));
        assert!(!has_endpoint(b"# Endpoint = h:1") && !has_endpoint(b"Endpoint = \r\n") && !has_endpoint(b"Endpoints=x") && !has_endpoint(b"endpoint"));
        assert_eq!(graphical_user("Name=ann\nType=wayland\nClass=user\nActive=yes"), Some("ann".into()));
        assert_eq!(graphical_user("Name=ann\nType=tty\nClass=user\nActive=yes"), None);
        assert_eq!([bus_pid("(uint32 1234,)"), bus_pid("(uint32 1,)"), bus_pid("")], [Some(1234), None, None]);
        let listed = "vpn:ProtonVPN IT#23\n802-11-wireless:Cafe:vpn\nwireguard:a\\:b";
        assert_eq!(vpn_names(listed).collect::<Vec<_>>(), ["ProtonVPN IT#23", "a:b"]);
    }

    #[test]
    fn one_change_at_a_time() {
        let f = files::Temp::file(std::env::temp_dir(), "vg-lock-").unwrap();
        let path = f.path().to_string_lossy().into_owned();
        let held = lock(&path, Duration::ZERO).unwrap();
        assert_eq!(lock(&path, Duration::from_millis(200)).err(), Some(1));
        drop(held);
        assert!(lock(&path, Duration::ZERO).is_ok());
    }
}
