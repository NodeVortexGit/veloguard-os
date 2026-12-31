//! veloguard-install-vpn-apps — Proton VPN's official app, the one provider app
//! the guard menu and auto-protect connect through (veloguard-vpn connect proton).
//! Run by the installer for the new account:
//!   sudo install-vpn-apps.sh [--user NAME] [--headless | --desktop NAME] [proton]
//! Proton is the only VPN provider VeloGuard supports; any WireGuard server
//! still works through `veloguard-vpn import <file>`.
use super::{Step, exists_user, first_person, need_root, say, warn};
use crate::cmd;

const HELP: &str = "
install-vpn-apps.sh — Proton VPN's official app, the one provider app the guard
menu and auto-protect connect through (veloguard-vpn connect proton).
Run by the installer (Calamares, in the target chroot) for the new account:

  sudo install-vpn-apps.sh [--user NAME] [--headless | --desktop NAME] [proton]

  proton     Arch [extra]: proton-vpn-gtk-app + proton-vpn-cli (CLI only headless)

Proton is the only VPN provider VeloGuard supports (NordVPN and Surfshark were
dropped in 0.2). Any WireGuard server still works through
`veloguard-vpn import <file>`. Signing in to the app is yours, once —
VPN… ▸ Connect: Proton VPN walks you through it.";

pub fn main(args: &[String]) -> Step {
    need_root("run as root")?;
    let (mut user, mut headless, mut want) = (String::new(), false, Vec::new());
    let mut rest = args.iter().map(String::as_str);
    while let Some(a) = rest.next() {
        match a {
            "--user" => user = rest.next().unwrap_or("").into(),
            "--headless" => headless = true,
            "--desktop" => headless |= rest.next() == Some("headless"), // the installer's Desktop page
            "-h" | "--help" => {
                println!("{}", &HELP[1..]);
                return Ok(());
            }
            o if o.starts_with('-') => {
                warn(&format!("unknown option {o}"));
                return Err(2);
            }
            app => want.push(app),
        }
    }
    if user.is_empty() { user = cmd::env_or("SUDO_USER", ""); }
    if user.is_empty() { user = first_person(); }
    if !exists_user(&user) || user == "root" {
        warn("pass --user NAME (the desktop account)");
        return Err(1);
    }
    if want.is_empty() { want.push("proton"); }

    let mut failed = Vec::new();
    for app in want {
        match app {
            "proton" => {}
            "nord" | "surfshark" => {
                say(&format!("{app}: no longer supported — Proton is VeloGuard's VPN (skipped)"));
                continue;
            }
            _ => {
                warn(&format!("unknown VPN app '{app}'"));
                failed.push(app);
                continue;
            }
        }
        say(&format!("installing the {app} VPN app…"));
        let mut argv = vec!["timeout", "-s", "INT", "-k", "30", "900", "pacman", "-S", "--noconfirm", "--needed"];
        if !headless { argv.push("proton-vpn-gtk-app"); }
        argv.push("proton-vpn-cli");
        if cmd::pacman(|| cmd::run(&argv)) == 0 {
            say(&format!("{app}: ready"));
        } else {
            warn(&format!("{app}: not installed"));
            failed.push(app);
        }
    }
    if failed.is_empty() {
        say("Proton VPN ready — sign in once from VPN… ▸ Connect");
        return Ok(());
    }
    warn(&format!("not installed: {} — later: veloguard-vpn app proton install", failed.join(" ")));
    Err(1)
}
