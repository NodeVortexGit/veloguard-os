//! veloguard-vpn-autoprotect — the login half of Wi-Fi auto-protect when the
//! default VPN is the Proton VPN APP. At boot the NetworkManager hook protects
//! an untrusted network before anyone logs in — but an app, signed in per user,
//! can only connect inside a desktop session. So "connect the default" runs
//! once more here, at login (Hyprland's autostart and /etc/xdg/autostart).
//!
//! Does nothing unless: the default is an app, we're on a network that isn't
//! trusted, and no VPN is up yet.
use super::{netid, vpn_active};
use crate::{cmd, files};

pub fn main(_: &[String]) -> i32 {
    let trusted = cmd::env_or("VELOGUARD_TRUSTED_LIST", "/var/lib/veloguard/trusted-ssids");
    if !std::fs::metadata("/etc/veloguard/vpn-default-app").is_ok_and(|m| m.len() > 0) { return 0; }
    // the passwordless polkit rule is wheel-only
    if !cmd::feed(&["id", "-nG"], b"").1.split_whitespace().any(|g| g == "wheel") { return 0; }
    cmd::sleep(10.0); // let NetworkManager and the session bus settle
    // Wi-Fi or wired: an unknown cable is protected just like an unknown Wi-Fi.
    let Some(net) = netid("/opt/veloguard/bin/veloguard-netid").filter(|n| matches!(n.kind.as_str(), "wifi" | "wired")) else { return 0 };
    if files::read(&trusted).lines().any(|l| l == net.key) || vpn_active() { return 0; }
    let name = if net.label.is_empty() { &net.key } else { &net.label };
    if cmd::ok(&["pkexec", "/usr/local/bin/veloguard-vpn", "autoconnect", &net.key]) {
        cmd::run(&["notify-send", "VeloGuard VPN", &format!("Untrusted network ({name}) — protected through your VPN app")]);
    } else {
        cmd::run(&["notify-send", "-u", "critical", "VeloGuard VPN",
                   &format!("Untrusted network ({name}) and your VPN app couldn't connect — VPN… in the guard menu")]);
    }
    0
}
