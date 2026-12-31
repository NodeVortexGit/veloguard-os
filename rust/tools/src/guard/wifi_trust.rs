//! veloguard-wifi-trust trust|untrust — mark the CURRENT network trusted or
//! untrusted in the guard's trust store, and bring the VPN up on an untrusted
//! one. Runs privileged (pkexec; polkit rule 49-veloguard-wifi-trust), so it
//! shares the SYSTEM store with the auto-protect dispatcher. It also keeps the
//! world-readable /var/lib/veloguard/trusted-ssids, which the quick-settings
//! toggle reads without a privileged call: this tool only writes.
//!
//! For the UI it prints  trusted | trusted-vpn-off | untrusted | untrusted-no-vpn | no-wifi | no-id
//!   trusted-vpn-off = trusted, and the VPN auto-protect had raised for it went down
use std::fs::{OpenOptions, Permissions};
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::{guard_home, netid};
use crate::cmd;

const STATE: &str = "/var/lib/veloguard";
const LIST: &str = "/var/lib/veloguard/trusted-ssids";
const VPN: &str = "/usr/local/bin/veloguard-vpn"; // absolute: pkexec's PATH omits /usr/local/bin

/// The list without this network: whole lines, compared byte for byte.
fn without(list: &[u8], ssid: &str) -> Vec<u8> {
    let lines = list.strip_suffix(b"\n").unwrap_or(list).split(|b| *b == b'\n').filter(|_| !list.is_empty());
    lines.filter(|l| *l != ssid.as_bytes()).flat_map(|l| [l, b"\n"].concat()).collect()
}

/// The new list takes the old one's place in one step.
fn remove(ssid: &str) {
    if !Path::new(LIST).is_file() { return; }
    let new = format!("{LIST}.tmp");
    let done = std::fs::read(LIST).and_then(|old| std::fs::write(&new, without(&old, ssid))).and_then(|()| std::fs::rename(&new, LIST));
    if done.is_err() { let _ = std::fs::remove_file(&new); }
}

fn publish() { let _ = std::fs::set_permissions(LIST, Permissions::from_mode(0o644)); }

fn append(text: &[u8]) {
    let done = OpenOptions::new().append(true).create(true).open(LIST).and_then(|mut f| f.write_all(text));
    if let Err(e) = done { eprintln!("veloguard-wifi-trust: {LIST}: {e}"); }
}

pub fn main(args: &[String]) -> i32 {
    // SAFETY: no other thread exists yet
    unsafe { std::env::set_var("VELOGUARD_STATE", STATE) };
    let home = guard_home();
    let _ = std::fs::create_dir_all(STATE);
    // Wi-Fi or wired: trust is stored under the network's key — the SSID, or
    // "wired:<gateway MAC>" for a cable. A wired network whose router can't be
    // identified ("wired:unknown") can't be trusted: "no-id".
    let net = netid(home.join("bin/veloguard-netid"));
    let Some(net) = net.filter(|n| matches!(n.kind.as_str(), "wifi" | "wired")) else {
        println!("no-wifi");
        return 0;
    };
    if net.key == "wired:unknown" || net.key.is_empty() {
        println!("no-id");
        return 0;
    }
    let (ssid, security) = (net.key.as_str(), if net.security.is_empty() { "open" } else { &net.security });
    // the guard's own trust store; the SSID is only ever an argument (whoever runs the access point chose it)
    let guard = home.join("bin/veloguard").to_string_lossy().into_owned();
    let remember = |how| cmd::ok(&[&guard, "net", "--ssid", ssid, "--security", security, "--remember", how]);
    match args.first().map(String::as_str) {
        Some("trust") => {
            remember("trusted");
            remove(ssid);
            append(format!("{ssid}\n").as_bytes());
            publish();
            // only a VPN auto-protect raised goes down; one the person chose stays
            println!("{}", if cmd::out(&[VPN, "drop-auto"]) == "dropped" { "trusted-vpn-off" } else { "trusted" });
        }
        Some("untrust") => {
            remember("untrusted");
            remove(ssid);
            append(b"");
            publish();
            // Auto-protect: the default VPN up. Any failure — none configured, dead
            // tunnel, the app wants a sign-in — means this network is NOT protected.
            println!("{}", if cmd::ok(&[VPN, "autoconnect", ssid]) { "untrusted" } else { "untrusted-no-vpn" });
        }
        _ => {
            eprintln!("usage: veloguard-wifi-trust trust|untrust");
            return 1;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_whole_name_leaves_the_list() {
        assert_eq!(without(b"Cafe\nCafe:Guest\n-f/etc/shadow\n\nCafe", "Cafe"), b"Cafe:Guest\n-f/etc/shadow\n\n");
        assert_eq!(without(b"", "x"), b"");
        assert_eq!(without(b"x\n", "x"), b"");
        assert_eq!(without(b"\n", "x"), b"\n");
    }
}
