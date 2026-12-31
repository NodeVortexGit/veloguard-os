//! veloguard-desktop-setup — put VeloGuard's rice for a desktop into an
//! account: the configs that give niri, i3, Xfce and COSMIC the same buttons
//! as VeloGuard Hyprland (GNOME's come system-wide: the VeloGuard Shell
//! extension + /etc/dconf/db/local.d/00-veloguard). Files the account already
//! has are never replaced — remove one to get VeloGuard's back. Usage below.
use std::fs::OpenOptions;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::{command, silent};
use crate::{cmd, files, util};

const SHARE: &str = "/usr/share/veloguard/desktop";
const SELF: &str = "/usr/local/bin/veloguard-desktop-setup";

const USAGE: &str = "\
veloguard-desktop-setup — put VeloGuard's rice for a desktop into an
account: the configs that give niri, i3, Xfce and COSMIC the same buttons
as VeloGuard Hyprland (GNOME's come system-wide: the VeloGuard Shell
extension + /etc/dconf/db/local.d/00-veloguard). Files the account already
has are never replaced — remove one to get VeloGuard's back.

  veloguard-desktop-setup DESKTOP              # into your own account
  sudo veloguard-desktop-setup DESKTOP USER    # into USER's (and /etc/skel)
  veloguard-desktop-setup --session DESKTOP    # at login (autostart): what
                                               # needs the running session, once

DESKTOP: niri | i3 | xfce | cosmic | gnome | hyprland | cleanconfig";

const KNOWN: &[&str] = &["niri", "i3", "xfce", "cosmic", "gnome", "hyprland", "cleanconfig", "headless"];

fn say(line: &str) { println!("[veloguard-desktop] {line}"); }

fn report(path: &Path, result: std::io::Result<()>) {
    if let Err(e) = result { eprintln!("veloguard-desktop-setup: {}: {e}", path.display()); }
}

/// A file, only where there is none yet; its mode as the source's, under the umask.
fn copy_file(src: &Path, dest: &Path) {
    let Ok(mut from) = std::fs::File::open(src) else { return };
    if dest.exists() { return; }
    let mut copy = || -> std::io::Result<()> {
        std::fs::create_dir_all(dest.parent().unwrap_or(Path::new("/")))?;
        let mode = from.metadata()?.permissions().mode() & 0o777;
        let mut to = OpenOptions::new().write(true).create_new(true).mode(mode).open(dest)?;
        std::io::copy(&mut from, &mut to).map(drop)
    };
    report(dest, copy());
}

/// The plain files under a folder.
fn files_under(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(t) if t.is_dir() => files_under(&entry.path(), found),
            Ok(t) if t.is_file() => found.push(entry.path()),
            _ => {}
        }
    }
}

/// A file, or a folder's files (not its README).
fn copy_new(src: &str, dest: PathBuf) {
    let src = Path::new(SHARE).join(src);
    if !src.is_dir() { return copy_file(&src, &dest); }
    let mut found = Vec::new();
    files_under(&src, &mut found);
    for file in found {
        let Ok(under) = file.strip_prefix(&src) else { continue };
        if under != Path::new("README.md") { copy_file(&file, &dest.join(under)); }
    }
}

/// The bar has its own button for it.
fn hide_autostart(dir: &Path, name: &str) {
    let file = dir.join(name);
    if file.exists() { return; }
    let entry = format!("[Desktop Entry]\nType=Application\nName={}\nHidden=true\n", name.trim_end_matches(".desktop"));
    report(&file, std::fs::create_dir_all(dir).and_then(|()| std::fs::write(&file, entry)));
}

/// The per-account files of a desktop under `root` (a home folder, or /etc/skel).
fn put_files(root: &str, de: &str) {
    let c = Path::new(&format!("{root}/.config")).to_path_buf();
    let hide_tray = || {
        hide_autostart(&c.join("autostart"), "nm-applet.desktop");
        hide_autostart(&c.join("autostart"), "blueman.desktop");
    };
    match de {
        "niri" => copy_new("niri/config.kdl", c.join("niri/config.kdl")),
        "i3" => {
            copy_new("i3/config", c.join("i3/config"));
            copy_new("polybar/config.ini", c.join("polybar/config.ini"));
            copy_new("rofi/config.rasi", c.join("rofi/config.rasi"));
            copy_new("dunst/dunstrc", c.join("dunst/dunstrc"));
            let drop_ins = c.join("dunst/dunstrc.d");
            report(&drop_ins, std::fs::create_dir_all(&drop_ins));
            let theme = drop_ins.join("50-veloguard-theme.conf");
            if !theme.exists() && !theme.is_symlink() {
                report(&theme, std::os::unix::fs::symlink("../../veloguard/generated/dunst.conf", &theme));
            }
            // Wi-Fi and Bluetooth have their own buttons on the bar
            hide_tray();
        }
        "xfce" => {
            copy_new("xfce/xfce4-panel.xml", c.join("xfce4/xfconf/xfce-perchannel-xml/xfce4-panel.xml"));
            copy_new("xfce/xsettings.xml", c.join("xfce4/xfconf/xfce-perchannel-xml/xsettings.xml"));
            copy_new("rofi/config.rasi", c.join("rofi/config.rasi"));
            hide_tray();
        }
        "cosmic" => copy_new("cosmic", c.join("cosmic")),
        _ => {}
    }
}

/// VeloGuard's keys, added to Xfce's own.
const KEYS: &[(&str, &str)] = &[
    ("<Shift><Super>g", "veloguard-guard-menu"), ("<Shift><Super>v", "veloguard-guard-menu vpn"), ("<Shift><Super>a", "veloguard-agent"),
    ("<Shift><Super>e", "veloguard-agent ask"), ("<Super>u", "veloguard-quickpanel"), ("<Super>x", "veloguard-powermenu"),
    ("<Shift><Super>t", "veloguard-theme menu"), ("<Super>l", "veloguard-session lock"), ("<Primary><Super>v", "veloguard-session clipboard"),
    ("<Shift><Super>o", "veloguard-sound next"),
];

fn home() -> String { util::home().to_string_lossy().into_owned() }

/// Once per account and desktop, inside the running session.
fn session_setup(de: &str) {
    let mine = PathBuf::from(format!("{}/.config/veloguard", home()));
    let mark = mine.join(format!("desktop-{de}.done"));
    if mark.exists() { return; }
    report(&mine, std::fs::create_dir_all(mark.parent().unwrap_or(&mine)));
    put_files(&home(), de);
    if ["niri", "i3", "cosmic", "xfce"].contains(&de) {
        // GTK 4 / libadwaita apps follow this; GTK 3 apps the settings.ini
        super::hush(&["gsettings", "set", "org.gnome.desktop.interface", "color-scheme", "prefer-dark"]);
        let gtk = PathBuf::from(format!("{}/.config/gtk-3.0", home()));
        let ini = gtk.join("settings.ini");
        if !ini.exists() {
            report(&ini, std::fs::create_dir_all(&gtk).and_then(|()| std::fs::write(&ini, "[Settings]\ngtk-application-prefer-dark-theme=1\n")));
        }
    }
    if de == "xfce" {
        for (key, run) in KEYS {
            let property = format!("/commands/custom/{key}");
            if silent(&["xfconf-query", "-c", "xfce4-keyboard-shortcuts", "-p", &property]) == 0 { continue; }
            let set = ["xfconf-query", "-c", "xfce4-keyboard-shortcuts", "-p", &property, "-n", "-t", "string", "-s", run];
            super::status(command(&set).stdin(Stdio::null()));
        }
        cmd::run(&["veloguard-session", "wallpaper"]);
    }
    report(&mark, super::touch(&mark));
}

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map(String::as_str).filter(|a| !a.is_empty());
    match arg(0) {
        Some("--session") => match arg(1) {
            Some(de) => session_setup(de),
            None => session_setup(&super::captured(&["veloguard-session", "de"]).1),
        },
        None | Some("-h" | "--help") => {
            println!("{USAGE}");
            return 2;
        }
        Some(de) if !KNOWN.contains(&de) => {
            say(&format!("unknown desktop '{de}'"));
            return 2;
        }
        Some(de) => match arg(1) {
            Some(user) => {
                if !cmd::is_root() {
                    say("run as root to set up another account");
                    return 1;
                }
                if !files::account(user).is_some_and(|a| Path::new(&a.home).is_dir()) {
                    say(&format!("no home for {user}"));
                    return 1;
                }
                put_files("/etc/skel", de);
                if cmd::run(&["runuser", "-u", user, "--", SELF, de]) != 0 { return 1; }
                say(&format!("{de}: VeloGuard's buttons and look set up for {user}"));
            }
            None => {
                put_files(&home(), de);
                // the theme's colour files (rofi, polybar, dunst, i3, niri) right away,
                // so the very first login already has them
                cmd::ok(&["veloguard-theme", "ensure"]);
            }
        },
    }
    0
}
