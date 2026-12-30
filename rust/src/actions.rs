//! Structured actions — the contract between the AI plane and the kernel plane.
//!
//! The AI never speaks to the kernel directly. It can only emit one of these
//! typed, validated actions. Adding a capability to VeloGuard means adding an
//! action here, teaching the adapter to produce it, the policy engine to judge
//! it, and the executor to carry it out. Nothing else can reach the kernel.
//!
//! Targets reach root-run argv and filesystem paths (pkill, rm -rf under
//! /run/veloguard/quarantine, wg-quick's /etc/wireguard/<name>.conf), and they
//! are AI-proposed — i.e. attacker-influenced via prompt injection. They are
//! shaped here, once, for every brain and every entry point (CLI, agent, MCP).

use crate::{ip, pyjson, shlex};
use serde_json::{Map, Value};

pub const SANDBOX_TIERS: &[&str] = &["light", "strong", "vm"];
const PID_MAX: u64 = 4194304; // the kernel's PID_MAX_LIMIT on 64-bit

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ActionType {
    BlockIp,
    UnblockIp,
    ListBlocked,
    /// VPN — bring the encrypted tunnel up/down (WireGuard profile, or "tor").
    VpnUp,
    VpnDown,
    /// Quarantine — freeze an unknown process, stash it in RAM, then either
    /// release it (the person trusts it) or kill and wipe it (they don't).
    Quarantine,
    ReleaseQuarantine,
    KillQuarantine,
    /// Run an uncertain app in an isolated layer (RAM, no network).
    SandboxRun,
    /// The adapter couldn't map the intent to anything.
    Noop,
}

use ActionType::*;

impl ActionType {
    pub const ALL: &'static [ActionType] = &[BlockIp, UnblockIp, ListBlocked, VpnUp, VpnDown, Quarantine,
                                             ReleaseQuarantine, KillQuarantine, SandboxRun, Noop];

    pub fn name(self) -> &'static str {
        match self {
            BlockIp => "block_ip",
            UnblockIp => "unblock_ip",
            ListBlocked => "list_blocked",
            VpnUp => "vpn_up",
            VpnDown => "vpn_down",
            Quarantine => "quarantine",
            ReleaseQuarantine => "release_quarantine",
            KillQuarantine => "kill_quarantine",
            SandboxRun => "sandbox_run",
            Noop => "noop",
        }
    }

    pub fn from_name(s: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|t| t.name() == s)
    }
}

/// What the kernel keeps in /proc/<pid>/comm (≤15 bytes); no leading '-'
/// (option injection) or '.' (path traversal), no '/'.
fn process_name_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=15).contains(&b.len()) && (b[0].is_ascii_alphanumeric() || b[0] == b'_')
        && b.iter().all(|c| c.is_ascii_alphanumeric() || b"_.+-".contains(c))
}

/// wg-quick's own interface-name rule, minus a leading '.' or '-'.
fn vpn_name_ok(s: &str) -> bool {
    let b = s.as_bytes();
    (1..=15).contains(&b.len()) && (b[0].is_ascii_alphanumeric() || b"_=+".contains(&b[0]))
        && b.iter().all(|c| c.is_ascii_alphanumeric() || b"_=+.-".contains(c))
}

/// A quarantine target is a real PID or an exact process name — never a
/// pattern, a path, or something that freezes the whole machine.
pub fn process_target(target: &str) -> Result<String, String> {
    let t = target.trim();
    if !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit()) {
        let pid = t.parse::<u64>().ok().filter(|p| *p > 1 && *p <= PID_MAX)
            .ok_or_else(|| format!("refusing pid {t}: not a userspace process"))?;
        if pid == std::process::id() as u64 || pid == unsafe { libc::getppid() } as u64 {
            return Err("refusing to quarantine the guard itself".into());
        }
        return Ok(pid.to_string());
    }
    if !process_name_ok(t) {
        return Err(format!("invalid process target {}: use a pid or an exact process name (letters, digits, _.+-; ≤15 chars)",
                           pyjson::repr(t)));
    }
    Ok(t.to_string())
}

/// None (the default profile), "tor", or a wg-quick interface name.
pub fn vpn_target(target: Option<&str>) -> Result<Option<String>, String> {
    match target {
        None | Some("") => Ok(None),
        Some(t) if vpn_name_ok(t) => Ok(Some(t.to_string())),
        Some(t) => Err(format!("invalid VPN profile {}: a WireGuard profile name (letters, digits, _=+.-; ≤15 chars) or 'tor'",
                               pyjson::repr(t))),
    }
}

#[derive(Clone, Debug)]
pub struct Action {
    pub kind: ActionType,
    /// Parameters; shaped per type in `validate()`.
    pub params: Map<String, Value>,
    /// Why the AI thinks this is the right action — shown to the person, audited.
    pub rationale: String,
}

impl Action {
    pub fn new(kind: ActionType, params: Value) -> Self {
        Action { kind, params: params.as_object().cloned().unwrap_or_default(), rationale: String::new() }
    }

    /// A text parameter ("" when it isn't there).
    pub fn text(&self, key: &str) -> &str {
        self.params.get(key).and_then(Value::as_str).unwrap_or("")
    }

    pub fn target(&self) -> Option<&str> {
        self.params.get("target").and_then(Value::as_str)
    }

    /// *Shape* validation only (is the IP a real IP?), and one canonical
    /// spelling. Whether the action is *allowed* is the policy engine's job.
    pub fn validate(&mut self) -> Result<(), String> {
        let name = self.kind.name();
        match self.kind {
            BlockIp | UnblockIp => {
                let ip = match self.params.get("ip") {
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    None | Some(Value::Null) | Some(Value::String(_)) => return Err(format!("{name} requires an 'ip' param")),
                    Some(v) => v.to_string(),
                };
                self.params.insert("ip".into(), ip::parse(&ip)?.to_string().into());
            }
            Quarantine | ReleaseQuarantine | KillQuarantine => {
                let t = match self.params.get("target") {
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    _ => return Err(format!("{name} requires a 'target' (pid or process name)")),
                };
                self.params.insert("target".into(), process_target(&t)?.into());
            }
            VpnUp | VpnDown => {
                let t = match self.params.get("target") {
                    None | Some(Value::Null) => None,
                    Some(Value::String(s)) => vpn_target(Some(s))?,
                    Some(v) => return Err(format!("invalid VPN profile {v}: a WireGuard profile name (letters, digits, _=+.-; \
                                                   ≤15 chars) or 'tor'")),
                };
                match t {
                    None => { self.params.remove("target"); }
                    Some(t) => { self.params.insert("target".into(), t.into()); }
                }
            }
            SandboxRun => {
                let Some(t) = self.target().filter(|t| !t.is_empty()) else {
                    return Err("sandbox_run requires a 'target' (command to run)".into());
                };
                match shlex::split(t) {
                    Ok(w) if w.is_empty() => return Err("sandbox_run target is not a valid command: sandbox_run target is empty".into()),
                    Err(e) => return Err(format!("sandbox_run target is not a valid command: {e}")),
                    Ok(_) => {}
                }
                let tier = match self.params.get("tier") {
                    None => "light".to_string(),
                    Some(Value::String(s)) if SANDBOX_TIERS.contains(&s.as_str()) => s.clone(),
                    _ => return Err(format!("sandbox tier must be one of {}", SANDBOX_TIERS.join(", "))),
                };
                let net = match self.params.get("net") {
                    None => false,
                    Some(Value::Bool(b)) => *b,
                    _ => return Err("sandbox 'net' must be true or false".into()),
                };
                self.params.insert("tier".into(), tier.into());
                self.params.insert("net".into(), net.into());
            }
            ListBlocked | Noop => {}
        }
        Ok(())
    }

    pub fn describe(&self) -> String {
        let t = self.target().unwrap_or("None");
        let vpn = self.target().filter(|t| !t.is_empty()).unwrap_or("default");
        match self.kind {
            BlockIp => format!("block traffic from {}", self.text("ip")),
            UnblockIp => format!("unblock {}", self.text("ip")),
            ListBlocked => "list blocked addresses".into(),
            VpnUp => format!("bring up the VPN ({vpn})"),
            VpnDown => format!("take down the VPN ({vpn})"),
            Quarantine => format!("quarantine {t} in a RAM sandbox"),
            ReleaseQuarantine => format!("release {t} from quarantine"),
            KillQuarantine => format!("kill and wipe quarantined {t}"),
            SandboxRun => format!("run '{t}' in an isolated layer"),
            Noop => "do nothing".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn check(kind: ActionType, params: Value) -> Result<Map<String, Value>, String> {
        let mut a = Action::new(kind, params);
        a.validate().map(|_| a.params)
    }

    #[test]
    fn quarantine_rejects_traversal_patterns_and_options() {
        for bad in ["../../etc", "/etc", "$(id)", ".", "..", ".*", "-1", "-9", "a/b", "name with space", "x".repeat(16).as_str(), "", "*", "1", "0",
                    "99999999999", "99999999999999999999999999"] {
            for k in [Quarantine, ReleaseQuarantine, KillQuarantine] {
                assert!(check(k, json!({"target": bad})).is_err(), "{bad:?}");
            }
        }
        assert!(check(Quarantine, json!({})).is_err());
        assert!(check(Quarantine, json!({"target": ["a"]})).is_err());
    }

    #[test]
    fn quarantine_refuses_the_guard_itself() {
        assert!(check(Quarantine, json!({"target": std::process::id().to_string()})).is_err());
        assert!(check(Quarantine, json!({"target": std::process::id()})).is_err());
        assert!(check(Quarantine, json!({"target": unsafe { libc::getppid() }})).is_err());
    }

    #[test]
    fn quarantine_accepts_pid_and_exact_name() {
        assert_eq!(check(Quarantine, json!({"target": "4242"})).unwrap()["target"], "4242");
        assert_eq!(check(Quarantine, json!({"target": 4242})).unwrap()["target"], "4242");
        assert_eq!(check(Quarantine, json!({"target": " sketchy-app "})).unwrap()["target"], "sketchy-app");
    }

    #[test]
    fn vpn_target_cannot_point_outside_etc_wireguard() {
        for bad in ["../../tmp/x", "../../tmp/evil.conf", "/tmp/x", "a/b", "-x", ".hidden", "name-longer-than-15", "a b", "x;y"] {
            assert!(check(VpnUp, json!({"target": bad})).is_err(), "{bad}");
            assert!(vpn_target(Some(bad)).is_err());
        }
        assert_eq!(check(VpnUp, json!({"target": "tor"})).unwrap()["target"], "tor");
        assert!(check(VpnUp, json!({"target": ""})).unwrap().get("target").is_none());
        assert!(check(VpnDown, json!({"target": null})).unwrap().get("target").is_none());
        assert!(check(VpnUp, json!({"target": 5})).is_err());
    }

    #[test]
    fn sandbox_params_are_typed() {
        for bad in [json!({"target": ""}), json!({"target": "   "}), json!({"target": "'x"}), json!({"target": 5}),
                    json!({"target": "x", "tier": "none"}), json!({"target": "x", "tier": "root"}), json!({"target": "x", "net": "yes"}), json!({})] {
            assert!(check(SandboxRun, bad.clone()).is_err(), "{bad}");
        }
        let p = check(SandboxRun, json!({"target": "./x --y"})).unwrap();
        assert_eq!((p["tier"].as_str(), p["net"].as_bool()), (Some("light"), Some(false)));
    }

    #[test]
    fn addresses_are_real_and_canonical() {
        assert_eq!(check(BlockIp, json!({"ip": "2001:DB8::0:1"})).unwrap()["ip"], "2001:db8::1");
        assert_eq!(check(BlockIp, json!({"ip": "::ffff:127.0.0.1"})).unwrap()["ip"], "127.0.0.1");
        for bad in [json!({}), json!({"ip": ""}), json!({"ip": "not-an-ip"}), json!({"ip": "1.2.3.4; rm -rf /"}), json!({"ip": null})] {
            assert!(check(BlockIp, bad.clone()).is_err(), "{bad}");
        }
    }
}
