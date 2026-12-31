//! veloguard-netwatch — run on every new connection (the NetworkManager hook):
//! reads the network's trust key and security, hands them to the guard's
//! classifier and lets it decide: trusted → nothing; untrusted/open → VPN;
//! unknown → fail safe (VPN). Root has no home, so decisions live in a system
//! state folder.
use super::{guard_home, netid};
use crate::cmd;

pub fn main(_: &[String]) -> i32 {
    let state = cmd::env_or("VELOGUARD_STATE", "/var/lib/veloguard");
    // SAFETY: no other thread exists yet
    unsafe { std::env::set_var("VELOGUARD_STATE", state) };
    let home = guard_home();
    if !cmd::have("nmcli") {
        eprintln!("nmcli not found");
        return 0;
    }
    // Wi-Fi or wired, one identity. Wired networks are keyed "wired:<gateway
    // MAC>": unknown → the guard fails safe and raises the VPN, exactly like an
    // unknown Wi-Fi. "wired:unknown" (no gateway MAC) is never trusted.
    let Some(net) = netid(home.join("bin/veloguard-netid")) else { return 1 };
    if !matches!(net.kind.as_str(), "wifi" | "wired") { return 0; } // offline: nothing to do
    let security = if net.security.is_empty() { "open" } else { &net.security };
    let guard = home.join("bin/veloguard").to_string_lossy().into_owned();
    cmd::exec(&[&guard, "net", "--ssid", &net.key, "--security", security, "--yes", "--apply"])
}
