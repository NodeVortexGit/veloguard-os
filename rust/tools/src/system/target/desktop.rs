//! veloguard-target desktop [DESKTOP [USER [SSH-LINK]]] — install the desktop
//! picked on the installer's Desktop page into the target (it has DNS by then).
//!
//!   DESKTOP: cleanconfig | hyprland | gnome | xfce | niri | i3 | cosmic | headless
//!   SSH-LINK: headless only — user@host[:port] the machine links itself to
//!
//! Also how to change one's mind later: `sudo veloguard-target desktop gnome you`
//! adds a desktop to a headless install (and makes it boot graphically again).
//!
//! Never fails the installation: the disc's own desktop is already there, so if a
//! download fails (offline) the user gets that, and the choice is kept in
//! /var/lib/veloguard/desktop-pending for the first online boot to finish
//! (veloguard-hardware.service). A desktop that's on the disc needs no download.
//! All packages: official Arch repos.
use std::fs;
use std::path::Path;
use std::process::{Command, Stdio};

use super::{append, check, dir, install, readlink_f, ssh_link, write};
use crate::{cmd, files, provision::packaged, util};

const PENDING: &str = "/var/lib/veloguard/desktop-pending";
const REPO: &str = "/usr/share/veloguard/repo";

/// What the disc is (flavour.conf).
struct Disc { desktop: String, list: String, name: String, session: &'static str }

impl Disc {
    fn read() -> Disc {
        let conf = files::read("/usr/share/veloguard/flavour.conf");
        let get = |key, or: &str| conf.lines().find_map(|l| fconf(l, key)).filter(|v| !v.is_empty()).unwrap_or(or).to_string();
        let desktop = get("DESKTOP", "hyprland");
        let session = if desktop == "gnome" { session_of("gnome") } else { session_of("hyprland") };
        Disc { list: get("DESKTOP_LIST", "packages.desktop"), name: get("DESKTOP_NAME", "VeloGuard Hyprland"), desktop, session }
    }
}

/// KEY=value or KEY="value": read, never sourced.
fn fconf<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    let v = line.strip_prefix(key)?.strip_prefix('=')?;
    let v = v.strip_prefix('"').unwrap_or(v);
    let (value, rest) = v.split_at(v.find('"').unwrap_or(v.len()));
    rest.strip_prefix('"').unwrap_or(rest).trim().is_empty().then_some(value)
}

fn session_of(de: &str) -> &'static str {
    match de {
        "gnome" => "/usr/share/wayland-sessions/gnome.desktop",
        "xfce" => "/usr/share/xsessions/xfce.desktop",
        "niri" => "/usr/share/wayland-sessions/niri.desktop",
        "i3" => "/usr/share/xsessions/i3.desktop",
        "cosmic" => "/usr/share/wayland-sessions/cosmic.desktop",
        _ => "/usr/share/wayland-sessions/hyprland.desktop",
    }
}

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    let disc = Disc::read();
    let de = if arg(0).is_empty() { disc.desktop.clone() } else { arg(0).into() };
    let user = arg(1);
    for d in ["/var/lib/veloguard", "/var/log"] { check(d, fs::create_dir_all(d)); }
    let _ = cmd::log_to("/var/log/veloguard-install-desktop.log");
    println!("=== desktop '{de}' for user '{}' — {}", if user.is_empty() { "?" } else { user }, util::utc_date());
    if de == "headless" {
        return headless(&disc, user, arg(2));
    }
    let (de, mut packages, session) = match packages(&de) {
        Some(p) => {
            let session = session_of(&de);
            (de, p, session)
        }
        None => {
            println!("unknown desktop '{de}' — keeping the disc's, {}", disc.name);
            (disc.desktop.clone(), Vec::new(), disc.session)
        }
    };
    let dm = display_manager(&de);
    // on a machine installed headless the display manager and, for Hyprland, the whole
    // desktop were removed: bring back what this one needs (a no-op otherwise)
    if !cmd::ok(&["pacman", "-Q", dm]) { packages.push(dm.into()) }
    // Hyprland (and Clean Config on it) where the disc didn't bring it: headless, or the VM disc
    if (de == "hyprland" || de == "cleanconfig") && !cmd::ok(&["pacman", "-T", "hyprland"]) {
        packages.extend(listed("/usr/share/veloguard/packages.desktop"));
    }
    // only what isn't installed: a desktop that's on the disc installs offline too
    if !packages.is_empty() {
        let (_, missing) = cmd::feed(&[&["pacman", "-T"][..], &packages.iter().map(String::as_str).collect::<Vec<_>>()].concat(), b"");
        packages = missing.lines().map(String::from).collect();
        if packages.is_empty() {
            println!("all of {de} is on the disc already");
        } else {
            println!("to install: {}", packages.join(" "));
        }
    }
    let mut ok = install_packages(&disc, &de, user, packages);
    // done only when the desktop can actually start
    ok &= Path::new(session).is_file() && cmd::ok(&["pacman", "-Q", dm]);
    if ok {
        rice(&de, user);
    }
    let (session, dm) = if ok {
        let _ = fs::remove_file(PENDING);
        // --force re-points display-manager.service (SDDM → GDM for GNOME); Calamares'
        // services-systemd then fails to enable sddm over it: logged, not fatal
        cmd::run(&["systemctl", "enable", "--force", &format!("{dm}.service")]);
        (session, dm)
    } else {
        // offline: the disc's own session, under the display manager the disc has
        write(PENDING, &format!("{de} {user}\n"));
        (disc.session, "unchanged")
    };
    default_session(user, session);
    println!("desktop step done: {de} (session {}, display manager {dm}, complete={})", name(session), u8::from(ok));
    0
}

/// Lines of a package list that aren't blank or comments.
fn listed(file: &str) -> Vec<String> {
    files::read(file).lines().filter(|l| !l.trim().is_empty() && !l.trim_start().starts_with('#')).map(String::from).collect()
}

/// Every desktop gets VeloGuard's buttons (veloguard-desktop-setup): the packages
/// after the desktop's own are what its VeloGuard rice uses. None: not a desktop.
fn packages(de: &str) -> Option<Vec<String>> {
    let names = |list: &str| list.split_whitespace().map(String::from).collect::<Vec<_>>();
    let mut list = match de {
        "hyprland" | "cleanconfig" => Vec::new(),
        // desktop/packages.gnome: the same list the VM disc is built with
        "gnome" => match fs::read_to_string("/usr/share/veloguard/packages.gnome") {
            Ok(list) => list.lines().map(|l| l.split('#').next().unwrap_or("").split_whitespace().collect::<String>()).filter(|l| !l.is_empty()).collect(),
            Err(_) => names("gnome-shell gnome-session gnome-settings-daemon gnome-control-center gnome-keyring nautilus gnome-console \
                             gnome-text-editor gnome-system-monitor gnome-calculator gnome-disk-utility gnome-tweaks loupe papers gvfs \
                             xdg-desktop-portal-gnome gnome-backgrounds gnome-shell-extension-appindicator"),
        },
        "xfce" => names("xfce4 xfce4-whiskermenu-plugin xfce4-pulseaudio-plugin xfce4-screenshooter xfce4-notifyd xfce4-power-manager mousepad \
                         ristretto network-manager-applet pavucontrol xorg-server xfce4-genmon-plugin xfce4-xkb-plugin xfce4-screensaver \
                         xfce4-clipman-plugin rofi xdotool xorg-xset xorg-xrandr gammastep"),
        "niri" => names("niri xwayland-satellite alacritty xdg-desktop-portal-gnome xdg-desktop-portal-gtk wlsunset"),
        // mesa-utils: glxinfo, for picom's backend on this GPU
        "i3" => names("i3-wm i3lock rofi picom xss-lock dex feh alacritty network-manager-applet xorg-server xorg-xinit polybar dunst maim \
                       xclip xdotool xorg-xset gammastep mesa-utils"),
        "cosmic" => {
            let mut list = names("cosmic-session cosmic-comp cosmic-panel cosmic-launcher cosmic-files cosmic-terminal cosmic-settings \
                                  cosmic-store xdg-desktop-portal-cosmic cosmic-wallpapers wlsunset");
            // cosmic-session needs a Vulkan driver; with none (a VM) pacman would take its
            // first provider, nvidia-utils. Mesa's software Vulkan instead.
            if !cmd::ok(&["pacman", "-T", "vulkan-driver"]) { list.push("vulkan-swrast".into()) }
            list
        }
        _ => return None,
    };
    list.retain(|p| packaged(p, std::env::consts::ARCH));
    Some(list)
}

/// SDDM launches every session — but GNOME Shell only builds its lock screen under
/// GDM, so GNOME gets GDM; a machine already on GDM keeps it (GDM runs the others).
fn display_manager(de: &str) -> &'static str {
    let on_gdm = readlink_f("/etc/systemd/system/display-manager.service").is_some_and(|p| p == Path::new("/usr/lib/systemd/system/gdm.service"));
    if de == "gnome" || on_gdm { "gdm" } else { "sddm" }
}

/// Stopped cleanly inside Calamares' 5400 s deadline (see the hardware step).
fn timed(argv: &[&str]) -> bool { cmd::run(&[&["timeout", "-s", "INT", "-k", "120", "5000"], argv].concat()) == 0 }

/// False when the desktop has to wait for the first online boot.
fn install_packages(disc: &Disc, de: &str, user: &str, packages: Vec<String>) -> bool {
    // our own packages (the hyprland-multicursor compositor) aren't in Arch's repos:
    // from the disc's copies, BEFORE the rest, or pacman pulls in the stock one
    let kept: Vec<String> = fs::read_dir(REPO).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    let (mut local, mut rest) = (Vec::new(), Vec::new());
    for p in packages {
        match newest(&kept, &p) {
            Some(file) => local.push(format!("{REPO}/{file}")),
            None => rest.push(p),
        }
    }
    // the fast installer is offline: anything not on the disc waits (the disc's own needs nothing)
    if cmd::env("VELOGUARD_INSTALL_OFFLINE").as_deref() == Some("1") && (!local.is_empty() || !rest.is_empty() || de == "cleanconfig") {
        println!("offline install: {de} needs downloads — the first online boot installs it");
        return false;
    }
    let mut ok = true;
    let pacman = |options: &[&'static str], more: &[String]| -> Vec<String> {
        ["pacman"].iter().chain(options).map(|s| s.to_string()).chain(more.iter().cloned()).collect()
    };
    if !local.is_empty() && !(timed(&["pacman", "-Syu", "--noconfirm"]) && cmd::run(&pacman(&["-U", "--noconfirm", "--needed"], &local)) == 0) {
        ok = false;
        println!("local package install failed (offline?) — {} stays the session for now", disc.name);
    }
    // a full -Syu, never -Sy: the disc's database is from build day (partial upgrade)
    if ok && !rest.is_empty() {
        let argv = pacman(&["-Syu", "--noconfirm", "--needed"], &rest);
        if !timed(&argv.iter().map(String::as_str).collect::<Vec<_>>()) {
            ok = false;
            println!("package install failed (offline?) — {} stays the session for now", disc.name);
        }
    }
    if ok && de == "cleanconfig" && !user.is_empty() && !timed(&["/opt/veloguard/provision/install-clean-config.sh", user]) {
        ok = false;
        println!("Clean Config build failed — {} stays until it succeeds", disc.name);
    }
    ok
}

/// NAME-<digit>…pkg.tar.zst among the files, the last by name.
fn newest<'a>(files: &'a [String], package: &str) -> Option<&'a str> {
    let ours = |f: &&String| f.strip_prefix(package).and_then(|r| r.strip_prefix('-'))
        .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()) && r.ends_with(".pkg.tar.zst"));
    files.iter().filter(ours).max().map(String::as_str)
}

/// VeloGuard's rice: the same buttons as VeloGuard Hyprland.
fn rice(de: &str, user: &str) {
    if de == "gnome" {
        // system-wide: VeloGuard's Shell extension and the tray's, dark style, wallpaper, keys
        for d in ["/etc/dconf/db/local.d", "/etc/dconf/profile"] { check(d, dir(d, 0o755)); }
        let ours = "/usr/share/veloguard/desktop/gnome";
        install(&format!("{ours}/dconf/00-veloguard"), "/etc/dconf/db/local.d/00-veloguard", 0o644);
        let profile = "/etc/dconf/profile/user";
        if !Path::new(profile).exists() {
            write(profile, "user-db:user\nsystem-db:local\n");
        } else if !files::read(profile).lines().any(|l| l == "system-db:local") {
            append(profile, "system-db:local\n");
        }
        if cmd::run(&["dconf", "update"]) != 0 { println!("dconf update failed — GNOME starts with its own defaults") }
        install(&format!("{ours}/99_veloguard.gschema.override"), "/usr/share/glib-2.0/schemas/99_veloguard.gschema.override", 0o644);
        let compiled = Command::new("glib-compile-schemas").arg("/usr/share/glib-2.0/schemas").stderr(Stdio::null()).status();
        if !compiled.is_ok_and(|s| s.success()) { println!("schemas not compiled — GNOME's login screen keeps Arch's logo") }
    }
    if !user.is_empty() && cmd::run(&["/usr/local/bin/veloguard-desktop-setup", de, user]) != 0 {
        println!("VeloGuard's {de} settings: see above");
    }
}

/// A desktop means a graphical boot (also after `headless`), and this user's default
/// session: SDDM remembers the last one; GDM reads the AccountsService record.
fn default_session(user: &str, session: &str) {
    if !Path::new(session).is_file() {
        return;
    }
    cmd::run(&["systemctl", "set-default", "graphical.target"]);
    if user.is_empty() {
        return;
    }
    check("/var/lib/sddm", dir("/var/lib/sddm", 0o755));
    write("/var/lib/sddm/state.conf", &format!("[Last]\nSession={session}\nUser={user}\n"));
    cmd::ok(&["chown", "-R", "sddm:sddm", "/var/lib/sddm"]);
    if !cmd::ok(&["pacman", "-Q", "gdm"]) {
        return;
    }
    let users = "/var/lib/AccountsService/users";
    check(users, dir(users, 0o700));
    let record = format!("{users}/{user}");
    if !Path::new(&record).is_file() { write(&record, "[User]\nSystemAccount=false\n"); }
    let kind = if session.contains("/xsessions/") { "x11" } else { "wayland" };
    for (key, value) in [("Session", name(session).trim_end_matches(".desktop")), ("SessionType", kind)] {
        write(&record, &set_key(&files::read(&record), key, value));
    }
    check(&record, fs::set_permissions(&record, std::os::unix::fs::PermissionsExt::from_mode(0o600)));
}

fn name(session: &str) -> &str { session.rsplit('/').next().unwrap_or("") }

/// In place where the key is (GNOME keeps the user's language and icon there), else under [User].
fn set_key(text: &str, key: &str, value: &str) -> String {
    let start = format!("{key}=");
    let there = text.lines().any(|l| l.starts_with(&start));
    let mut out = String::new();
    for line in text.split_inclusive('\n') {
        let (body, end) = line.strip_suffix('\n').map_or((line, ""), |b| (b, "\n"));
        if there && body.starts_with(&start) {
            out += &format!("{start}{value}{end}");
        } else if !there && body.starts_with("[User]") {
            out += &format!("{body}\n{start}{value}\n");
        } else {
            out += line;
        }
    }
    out
}

/// No desktop at all: boot to a text login. multi-user.target never pulls in
/// graphical.target, so the display manager can't start even if something enables it.
/// The disc's desktop stack goes: -Rsnu only removes what nothing else needs.
fn headless(disc: &Disc, user: &str, link: &str) -> i32 {
    // kept: the editor, the keyring the VPN apps sign in with, hardware tools, the local AI
    let keep = ["vim", "gnome-keyring", "xdg-user-dirs", "pciutils", "usbutils", "ollama"];
    cmd::run(&["systemctl", "set-default", "multi-user.target"]);
    let mut gui: Vec<String> = vec!["zenity".into(), "proton-vpn-gtk-app".into()];
    gui.extend(listed(&format!("/usr/share/veloguard/{}", disc.list)).into_iter().filter(|p| !keep.contains(&p.as_str())));
    let installed: Vec<&str> = gui.iter().map(String::as_str).filter(|p| cmd::ok(&["pacman", "-Q", p])).collect();
    if !installed.is_empty() && cmd::run(&[&["pacman", "-Rsnu", "--noconfirm"], &installed[..]].concat()) != 0 {
        println!("some desktop packages stay installed (still needed by others) — headless anyway");
    }
    for f in [PENDING, "/var/lib/sddm/state.conf"] { let _ = fs::remove_file(f); }
    if !link.is_empty() && !ssh_link::setup(link, user) {
        return 1;
    }
    println!("desktop step done: headless (boots to multi-user.target, text login)");
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flavour_settings_and_the_accounts_record() {
        assert_eq!([r#"DESKTOP="gnome""#, "DESKTOP=i3", r#"DESKTOP="a b"  "#, r#"DESKTOP="x" # c"#, "DESKTOP_NAME=y"].map(|l| fconf(l, "DESKTOP")),
                   [Some("gnome"), Some("i3"), Some("a b"), None, None]);
        assert_eq!(set_key("[User]\nSession=a\nIcon=i\n", "Session", "b"), "[User]\nSession=b\nIcon=i\n");
        assert_eq!(set_key("[User]\nIcon=i\n", "Session", "b"), "[User]\nSession=b\nIcon=i\n");
        let files = ["hyprland-multicursor-1-1.pkg.tar.zst", "hyprland-multicursor-2-1.pkg.tar.zst", "hyprland-multicursor-git-3.pkg.tar.zst"].map(String::from);
        assert_eq!(newest(&files, "hyprland-multicursor"), Some("hyprland-multicursor-2-1.pkg.tar.zst"));
    }
}
