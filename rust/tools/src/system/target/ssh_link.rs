//! The headless SSH link (veloguard-ssh-link): this machine's own key, the link's
//! settings, sshd reachable through the link only, and the service that keeps
//! looking for the computer until it answers.
use std::fs;
use std::path::Path;

use super::{check, dir, write};
use crate::{cmd, files};

/// user@host[:port] → (user@host, port, host). The same rule as the installer's page;
/// it also keeps the value safe to write into the settings.
fn parse(link: &str) -> Option<(&str, &str, &str)> {
    let (user, rest) = link.split_once('@')?;
    let (host, port) = match rest.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (rest, None),
    };
    let chars = |s: &str, extra: &[u8]| s.bytes().all(|b| b.is_ascii_alphanumeric() || extra.contains(&b));
    let user_ok = (1..=64).contains(&user.len()) && chars(user, b"._-") && !user.starts_with(['.', '-']);
    let host_ok = (1..=254).contains(&host.len()) && chars(host, b".-") && !host.starts_with(['.', '-']) && !host.ends_with(['.', '-']);
    let port_ok = port.is_none_or(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    (user_ok && host_ok && port_ok).then(|| (&link[..user.len() + 1 + host.len()], port.unwrap_or("22"), host))
}

/// False when it can't go on at all (the step fails then).
pub fn setup(link: &str, user: &str) -> bool {
    let Some((target, port, host)) = parse(link) else {
        println!("SSH link: '{link}' is not user@host[:port] — skipped");
        return true;
    };
    if !port.parse::<u32>().is_ok_and(|p| (1..=65535).contains(&p)) {
        println!("SSH link: bad port {port} — skipped");
        return true;
    }
    // a tunnel port per machine, so several headless boxes can link to one computer
    let id: String = files::read("/etc/machine-id").chars().take(4).collect();
    let id = id.trim_end_matches('\n');
    let Some(number) = (if id.is_empty() { Some(0) } else { u32::from_str_radix(id, 16).ok() }) else {
        eprintln!("SSH link: /etc/machine-id is not a machine id");
        return false;
    };
    let tunnel = 22000 + number % 1000;

    let state = "/var/lib/private/veloguard-ssh-link";
    for d in ["/var/lib/private", state] { check(d, dir(d, 0o700)); }
    let key = format!("{state}/id_ed25519");
    if !Path::new(&key).is_file() {
        let name = fs::read_to_string("/etc/hostname").map_or("headless".into(), |h| h.trim_end_matches('\n').to_string());
        cmd::run(&["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", &format!("veloguard-link@{name}"), "-f", &key]);
    }
    check("/etc/veloguard", dir("/etc/veloguard", 0o755));
    write("/etc/veloguard/ssh-link.conf", &format!(
        "# Written by the installer (headless SSH link). See: veloguard-ssh-link status\nTARGET={target}\nSSH_PORT={port}\nTUNNEL_PORT={tunnel}\nBOX_USER={user}\n"));

    // sshd answers only through the link's tunnel, never on the network
    check("/etc/ssh/sshd_config.d", dir("/etc/ssh/sshd_config.d", 0o755));
    write("/etc/ssh/sshd_config.d/20-veloguard-link.conf", SSHD);
    cmd::run(&["systemctl", "enable", "sshd.service", "veloguard-ssh-link.service", "veloguard-ssh-link-issue.path"]);
    how_to(user, target, host, tunnel);
    println!("SSH link → {target} (port {port}); reverse tunnel on its localhost:{tunnel}");
    true
}

/// The how-to, where the user will look first.
fn how_to(user: &str, target: &str, host: &str, tunnel: u32) {
    let passwd = cmd::out(&["getent", "passwd", user]);
    let home = passwd.split(':').nth(5).unwrap_or("");
    if home.is_empty() || !Path::new(home).is_dir() {
        return;
    }
    let note = format!("{home}/veloguard-ssh-link.txt");
    let text = format!(
        "This machine links itself to {target} over SSH (veloguard-ssh-link.service).\n\n1. Once, here:   sudo veloguard-ssh-link authorize\n   \
         (check {host}'s fingerprint, type its password once; its public keys are\n   copied here, since this machine's sshd takes keys only)\n\
         2. Then, ON {target}:   ssh -p {tunnel} {user}@localhost   (or port {} after an unclean drop)\n\nStatus any time: veloguard-ssh-link status\n", tunnel + 1000);
    cmd::feed(&["runuser", "-u", user, "--", "tee", &note], text.as_bytes());
}

const SSHD: &str = "# VeloGuardOS headless SSH link: sshd listens on localhost only — the linked
# computer reaches it through the link's reverse tunnel — and takes keys only
# (`sudo veloguard-ssh-link authorize` brings that computer's public keys
# here). Every tunnel connection arrives from 127.0.0.1, so passwords would be
# exposed to anyone who can reach the tunnel's far end. Delete this file to
# also allow SSH from the local network.
ListenAddress 127.0.0.1
ListenAddress ::1
PermitRootLogin no
PasswordAuthentication no
KbdInteractiveAuthentication no
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_is_user_at_host_and_maybe_a_port() {
        assert_eq!(parse("a@b"), Some(("a@b", "22", "b")));
        assert_eq!(parse("me_1@my-pc.local:2222"), Some(("me_1@my-pc.local", "2222", "my-pc.local")));
        for bad in ["a", "@b", "a@", "-a@b", "a@b-", "a@b:", "a@b:123456", "a b@c", "a@b@c", "a@b:1:2", "a@b;reboot"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }
}
