//! The kernel plane — the only code allowed to touch nftables, the VPN and a
//! quarantined process.
//!
//! It drives the in-kernel netfilter engine through `nft`. The default is a
//! DRY RUN: it says exactly what it *would* run. Touching the real firewall
//! needs apply=true and (usually) root.

use crate::actions::{self, Action, ActionType};
use crate::{authchan, ip, microvm, shlex, sys, vlayer};
use std::net::{SocketAddr, TcpStream};
use std::path::PathBuf;
use std::time::Duration;

const TABLE: &[&str] = &["inet", "veloguard"];
const SET: &str = "blocklist"; // ipv4_addr
const SET6: &str = "blocklist6"; // ipv6_addr — an inet table still needs one set per family
const QUARANTINE_DIR: &str = "/run/veloguard/quarantine"; // /run is tmpfs == RAM
/// Provider apps (signed in once by the person) serve a VPN target when no
/// WireGuard profile of that name exists; bin/veloguard-vpn drives them as the
/// desktop user and checks the connection.
const APP_PROVIDERS: &[&str] = &["proton"];

pub struct Executor {
    pub apply: bool,
    /// AI/agent/MCP actions arrive SEALED (dispatch does it). The command line
    /// a person runs builds a plain one: that's the operator, not the AI.
    seal: Option<(Action, String)>,
    wg_dir: PathBuf,        // where wg-quick reads <profile>.conf
    default_app: PathBuf,   // which provider app the default VPN is
    vpn_helper: String,     // fixed: never overridable from a root process's environment
}

type Res = Result<String, String>;

/// bin/veloguard-vpn, next to this program's own folder.
pub fn vpn_helper() -> String {
    crate::guard_home().join("bin/veloguard-vpn").to_string_lossy().into_owned()
}

impl Executor {
    pub fn new(apply: bool) -> Self {
        Executor { apply, seal: None, wg_dir: "/etc/wireguard".into(), default_app: "/etc/veloguard/vpn-default-app".into(),
                   vpn_helper: vpn_helper() }
    }

    /// For an action the policy approved: `token` must be the guard's seal of it.
    pub fn sealed(apply: bool, action: &Action, token: String) -> Self {
        Executor { seal: Some((action.clone(), token)), ..Self::new(apply) }
    }

    /// On a sealed channel, refuse any real kernel operation whose action
    /// doesn't carry the guard's seal — i.e. that didn't pass the policy gate.
    fn check_seal(&self) -> Result<(), String> {
        match &self.seal {
            Some((a, t)) if !authchan::verify(a, t) =>
                Err("guard seal invalid — refusing kernel op (only policy-approved actions may touch the kernel)".into()),
            _ => Ok(()),
        }
    }

    /// One command, or in a dry run what it would be.
    fn sh(&self, argv: &[&str]) -> Res {
        if !self.apply {
            return Ok(format!("[dry-run] {}", argv.join(" ")));
        }
        self.check_seal()?;
        let prog = argv[0];
        if sys::which(prog).is_none() {
            return Err(if prog == "nft" { "nft not found — install nftables".into() } else { format!("{prog} not found") });
        }
        let d = sys::capture(&mut sys::command(argv), None, None).map_err(|e| format!("{prog} failed: {e}"))?;
        if !d.ok() {
            return Err(format!("{prog} failed: {}", d.err_text().trim()));
        }
        let out = d.text().trim().to_string();
        Ok(if out.is_empty() { format!("ok: {}", argv.join(" ")) } else { out })
    }

    /// Create the veloguard table, both blocklist sets and their drop rules.
    /// One transaction that flushes and rebuilds, so running it again never
    /// stacks duplicate rules.
    pub fn setup(&self) -> Res {
        let t = TABLE.join(" ");
        let script = format!("table {t} {{}}\nflush table {t}\ntable {t} {{\n  set {SET} {{ type ipv4_addr; flags interval; }}\n  \
            set {SET6} {{ type ipv6_addr; flags interval; }}\n  chain input {{\n    type filter hook input priority -100; policy accept;\n    \
            ip saddr @{SET} drop\n    ip6 saddr @{SET6} drop\n  }}\n}}\n");
        if !self.apply {
            return Ok(format!("[dry-run] nft -f - <<EOF\n{script}EOF"));
        }
        self.check_seal()?;
        if sys::which("nft").is_none() {
            return Err("nft not found — install nftables".into());
        }
        let d = sys::capture(&mut sys::command(&["nft", "-f", "-"]), Some(script.as_bytes()), None).map_err(|e| format!("nft failed: {e}"))?;
        if !d.ok() {
            return Err(format!("nft failed: {}", d.err_text().trim()));
        }
        Ok("ok: veloguard table ready (IPv4 + IPv6 blocklists)".into())
    }

    fn element(&self, op: &str, addr: &str) -> Res {
        let a = ip::parse(addr)?; // again, at the point of use
        let (set, addr) = (if a.is_ipv6() { SET6 } else { SET }, a.to_string());
        self.sh(&["nft", op, "element", TABLE[0], TABLE[1], set, "{", &addr, "}"])
    }

    pub fn block_ip(&self, addr: &str) -> Res {
        self.element("add", addr)
    }

    pub fn unblock_ip(&self, addr: &str) -> Res {
        self.element("delete", addr)
    }

    pub fn list_blocked(&self) -> Res {
        Ok([self.sh(&["nft", "list", "set", TABLE[0], TABLE[1], SET])?, self.sh(&["nft", "list", "set", TABLE[0], TABLE[1], SET6])?].join("\n"))
    }

    // --- VPN: WireGuard profiles, a provider's app, or Tor ---------------------

    pub fn vpn_up(&self, target: Option<&str>) -> Res {
        // Checked here too: wg-quick runs the profile's PostUp hooks as root — a
        // crafted "../../tmp/x" target would load an attacker-written config.
        let target = actions::vpn_target(target)?.unwrap_or_else(|| "veloguard".into());
        if target == "tor" {
            return self.sh(&["systemctl", "start", "tor"]);
        }
        if self.app_for(&target) {
            // The provider's own app (signed in by the person) connects; the
            // helper refuses with a clear reason when it can't. Same rule as a
            // WireGuard tunnel: one that carries no traffic is rolled back.
            let out = self.sh(&[&self.vpn_helper, "connect", &target])?;
            if self.apply && !has_connectivity() {
                self.sh(&[&self.vpn_helper, "disconnect"])?;
                return Err(format!("the {target} app reported a connection but nothing gets through — disconnected it again"));
            }
            return Ok(out);
        }
        // A WireGuard profile with AllowedIPs=0.0.0.0/0 *replaces the default
        // route*. If it's missing or its endpoint is dead, every interface
        // silently black-holes — the connection looks up but nothing flows. So
        // never raise a tunnel we can't verify, and roll back one that comes up
        // with no connectivity: better no VPN than no network.
        let cfg = self.wg_dir.join(format!("{target}.conf"));
        if self.apply && tunnel_is_up(&target) {
            // the NetworkManager dispatcher fires on every "up"; a second
            // `wg-quick up` on a live tunnel errors out
            return Ok(format!("ok: tunnel '{target}' already up"));
        }
        if self.apply && !has_endpoint(&cfg) {
            return Err(format!("{} is missing or has no Endpoint — bringing this tunnel up would black-hole all routing. \
                                Import one first: veloguard-vpn import <wg.conf>", cfg.display()));
        }
        let out = self.sh(&["wg-quick", "up", &target])?;
        if self.apply && !has_connectivity() {
            // our own failed action undone — not a vpn_down someone asked for, so it needs no consent
            self.sh(&["wg-quick", "down", &target])?;
            return Err(format!("tunnel '{target}' came up but has no connectivity (dead/unreachable endpoint) — rolled back to direct routing"));
        }
        Ok(out)
    }

    pub fn vpn_down(&self, target: Option<&str>) -> Res {
        let target = actions::vpn_target(target)?.unwrap_or_else(|| "veloguard".into());
        if target == "tor" {
            self.sh(&["systemctl", "stop", "tor"])
        } else if self.app_for(&target) {
            self.sh(&[&self.vpn_helper, "disconnect"])
        } else {
            self.sh(&["wg-quick", "down", &target])
        }
    }

    /// Does a provider's app serve `target`? The default ("veloguard") is
    /// whichever was connected last: when that was an app, the helper connects
    /// it, and falls back to the WireGuard default itself. A named profile wins
    /// over an app of the same name.
    fn app_for(&self, target: &str) -> bool {
        if target == "veloguard" {
            return std::fs::read_to_string(&self.default_app).is_ok_and(|a| APP_PROVIDERS.contains(&a.trim()));
        }
        !self.wg_dir.join(format!("{target}.conf")).exists() && APP_PROVIDERS.contains(&target)
    }

    // --- Quarantine: freeze an unknown process, stash its program in RAM -------
    // `pkill -x` matches the whole name (a bare `pkill .` would freeze every
    // process on the box), `--` ends option parsing, and the stash path can't
    // leave QUARANTINE_DIR: the target is a pid or an exact process name.

    fn signal(&self, sig: &str, target: &str) -> Res {
        let sig = format!("-{sig}");
        if target.bytes().all(|b| b.is_ascii_digit()) {
            self.sh(&["kill", &sig, "--", target])
        } else {
            self.sh(&["pkill", &sig, "-x", "--", target])
        }
    }

    pub fn quarantine(&self, target: &str) -> Res {
        let t = actions::process_target(target)?;
        let dir = format!("{QUARANTINE_DIR}/{t}");
        let mut out = vec![self.signal("STOP", &t)?, self.sh(&["mkdir", "-p", "-m", "700", &dir])?];
        if t.bytes().all(|b| b.is_ascii_digit()) {
            // /proc/<pid>/exe is a magic link: follow it (-L) to stash the program itself
            out.push(self.sh(&["cp", "-L", "--", &format!("/proc/{t}/exe"), &format!("{dir}/exe")])?);
        }
        Ok(out.join("\n"))
    }

    pub fn release_quarantine(&self, target: &str) -> Res {
        self.end_quarantine("CONT", target)
    }

    pub fn kill_quarantine(&self, target: &str) -> Res {
        self.end_quarantine("KILL", target)
    }

    fn end_quarantine(&self, sig: &str, target: &str) -> Res {
        let t = actions::process_target(target)?;
        Ok([self.signal(sig, &t)?, self.sh(&["rm", "-rf", "--", &format!("{QUARANTINE_DIR}/{t}")])?].join("\n"))
    }

    // --- Virtualization layer: run an uncertain app isolated -------------------

    pub fn sandbox_run(&self, target: &str, tier: &str, allow_net: bool) -> Res {
        self.sandbox_in(target, tier, allow_net, &vlayer::available())
    }

    fn sandbox_in(&self, target: &str, tier: &str, allow_net: bool, available: &[&'static str]) -> Res {
        let (chosen, degraded) = vlayer::resolve(tier, available);
        if chosen == "none" {
            // Fail CLOSED: "run it sandboxed" must never become "run it with the
            // guard's own (root) privileges" because bwrap is missing.
            return Err("no isolation layer installed (bubblewrap/gVisor/Firecracker) — refusing to run unsandboxed".into());
        }
        let cmd = shlex::split(target)?;
        let argv = vlayer::build_argv(&cmd, chosen, allow_net)?;
        if chosen == "vm" && self.apply {
            self.check_seal()?;
            let res = microvm::detonate(cmd.first().map(String::as_str).unwrap_or(""), 30);
            return Ok(format!("{}\n  (tier: vm — Firecracker micro-VM, network OFF)", microvm::as_text(&res)));
        }
        let out = self.sh(&argv.iter().map(String::as_str).collect::<Vec<_>>())?;
        Ok(format!("{out}\n  (tier: {chosen}{}, network {})", if degraded { format!(" — degraded from {tier}") } else { String::new() },
                   if allow_net { "ON" } else { "OFF" }))
    }

    /// Carry out a validated action.
    pub fn run(&self, a: &Action) -> Res {
        use ActionType::*;
        let t = a.text("target");
        match a.kind {
            BlockIp => self.block_ip(a.text("ip")),
            UnblockIp => self.unblock_ip(a.text("ip")),
            ListBlocked => self.list_blocked(),
            VpnUp => self.vpn_up(a.target()),
            VpnDown => self.vpn_down(a.target()),
            Quarantine => self.quarantine(t),
            ReleaseQuarantine => self.release_quarantine(t),
            KillQuarantine => self.kill_quarantine(t),
            SandboxRun => self.sandbox_run(t, a.params.get("tier").and_then(|v| v.as_str()).unwrap_or("light"),
                                           a.params.get("net").and_then(|v| v.as_bool()).unwrap_or(false)),
            Noop => Ok("noop".into()),
        }
    }
}

// --- VPN safety: a tunnel that can't carry traffic is worse than none ----------

fn tunnel_is_up(name: &str) -> bool {
    sys::capture(&mut sys::command(&["wg", "show", "interfaces"]), None, Some(Duration::from_secs(10)))
        .is_ok_and(|d| d.ok() && d.text().split_whitespace().any(|i| i == name))
}

/// A usable WireGuard profile exists and names a non-empty Endpoint.
fn has_endpoint(path: &std::path::Path) -> bool {
    std::fs::read_to_string(path).is_ok_and(|t| t.lines().any(|l| {
        let l = l.trim();
        l.to_lowercase().starts_with("endpoint") && l.split_once('=').is_some_and(|(_, v)| !v.trim().is_empty())
    }))
}

/// Does the internet answer through the tunnel just raised? Plain TCP to two
/// anycast resolvers on :443 — deliberately NO DNS: a dead tunnel usually
/// breaks resolution too, and we'd just hang on it.
fn has_connectivity() -> bool {
    std::thread::sleep(Duration::from_millis(1500)); // WireGuard's first handshake takes a moment
    for round in 0..2 {
        for host in [[1, 1, 1, 1], [9, 9, 9, 9]] {
            if TcpStream::connect_timeout(&SocketAddr::from((host, 443)), Duration::from_secs(2)).is_ok() {
                return true;
            }
        }
        if round == 0 {
            std::thread::sleep(Duration::from_secs(1));
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An executor whose folders are a test's, never this machine's.
    fn dry(dir: &std::path::Path) -> Executor {
        Executor { wg_dir: dir.into(), default_app: dir.join("default-app"), vpn_helper: "/opt/veloguard/bin/veloguard-vpn".into(),
                   ..Executor::new(false) }
    }

    #[test]
    fn pkill_is_exact_and_rm_cannot_escape() {
        let ex = Executor::new(false);
        assert!(ex.quarantine("sketchy").unwrap().contains("pkill -STOP -x -- sketchy"));
        assert_eq!(ex.kill_quarantine("4242").unwrap(), "[dry-run] kill -KILL -- 4242\n[dry-run] rm -rf -- /run/veloguard/quarantine/4242");
        assert!(ex.quarantine("4242").unwrap().contains("cp -L -- /proc/4242/exe /run/veloguard/quarantine/4242/exe"));
        assert_eq!(ex.release_quarantine("xmrig").unwrap(), "[dry-run] pkill -CONT -x -- xmrig\n[dry-run] rm -rf -- /run/veloguard/quarantine/xmrig");
        for bad in ["../../etc", ".", "-9", "a b", "1"] {
            assert!(ex.kill_quarantine(bad).is_err() && ex.release_quarantine(bad).is_err() && ex.quarantine(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn vpn_up_checks_its_target_on_a_direct_call() {
        let ex = Executor::new(false);
        assert!(ex.vpn_up(Some("../../tmp/x")).is_err() && ex.vpn_down(Some("../x")).is_err());
        assert_eq!(ex.vpn_up(Some("tor")).unwrap(), "[dry-run] systemctl start tor");
    }

    #[test]
    fn a_sandbox_fails_closed_without_isolation() {
        let ex = Executor::new(false);
        assert!(ex.sandbox_in("echo hi", "light", false, &[]).unwrap_err().contains("refusing to run unsandboxed"));
        let out = ex.sandbox_in("echo 'a b'", "vm", false, &["light"]).unwrap();
        assert!(out.contains("-- echo a b") && out.contains("(tier: light — degraded from vm, network OFF)"), "{out}");
    }

    #[test]
    fn ipv6_goes_to_its_own_set() {
        let ex = Executor::new(false);
        assert_eq!(ex.block_ip("2001:db8::1").unwrap(), "[dry-run] nft add element inet veloguard blocklist6 { 2001:db8::1 }");
        assert_eq!(ex.unblock_ip("203.0.113.1").unwrap(), "[dry-run] nft delete element inet veloguard blocklist { 203.0.113.1 }");
        assert!(ex.block_ip("nope").is_err());
        assert_eq!(ex.list_blocked().unwrap().lines().count(), 2);
    }

    #[test]
    fn setup_is_one_transaction_that_can_run_again() {
        let s = Executor::new(false).setup().unwrap();
        assert!(s.contains("flush table inet veloguard") && s.contains("ip6 saddr @blocklist6 drop") && s.matches("nft -f -").count() == 1);
    }

    #[test]
    fn which_vpn_serves_a_target() {
        let d = sys::TempDir::new("vg-rs-vpn-").unwrap();
        let ex = dry(&d.0);
        assert!(Executor::new(false).vpn_helper.ends_with("/bin/veloguard-vpn"));
        // no profile of that name: the app
        assert_eq!(ex.vpn_up(Some("proton")).unwrap(), "[dry-run] /opt/veloguard/bin/veloguard-vpn connect proton");
        assert_eq!(ex.vpn_down(Some("proton")).unwrap(), "[dry-run] /opt/veloguard/bin/veloguard-vpn disconnect");
        // a WireGuard profile wins over the app
        std::fs::write(d.join("proton.conf"), "[Peer]\nEndpoint = x:1\n").unwrap();
        assert_eq!(ex.vpn_up(Some("proton")).unwrap(), "[dry-run] wg-quick up proton");
        // the default follows the default app, and is asked before the WireGuard default
        assert_eq!(ex.vpn_up(None).unwrap(), "[dry-run] wg-quick up veloguard");
        std::fs::write(d.join("veloguard.conf"), "[Peer]\nEndpoint = x:1\n").unwrap();
        std::fs::write(d.join("default-app"), "proton\n").unwrap();
        assert_eq!(ex.vpn_up(None).unwrap(), "[dry-run] /opt/veloguard/bin/veloguard-vpn connect veloguard");
        // a provider that's gone, or anything else, is only a profile name
        for other in ["nord", "surfshark", "nordvpn", "mullvad", "../../bin/sh", "../../tmp/x"] {
            std::fs::write(d.join("default-app"), other).unwrap();
            assert_eq!(ex.vpn_up(None).unwrap(), "[dry-run] wg-quick up veloguard", "{other}");
        }
        assert_eq!(ex.vpn_up(Some("nordvpn")).unwrap(), "[dry-run] wg-quick up nordvpn");
    }

    #[test]
    fn a_profile_needs_an_endpoint() {
        let d = sys::TempDir::new("vg-rs-wg-").unwrap();
        for (text, ok) in [("[Peer]\nEndpoint = 1.2.3.4:51820\n", true), ("[Peer]\n endpoint=x:1", true), ("[Peer]\nEndpoint =\n", false), ("", false)] {
            std::fs::write(d.join("x.conf"), text).unwrap();
            assert_eq!(has_endpoint(&d.join("x.conf")), ok, "{text:?}");
        }
        assert!(!has_endpoint(&d.join("none.conf")));
    }

    #[test]
    fn a_forged_action_never_reaches_the_kernel() {
        let good = Action::new(ActionType::Quarantine, json!({"target": "vg-no-such-proc"}));
        let other = Action::new(ActionType::BlockIp, json!({"ip": "203.0.113.1"}));
        for token in [String::new(), "0".repeat(64), authchan::seal(&other)] {
            assert!(Executor::sealed(true, &good, token).quarantine("vg-no-such-proc").unwrap_err().contains("seal invalid"));
        }
        // the real seal lets it through to the command itself (which finds no such process)
        let e = Executor::sealed(true, &good, authchan::seal(&good)).quarantine("vg-no-such-proc").unwrap_err();
        assert!(!e.contains("seal"), "{e}");
    }
}
