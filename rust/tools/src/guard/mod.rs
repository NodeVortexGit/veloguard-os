//! The guard's own tools (VPN, Wi-Fi, firewall, updates at boot), and what
//! several of them do the same way.
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::{Alone, Tool, base, cmd, util};

pub mod arm_offline_update;
mod bulgarian_mode;
mod hooks;
mod firewall;
mod localpkg_check;
mod netwatch;
mod privacy_optout;
mod restart_check;
mod speedtest;
mod ssh_link;
mod staged_kernel;
mod update;
pub mod vpn;
mod vpn_autoprotect;
mod vpn_ui;
mod wifi_autodetect;
mod wifi_doctor;
pub mod wifi_trust;

macro_rules! provision { ($n:literal) => { concat!("/opt/veloguard/provision/", $n) } }
macro_rules! local { ($n:literal) => { concat!("/usr/local/bin/", $n) } }

pub const TOOLS: &[Tool] = &[
    Tool { name: "veloguard-aarch64-kernel", links: &[provision!("veloguard-aarch64-kernel")], what: "Arch Linux ARM's kernel under the names boot reads", run: hooks::aarch64_kernel },
    Tool { name: "veloguard-apply-staged-kernel", links: &[provision!("veloguard-apply-staged-kernel"), local!("veloguard-apply-staged-kernel")], what: "install the staged kernel (the offline-update boot)", run: staged_kernel::main },
    Tool { name: "veloguard-bulgarian-mode", links: &[local!("veloguard-bulgarian-mode")], what: "Bulgarian wallpapers and music", run: bulgarian_mode::main },
    Tool { name: "veloguard-firewall", links: &[provision!("veloguard-firewall")], what: "the zero-trust firewall and the guard's blocklist", run: firewall::main },
    Tool { name: "veloguard-firstboot", links: &[provision!("veloguard-firstboot")], what: "the setup wizard, once", run: hooks::firstboot },
    Tool { name: "veloguard-honeypot-net", links: &[provision!("veloguard-honeypot-net")], what: "the honeypot's way through the firewall", run: firewall::honeypot },
    Tool { name: "veloguard-localpkg-check", links: &[provision!("veloguard-localpkg-check")], what: "can our own packages still load their libraries?", run: localpkg_check::main },
    Tool { name: "veloguard-netwatch", links: &[local!("veloguard-netwatch")], what: "protect this network if it isn't trusted", run: netwatch::main },
    Tool { name: "veloguard-nm-dispatcher", links: &[provision!("veloguard-nm-dispatcher"), "/etc/NetworkManager/dispatcher.d/90-veloguard"], what: "NetworkManager's hook: a network came up", run: hooks::nm_dispatcher },
    Tool { name: "veloguard-privacy-optout", links: &[provision!("veloguard-privacy-optout.sh")], what: "data-broker opt-outs", run: privacy_optout::main },
    Tool { name: "veloguard-restart-check", links: &[provision!("veloguard-restart-check"), local!("veloguard-restart-check")], what: "restart, offering a staged update", run: restart_check::main },
    Tool { name: "veloguard-speedtest", links: &[local!("veloguard-speedtest"), local!("speedtest")], what: "Ookla's Speedtest CLI, fetched and checked", run: speedtest::main },
    Tool { name: "veloguard-ssh-link", links: &[provision!("veloguard-ssh-link"), local!("veloguard-ssh-link")], what: "the headless SSH link", run: ssh_link::main },
    Tool { name: "veloguard-update", links: &[local!("veloguard-update")], what: "veloguard update", run: update::main },
    Tool { name: "veloguard-vpn-autoprotect", links: &[local!("veloguard-vpn-autoprotect")], what: "at login: the VPN app on an untrusted network", run: vpn_autoprotect::main },
    Tool { name: "veloguard-vpn-ui", links: &[local!("veloguard-vpn-ui")], what: "import a VPN config from the desktop", run: vpn_ui::main },
    Tool { name: "veloguard-wifi-autodetect", links: &[local!("veloguard-wifi-autodetect")], what: "drivers for Wi-Fi hardware that has none", run: wifi_autodetect::main },
    Tool { name: "veloguard-wifi-doctor", links: &[local!("veloguard-wifi-doctor")], what: "why Wi-Fi doesn't work", run: wifi_doctor::main },
];

pub const ALONE: &[Alone] = &[
    Alone { name: "veloguard-arm-offline-update", links: &[local!("veloguard-arm-offline-update"), provision!("veloguard-arm-offline-update")] },
    Alone { name: "veloguard-vpn", links: &[local!("veloguard-vpn")] },
    Alone { name: "veloguard-wifi-trust", links: &[local!("veloguard-wifi-trust")] },
];

/// The folder our programs are in (/opt/veloguard/bin): where a link to us leads.
fn here() -> PathBuf { std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| "/opt/veloguard/bin".into()) }

/// A VeloGuard program next to us.
fn sibling(name: &str) -> String { here().join(name).to_string_lossy().into_owned() }

/// $VELOGUARD_HOME (/opt/veloguard); when that isn't there, the tree we're in.
fn guard_home() -> PathBuf {
    let home = PathBuf::from(cmd::env_or("VELOGUARD_HOME", "/opt/veloguard"));
    if home.is_dir() { home } else { here().parent().map_or(home, Path::to_path_buf) }
}

/// The path this tool was started by (a script's $0), to start it again.
fn called_as(name: &str) -> String {
    let first = std::env::args_os().next().unwrap_or_default().to_string_lossy().into_owned();
    if base(&first) != name { return sibling(name); }
    if first.contains('/') { first } else { util::which(&first).map_or_else(|| sibling(name), |p| p.to_string_lossy().into_owned()) }
}

/// What veloguard-netid says: the network's kind, trust key, name and security.
struct Net { kind: String, key: String, label: String, security: String }

/// None when it says no whole line. An empty field stays empty (bash's `read` moved the next one up).
fn netid(program: impl AsRef<OsStr>) -> Option<Net> {
    let out = Command::new(program).arg("--resolve").stderr(std::process::Stdio::null()).output().map(|o| o.stdout).unwrap_or_default();
    let out = String::from_utf8_lossy(&out);
    let mut field = out.split_once('\n')?.0.split('\t').map(str::to_string);
    let mut next = || field.next().unwrap_or_default();
    Some(Net { kind: next(), key: next(), label: next(), security: next() })
}

/// The device the default route leaves through (`ip -o route get 1.1.1.1`).
fn route_device(route: &str) -> String {
    let devices: Vec<&str> = route.lines().filter_map(|l| l.rsplit_once(" dev ").map(|(_, d)| d.split(' ').next().unwrap_or(""))).collect();
    devices.join("\n")
}

fn is_tunnel(link: &str) -> bool {
    link.lines().any(|l| l.starts_with(char::is_whitespace) && matches!(l.trim_start().split(' ').next(), Some("wireguard" | "tun")))
}

/// A VPN already carries the traffic: the default route leaves through a
/// WireGuard/tun device. (Not just "some tunnel exists": a mesh VPN like
/// Tailscale/NetBird/ZeroTier is one too, but doesn't protect browsing.)
fn vpn_active() -> bool {
    let device = route_device(&cmd::out(&["ip", "-o", "route", "get", "1.1.1.1"]));
    !device.is_empty() && is_tunnel(&cmd::out(&["ip", "-d", "link", "show", "dev", &device]))
}

/// `$(argv… 2>&1)`: the exit code, and both outputs in the order they were written.
fn merged<S: AsRef<OsStr>>(argv: &[S]) -> (i32, Vec<u8>) {
    let Ok((mut read, write)) = std::io::pipe() else { return (126, Vec::new()) };
    let mut c = Command::new(argv[0].as_ref());
    c.args(&argv[1..]);
    let child = write.try_clone().and_then(|other| c.stdout(write).stderr(other).spawn());
    drop(c); // it holds the pipe's writing ends: without this the reading never ends
    let mut all = Vec::new();
    match child {
        Ok(mut child) => {
            let _ = read.read_to_end(&mut all);
            (child.wait().ok().and_then(|s| s.code()).unwrap_or(128), all)
        }
        Err(e) => {
            let why = if e.kind() == std::io::ErrorKind::NotFound { "command not found".into() } else { e.to_string() };
            (127, format!("{}: {why}\n", argv[0].as_ref().to_string_lossy()).into_bytes())
        }
    }
}

fn sha256(path: impl AsRef<Path>) -> Option<String> {
    let mut hash = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path).ok()?, &mut hash).ok()?;
    Some(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// `install -m MODE` of these bytes: whatever was there goes, and the new file
/// never has more rights than it ends with.
fn install(data: &[u8], to: impl AsRef<Path>, mode: u32) -> std::io::Result<()> {
    let to = to.as_ref();
    match std::fs::remove_file(to) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(to)?;
    f.write_all(data)?;
    f.set_permissions(std::fs::Permissions::from_mode(mode))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_route_and_its_device() {
        assert_eq!(route_device("1.1.1.1 dev wg0 table 51820 src 10.0.0.2 uid 0 \\ cache"), "wg0");
        assert_eq!(route_device("1.1.1.1 via 192.168.1.1 dev wlan0"), "wlan0");
        assert_eq!(route_device("RTNETLINK answers: unreachable"), "");
        assert!(is_tunnel("3: wg0: <UP>\n    link/none\n    wireguard addrgenmode none") && is_tunnel("    tun type tun"));
        assert!(!is_tunnel("2: wlan0: tun \n    link/ether aa\n    tunnel6"));
    }
}
