//! The virtualization layer — run an uncertain app isolated, at once.
//!
//! The real filesystem is read-only and every write goes to RAM, inside Linux
//! namespaces: the app runs from disk but its whole writable world is gone when
//! it exits. Tiers by risk (the strongest one installed stands in for a missing
//! one):
//!   light   bubblewrap + a RAM writable layer, no network. Instant. The default.
//!   strong  gVisor (runsc): a userspace kernel intercepting syscalls.
//!   vm      a Firecracker micro-VM with its own kernel (microvm.rs). Strongest.

use crate::ai::Brain;
use crate::{microvm, sys};

const ORDER: &[&str] = &["light", "strong", "vm"];

pub fn tier_for_risk(risk: &str) -> &'static str {
    match risk { "low" => "light", "high" => "vm", _ => "strong" }
}

pub fn available() -> Vec<&'static str> {
    let mut av = Vec::new();
    if sys::which("bwrap").is_some() { av.push("light"); }
    if sys::which("runsc").is_some() { av.push("strong"); }
    if microvm::ready().is_ok() { av.push("vm"); }
    av
}

/// (tier, degraded?): the one asked for, else the best installed at or below
/// it, else anything there is, else "none".
pub fn resolve(requested: &str, available: &[&'static str]) -> (&'static str, bool) {
    if let Some(t) = available.iter().find(|t| **t == requested) {
        return (t, false);
    }
    let idx = ORDER.iter().position(|t| *t == requested).unwrap_or(ORDER.len() - 1);
    ORDER[..=idx].iter().rev().chain(ORDER.iter()).find(|t| available.contains(t)).map(|t| (*t, true)).unwrap_or(("none", true))
}

pub fn build_argv(cmd: &[String], tier: &str, allow_net: bool) -> Result<Vec<String>, String> {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    let mut a = match tier {
        "light" => {
            let mut a = s(&["bwrap",
                "--ro-bind", "/", "/",              // the whole system visible, READ-ONLY
                "--dev", "/dev", "--proc", "/proc",
                "--tmpfs", "/tmp", "--tmpfs", "/run", "--tmpfs", "/var/tmp",
                "--tmpfs", &sys::home(),            // a RAM home — writes vanish
                "--unshare-user", "--unshare-pid", "--unshare-ipc", "--unshare-uts", "--unshare-cgroup",
                "--die-with-parent", "--new-session"]);
            if !allow_net { a.push("--unshare-net".into()); } // uncertain → no network by default
            a.push("--".into());
            a
        }
        "strong" => {
            let mut a = s(&["runsc"]);
            if sys::euid() != 0 { a.push("--rootless".into()); } // the person, not root, runs it
            a.extend(s(&["--network", if allow_net { "host" } else { "none" }, "do"]));
            a
        }
        // Shown as the equivalent command; the executor detonates it for real.
        "vm" => return Ok([s(&["veloguard", "detonate"]), cmd.iter().take(1).cloned().collect()].concat()),
        // never hand back the bare command: a caller that ran it would be
        // executing "sandboxed" code with the guard's own privileges
        _ => return Err(format!("no isolation tier available (got {})", crate::pyjson::repr(tier))),
    };
    a.extend(cmd.iter().cloned());
    Ok(a)
}

// --- how hard to sandbox: the brain says, or a heuristic --------------------------

fn heuristic(app: &str) -> (&'static str, String) {
    let p = app.to_lowercase();
    if ["/tmp/", "/download", "/dev/shm"].iter().any(|d| p.contains(d))
        || [".sh", ".appimage", ".bin", ".run", ".deb", ".rpm"].iter().any(|e| p.ends_with(e)) {
        return ("high", "downloaded / unknown executable".into());
    }
    if ["/usr/bin/", "/bin/", "/usr/sbin/", "/sbin/"].iter().any(|d| p.starts_with(d)) {
        return ("low", "installed system binary".into());
    }
    ("medium", "unrecognised program".into())
}

/// Ask the active brain to rate the risk of running it (low/medium/high); the
/// heuristic when there's no real brain, or no answer.
pub fn assess_risk(app: &str, brain: Option<&dyn Brain>, provider: &str) -> (&'static str, String) {
    let Some(brain) = brain.filter(|_| provider != "mock") else { return heuristic(app) };
    let system = "You are a security advisor. Rate the risk of running the named program in ONE word — low, medium, or high \
                  — then a brief reason.";
    let Ok(out) = brain.complete(system, &format!("Program: {app}"), 80) else { return heuristic(app) };
    let out = out.to_lowercase();
    match ["high", "medium", "low"].into_iter().find(|r| out.contains(r)) {
        Some(r) => (r, sys::head(out.trim(), 160).to_string()),
        None => heuristic(app),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_tier_degrades_and_says_so() {
        assert_eq!(resolve("vm", &["light", "strong", "vm"]), ("vm", false));
        assert_eq!(resolve("vm", &["light", "strong"]), ("strong", true));
        assert_eq!(resolve("strong", &["light", "vm"]), ("light", true));
        assert_eq!(resolve("light", &["vm"]), ("vm", true));
        assert_eq!(resolve("light", &[]), ("none", true));
        assert!(build_argv(&["x".into()], "none", false).is_err());
    }

    #[test]
    fn the_light_tier_has_no_network_unless_asked() {
        let a = build_argv(&["id".into(), "-u".into()], "light", false).unwrap();
        assert!(a.contains(&"--unshare-net".to_string()) && a.ends_with(&["--".into(), "id".into(), "-u".into()]));
        assert!(!build_argv(&["id".into()], "light", true).unwrap().contains(&"--unshare-net".to_string()));
        let a = build_argv(&["id".into()], "strong", false).unwrap();
        assert!(a.windows(2).any(|w| w[0] == "--network" && w[1] == "none"));
    }

    #[test]
    fn risk_without_a_brain() {
        for (app, risk) in [("/tmp/x", "high"), ("~/Downloads/a", "high"), ("./setup.AppImage", "high"), ("/usr/bin/ls", "low"), ("foo", "medium")] {
            assert_eq!(assess_risk(app, None, "claude").0, risk, "{app}");
        }
        assert_eq!((tier_for_risk("low"), tier_for_risk("medium"), tier_for_risk("high")), ("light", "strong", "vm"));
    }
}
