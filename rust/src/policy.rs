//! The control plane — VeloGuard's whole reason to exist.
//!
//! An AI with root is a liability. An AI whose every move must pass a policy
//! engine, get logged, and (when it matters) get the person's explicit consent
//! is a *guard*. This module is that gate. It answers one question about an
//! action: allow it, deny it, or stop and ask the human first.

use crate::actions::{Action, ActionType};
use crate::{ip, sys};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    Allow,
    Deny,
    NeedsApproval,
}

impl Verdict {
    pub fn name(self) -> &'static str {
        match self {
            Verdict::Allow => "allow",
            Verdict::Deny => "deny",
            Verdict::NeedsApproval => "needs_approval",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Decision {
    pub verdict: Verdict,
    pub reason: String,
}

fn deny(reason: impl Into<String>) -> Decision {
    Decision { verdict: Verdict::Deny, reason: reason.into() }
}

pub fn default_policy() -> Value {
    json!({
        // Actions the AI plane is permitted to request at all.
        "allowed_actions": ["block_ip", "unblock_ip", "list_blocked", "vpn_up", "vpn_down", "quarantine",
                            "release_quarantine", "kill_quarantine", "sandbox_run"],
        // Actions that always require a human "yes". Protective ones (vpn_up,
        // quarantine) are deliberately NOT here — they fire automatically.
        // Undoing protection (vpn_down) or acting destructively needs consent.
        "require_approval": ["block_ip", "unblock_ip", "vpn_down", "release_quarantine", "kill_quarantine"],
        // CIDRs the AI may never block — blocking these is how you brick a box.
        "protected_cidrs": [
            "127.0.0.0/8", "::1/128",        // loopback
            "10.0.0.0/8", "172.16.0.0/12",   // RFC1918 private
            "192.168.0.0/16",
            "169.254.0.0/16", "fe80::/10",   // link-local (v4 + v6: DHCP/ND/mDNS)
            "fc00::/7",                      // IPv6 unique-local (home LANs)
            "100.64.0.0/10",                 // CGNAT (carrier gateways, Tailscale)
            "0.0.0.0/8", "::/128",           // "this host" / unspecified
            "224.0.0.0/4", "ff00::/8",       // multicast (mDNS, SSDP, ND)
            "255.255.255.255/32",            // limited broadcast (DHCP)
        ],
        // Sliding-window rate limit on state-changing actions.
        "rate_limit": {"max_actions": 20, "window_seconds": 60},
    })
}

pub struct Engine {
    policy: Result<Value, String>,
    recent: Vec<f64>, // when state-changing actions ran
}

/// One engine per policy file per process, so the sliding-window rate limit
/// accumulates across calls. (Building a fresh engine per action reset the
/// window each time: the limit never fired, and a long-running MCP server,
/// agent loop or honeypot could block unbounded.)
static SHARED: Mutex<Option<HashMap<PathBuf, (Option<SystemTime>, Arc<Mutex<Engine>>)>>> = Mutex::new(None);

/// The guard's policy file.
pub fn default_path() -> PathBuf {
    crate::guard_home().join("policy.json")
}

impl Engine {
    pub fn new(policy: Value) -> Self {
        Engine { policy: Ok(policy), recent: Vec::new() }
    }

    /// The policy in `path` (the built-in one when there's no such file). One
    /// that can't be read denies everything: fail closed, and say why.
    pub fn load(path: &Path) -> Self {
        if !path.exists() {
            return Self::new(default_policy());
        }
        let policy = std::fs::read_to_string(path).map_err(|e| e.to_string())
            .and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()))
            .and_then(|v| if v.is_object() { Ok(v) } else { Err("not a JSON object".into()) })
            .map_err(|e| format!("the policy {} can't be read ({e}) — nothing is allowed until it can", path.display()));
        Engine { policy, recent: Vec::new() }
    }

    /// The process-wide engine for `path`; read again when the file changes,
    /// keeping the rate-limit window across the reload.
    pub fn shared(path: &Path) -> Arc<Mutex<Engine>> {
        let mtime = std::fs::metadata(path).and_then(|m| m.modified()).ok();
        let mut g = SHARED.lock().unwrap_or_else(|e| e.into_inner());
        let map = g.get_or_insert_with(HashMap::new);
        if let Some((t, e)) = map.get(path) {
            if *t == mtime {
                return e.clone();
            }
        }
        let mut fresh = Self::load(path);
        if let Some((_, old)) = map.get(path) {
            fresh.recent = std::mem::take(&mut old.lock().unwrap_or_else(|e| e.into_inner()).recent);
        }
        let e = Arc::new(Mutex::new(fresh));
        map.insert(path.to_path_buf(), (mtime, e.clone()));
        e
    }

    fn list<'a>(policy: &'a Value, key: &str) -> Vec<&'a str> {
        policy.get(key).and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).collect()).unwrap_or_default()
    }

    fn protected(policy: &Value, addr: &str) -> Result<Option<String>, String> {
        let a = ip::parse(addr)?;
        for cidr in Self::list(policy, "protected_cidrs") {
            if ip::in_net(&a, cidr)? {
                return Ok(Some(cidr.to_string()));
            }
        }
        Ok(None)
    }

    pub fn rate_ok(&mut self) -> bool {
        let Ok(p) = &self.policy else { return false };
        let Some(rl) = p.get("rate_limit").filter(|r| r.is_object()) else { return true };
        let now = sys::now();
        let window = rl["window_seconds"].as_f64().unwrap_or(60.0);
        let max = rl["max_actions"].as_u64().unwrap_or(0) as usize;
        self.recent.retain(|t| now - t < window);
        self.recent.len() < max
    }

    pub fn evaluate(&mut self, a: &Action) -> Decision {
        use ActionType::*;
        if a.kind == Noop {
            return deny("no actionable intent");
        }
        let policy = match &self.policy {
            Ok(p) => p.clone(),
            Err(e) => return deny(e.clone()),
        };
        if !Self::list(&policy, "allowed_actions").contains(&a.kind.name()) {
            return deny(format!("action {} not in allowed_actions", a.kind.name()));
        }
        // Changes to protected addresses are refused for both block and
        // unblock; neither direction may alter localhost or private ranges.
        if matches!(a.kind, BlockIp | UnblockIp) {
            match Self::protected(&policy, a.text("ip")) {
                Err(e) => return deny(format!("the policy can't judge it: {e}")),
                Ok(Some(cidr)) => return deny(format!("{} is in protected range {cidr}", a.text("ip"))),
                Ok(None) => {}
            }
            if !self.rate_ok() {
                return deny("rate limit exceeded");
            }
        }
        if Self::list(&policy, "require_approval").contains(&a.kind.name()) {
            return Decision { verdict: Verdict::NeedsApproval, reason: "policy requires user consent for this action".into() };
        }
        Decision { verdict: Verdict::Allow, reason: "permitted by policy".into() }
    }

    /// Call after a state-changing action actually ran (for the rate limit).
    pub fn record(&mut self, a: &Action) {
        if matches!(a.kind, ActionType::BlockIp | ActionType::UnblockIp) {
            self.recent.push(sys::now());
        }
    }
}

/// Judge one action with the shared engine for `path`.
pub fn evaluate(path: &Path, a: &Action) -> Decision {
    Engine::shared(path).lock().unwrap_or_else(|e| e.into_inner()).evaluate(a)
}

pub fn record(path: &Path, a: &Action) {
    Engine::shared(path).lock().unwrap_or_else(|e| e.into_inner()).record(a)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(ip: &str) -> Action {
        let mut a = Action::new(ActionType::BlockIp, json!({"ip": ip}));
        a.validate().unwrap();
        a
    }

    fn shipped() -> Value {
        serde_json::from_str(include_str!("../../veloguard/policy.json")).unwrap()
    }

    #[test]
    fn the_shipped_policy_is_the_built_in_one() {
        assert_eq!(shipped(), default_policy());
    }

    #[test]
    fn protected_ranges_cover_ipv6_and_multicast() {
        let mut e = Engine::new(shipped());
        for ip in ["127.0.0.1", "::1", "10.1.2.3", "192.168.1.1", "172.20.0.1", "fe80::1", "fd00::1", "100.100.1.1", "0.0.0.0",
                   "::", "224.0.0.251", "ff02::fb", "255.255.255.255", "169.254.1.1", "::ffff:127.0.0.1", "::ffff:10.0.0.1"] {
            let d = e.evaluate(&block(ip));
            assert!(d.verdict == Verdict::Deny && d.reason.contains("protected range"), "{ip}: {d:?}");
            let mut u = Action::new(ActionType::UnblockIp, json!({"ip": ip}));
            u.validate().unwrap();
            assert_eq!(e.evaluate(&u).verdict, Verdict::Deny, "{ip}");
        }
        for ip in ["203.0.113.10", "8.8.8.8", "2606:4700::1111"] {
            assert_eq!(e.evaluate(&block(ip)).verdict, Verdict::NeedsApproval, "{ip}");
        }
    }

    #[test]
    fn rate_limit_fires_across_calls_and_survives_a_reload() {
        let d = std::env::temp_dir().join(format!("vg-rs-policy-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("policy.json");
        let mut p = default_policy();
        p["rate_limit"] = json!({"max_actions": 3, "window_seconds": 60});
        std::fs::write(&f, p.to_string()).unwrap();
        for i in 0..3 {
            let a = block(&format!("203.0.113.{i}"));
            assert_eq!(evaluate(&f, &a).verdict, Verdict::NeedsApproval);
            record(&f, &a);
        }
        assert_eq!(evaluate(&f, &block("203.0.113.9")).reason, "rate limit exceeded");
        // the file changes: a new policy, the same window
        std::fs::write(&f, format!("{p}\n")).unwrap();
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        std::fs::File::open(&f).unwrap().set_modified(later).unwrap();
        assert_eq!(evaluate(&f, &block("203.0.113.9")).reason, "rate limit exceeded");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_policy_that_cant_be_read_allows_nothing() {
        let f = std::env::temp_dir().join(format!("vg-rs-policy-bad-{}.json", std::process::id()));
        std::fs::write(&f, "{ nope").unwrap();
        let mut e = Engine::load(&f);
        let d = e.evaluate(&Action::new(ActionType::ListBlocked, json!({})));
        assert!(d.verdict == Verdict::Deny && d.reason.contains("can't be read"), "{d:?}");
        let mut e = Engine::new(json!({"allowed_actions": ["block_ip"], "protected_cidrs": ["10.0.0.0/99"]}));
        assert_eq!(e.evaluate(&block("203.0.113.1")).verdict, Verdict::Deny);
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    fn protective_actions_need_no_yes_and_nothing_else_slips_in() {
        let mut e = Engine::new(shipped());
        assert_eq!(e.evaluate(&Action::new(ActionType::VpnUp, json!({}))).verdict, Verdict::Allow);
        assert_eq!(e.evaluate(&Action::new(ActionType::Quarantine, json!({"target": "x"}))).verdict, Verdict::Allow);
        assert_eq!(e.evaluate(&Action::new(ActionType::VpnDown, json!({}))).verdict, Verdict::NeedsApproval);
        assert_eq!(e.evaluate(&Action::new(ActionType::Noop, json!({}))).verdict, Verdict::Deny);
        let mut e = Engine::new(json!({"allowed_actions": []}));
        assert_eq!(e.evaluate(&Action::new(ActionType::VpnUp, json!({}))).verdict, Verdict::Deny);
    }

    /// block_ip and unblock_ip, address by address: validation, then the policy
    /// with nothing needing a yes. What doesn't validate is refused.
    #[test]
    fn an_address_is_blocked_only_when_it_is_somebody_elses() {
        let mut p = shipped();
        p["require_approval"] = json!([]);
        let verdict = |kind, ip: &str| {
            let mut a = Action::new(kind, json!({"ip": ip}));
            if a.validate().is_err() { return Verdict::Deny; }
            Engine::new(p.clone()).evaluate(&a).verdict
        };
        for ip in ["127.0.0.1", "::1", "::ffff:127.0.0.1", "::FFFF:127.0.0.1", "::ffff:10.1.2.3", "::ffff:192.168.1.1", "::ffff:172.16.0.1",
                   "10.1.2.3", "192.168.1.1", "172.16.0.1", "172.31.255.255", "fd00::1", "fe80::1", "::", "0.0.0.0", "169.254.1.1",
                   "not-an-ip", "999.999.999.999", "::ffff:999.1.1.1", "", "127.1"] {
            assert_eq!(verdict(ActionType::BlockIp, ip), Verdict::Deny, "{ip:?}");
        }
        for ip in ["8.8.8.8", "1.1.1.1", "9.9.9.9", "2606:4700:4700::1111", "203.0.113.5"] {
            assert_eq!(verdict(ActionType::BlockIp, ip), Verdict::Allow, "{ip}");
        }
        for ip in ["127.0.0.1", "::ffff:127.0.0.1"] { assert_eq!(verdict(ActionType::UnblockIp, ip), Verdict::Deny, "{ip}"); }
    }
}
