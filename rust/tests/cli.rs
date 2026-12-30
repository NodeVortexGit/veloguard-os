//! The `veloguard` command as people, units and helpers run it: a home of its
//! own, stand-ins for the programs it calls, and what it says, records and runs.

use serde_json::Value;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use veloguard::sys::TempDir;

struct Machine { d: PathBuf, _tmp: TempDir }

struct Said { code: i32, out: String, err: String }

impl Machine {
    fn new() -> Machine {
        let tmp = TempDir::new("vg-cli-").unwrap();
        let m = Machine { d: std::fs::canonicalize(&tmp.0).unwrap(), _tmp: tmp };
        for f in ["home", "bin", "run/veloguard", "state"] { std::fs::create_dir_all(m.d.join(f)).unwrap(); }
        for (name, does) in [("nft", ""), ("wg-quick", ""), ("notify-send", "echo 7"), ("systemctl", ""), ("loginctl", ""), ("resolvectl", "echo 'Link 2 (eth0): 192.168.1.53'"),
                             ("ip", r#"case "$*" in *route*) echo '[{"dst":"default","gateway":"192.168.1.1","dev":"eth0"}]';; *) echo '[]';; esac"#)] {
            m.stub(name, does);
        }
        m
    }

    fn stub(&self, name: &str, does: &str) {
        let p = self.d.join("bin").join(name);
        std::fs::write(&p, format!("#!/bin/sh\necho \"{name} $*\" >> {}/ran\n{does}\n", self.d.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn say(&self, args: &[&str], stdin: &str) -> Said {
        let p = |s: &str| self.d.join(s);
        let mut c = Command::new(env!("CARGO_BIN_EXE_veloguard")).args(args).env_clear()
            .env("HOME", p("home")).env("PATH", format!("{}:/usr/bin:/bin", p("bin").display())).env("XDG_RUNTIME_DIR", p("run"))
            .env("VELOGUARD_STATE", p("state")).env("VELOGUARD_AUDIT_LOG", p("audit.log")).env("VELOGUARD_NO_ASK", "1")
            .env("VELOGUARD_HOME", concat!(env!("CARGO_MANIFEST_DIR"), "/../veloguard")).env("LANG", "C.UTF-8")
            .current_dir(&self.d).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        c.stdin.take().unwrap().write_all(stdin.as_bytes()).ok(); // (one that doesn't read may be gone)
        let o = c.wait_with_output().unwrap();
        let t = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
        Said { code: o.status.code().unwrap_or(-1), out: t(&o.stdout), err: t(&o.stderr) }
    }

    #[track_caller]
    fn ok(&self, args: &[&str]) -> String {
        let r = self.say(args, "");
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        r.out
    }

    #[track_caller]
    fn fails(&self, args: &[&str], code: i32, why: &str) {
        let r = self.say(args, "");
        assert_eq!(r.code, code, "{args:?}: {}{}", r.out, r.err);
        has(&(r.out + &r.err), why);
    }

    /// What was run (and forgets it).
    fn ran(&self) -> String {
        let t = std::fs::read_to_string(self.d.join("ran")).unwrap_or_default();
        let _ = std::fs::remove_file(self.d.join("ran"));
        t
    }

    fn audit(&self) -> Vec<Value> {
        std::fs::read_to_string(self.d.join("audit.log")).unwrap_or_default().lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

#[track_caller]
fn has(text: &str, want: &str) { assert!(text.contains(want), "{text:?} should have {want:?}"); }

#[test]
fn choosing_a_brain() {
    let m = Machine::new();
    has(&m.ok(&["status"]), "mock");
    m.ok(&["use", "ollama", "qwen3"]);
    has(&m.ok(&["status"]), "qwen3");
    m.fails(&["use", "nope"], 2, "nope");
    m.fails(&["use"], 2, "usage");
    m.fails(&["model", "x"], 2, "usage");
    m.ok(&["host", "ollama", "http://127.0.0.1:1"]);
    m.fails(&["host", "ollama", "ftp://x"], 2, "http");
    let r = m.say(&["key", "claude", "sk-secret-1"], "");
    assert_eq!((r.code, (r.out + &r.err).contains("sk-secret-1")), (0, false), "the key isn't said back");
    for f in std::fs::read_dir(m.d.join("state")).unwrap().flatten() {
        if std::fs::read_to_string(f.path()).unwrap_or_default().contains("sk-secret-1") {
            assert_eq!(f.metadata().unwrap().permissions().mode() & 0o077, 0, "{:?} is the owner's alone", f.path());
        }
    }
    assert!(!m.audit().iter().any(|e| e.to_string().contains("sk-secret-1")));
    let r = m.say(&["key", "claude"], "sk-secret-2\n"); // asked for: never in the process list
    assert_eq!((r.code, (r.out + &r.err).contains("sk-secret-2")), (0, false));
    has(&m.ok(&["providers"]), "claude");
}

#[test]
fn an_intent_is_judged_shown_and_recorded() {
    let m = Machine::new();
    m.fails(&["block 203.0.113.10"], 1, "aborted"); // nobody said yes
    assert_eq!(m.audit().last().unwrap()["result"], "aborted_by_user");
    has(&m.ok(&["--yes", "block 203.0.113.10"]), "[dry-run] nft add element inet veloguard blocklist { 203.0.113.10 }");
    assert!(!m.ran().contains("nft"), "a dry run runs nothing");
    assert_eq!(m.audit().last().unwrap()["result"], "executed");
    has(&m.ok(&["--apply", "--yes", "block", "203.0.113.10"]), "203.0.113.10");
    has(&m.ran(), "nft add element inet veloguard blocklist { 203.0.113.10 }");
    for what in ["block 192.168.1.1", "block 127.0.0.1"] {
        assert_ne!(m.say(&["--apply", "--yes", what], "").code, 0, "{what} is protected");
        assert!(!m.ran().contains("nft"));
        assert_eq!(m.audit().last().unwrap()["result"], "denied", "{what}");
    }
    has(&m.ok(&["list blocked"]), "blocklist6");
    m.fails(&["--adapter", "nope", "block 203.0.113.10"], 2, "nope");
    has(&m.ok(&["--version"]), "VeloGuard ");
    has(&m.ok(&["audit", "verify"]), "entries intact");
    std::fs::write(m.d.join("audit.log"), std::fs::read_to_string(m.d.join("audit.log")).unwrap().replacen("203.0.113.10", "203.0.113.99", 1)).unwrap();
    m.fails(&["audit", "verify"], 1, "changed after it was written");
}

#[test]
fn a_network_is_judged_by_what_it_is_and_what_the_person_said() {
    let m = Machine::new();
    let net = |words: &[&str]| m.say(&[&["net"], words].concat(), "");
    has(&net(&["--ssid", "Cafe", "--security", "open"]).out, "untrusted");
    let r = net(&["--ssid", "-x", "--security", "open", "--yes", "--apply"]); // an access point picks its own name
    has(&r.out, "network '-x': untrusted");
    has(&(r.out + &r.err), "VPN not applied"); // (none set up here)
    let home = &["--ssid", "Home", "--security", "wpa2", "--yes", "--apply"][..];
    for (said, then) in [("trusted", "no VPN needed"), ("untrusted", "auto-protecting")] {
        assert_eq!(net(&["--ssid", "Home", "--security", "wpa2", "--remember", said]).code, 0);
        has(&net(home).out, then);
    }
    m.fails(&["net", "--ssid", "Home", "--remember", "maybe"], 2, "trusted");
    has(&net(&[]).out, "network '(unknown)': untrusted"); // what can't be told isn't trusted
}

#[test]
fn standing_instructions() {
    let m = Machine::new();
    m.ok(&["prompt", "set", "answer", "in", "Bulgarian"]);
    has(&m.ok(&["prompt"]), "answer in Bulgarian");
    assert_eq!(m.say(&["prompt", "set", "-"], "be brief\r\nand kind\n").code, 0);
    has(&m.ok(&["prompt", "show"]), "be brief\nand kind");
    m.ok(&["prompt", "clear"]);
    assert!(!m.ok(&["prompt"]).contains("be brief"));
    m.fails(&["prompt", "bogus"], 2, "usage");
}

#[test]
fn a_program_runs_boxed_or_not_at_all() {
    let m = Machine::new();
    m.stub("bwrap", "echo in the box");
    let r = m.say(&["run-safe", "--tier", "light", "ls", "--apply", "-la"], "");
    has(&r.out, "[dry-run] bwrap");
    has(&r.out, "ls --apply -la"); // its own options stay its own
    assert!(!m.ran().contains("bwrap"));
    let r = m.say(&["run-safe", "--tier", "light", "--apply", "echo", "hi there"], "");
    assert_eq!((r.code, r.out.contains("in the box")), (0, true), "{}{}", r.out, r.err);
    let ran = m.ran();
    has(&ran, "--unshare-net");
    has(&ran, &m.d.join("home").to_string_lossy()); // the home is hidden
    m.fails(&["run-safe"], 2, "usage");
}

#[test]
fn the_guard_answers_agents_and_helpers() {
    let m = Machine::new();
    let r = m.say(&["check-command", "--json"], "rm -rf /opt/veloguard");
    let v: Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!((r.code != 0, v["verdict"].as_str().or(v["decision"].as_str()).is_some()), (true, true), "{v}");
    assert_eq!(m.say(&["check-command"], "ls -la").code, 0);
    has(&m.ok(&["incidents"]), "no incidents");
    assert_eq!(serde_json::from_str::<Value>(&m.ok(&["incidents", "--json"])).unwrap(), Value::Array(vec![]));
    let agents: Value = serde_json::from_str(&m.ok(&["agents", "json"])).unwrap();
    let names: Vec<&str> = agents.as_array().unwrap().iter().map(|a| a["name"].as_str().unwrap()).collect();
    assert!(["claude-code", "codex", "hermes"].iter().all(|n| names.contains(n)), "{names:?}");
    for l in m.ok(&["agents", "tsv"]).lines() { assert_eq!(l.split('\t').count(), 6, "{l}"); }
    m.fails(&["agents", "launch", "nope"], 2, "nope");
    // nobody to ask: no
    let r = m.say(&["approve", "--agent", "Codex", "--class", "root", "--reason", "x", "--", "pacman", "-S", "x"], "");
    let v: Value = serde_json::from_str(&r.out).unwrap();
    assert_eq!((v["approved"].as_bool(), r.code != 0), (Some(false), true), "{v}");
    // MCP, one request
    let r = m.say(&["mcp"], "{\"jsonrpc\": \"2.0\", \"id\": 1, \"method\": \"ping\"}\n");
    assert_eq!(serde_json::from_str::<Value>(&r.out).unwrap()["result"], serde_json::json!({}));
}

#[test]
fn odd_words_are_refused_not_guessed() {
    let m = Machine::new();
    for (args, code) in [(&["watch", "bogus"][..], 2), (&["integrity", "bogus"], 2), (&["update", "bogus"], 2), (&["agent"], 2), (&["agent", "--max-steps", "x", "y"], 2),
                         (&["honeypot", "--ports", "99999"], 2), (&["analyze"], 2), (&["analyze", "/no/such/capture"], 2), (&["detonate"], 2), (&["--frobnicate"], 2)] {
        let r = m.say(args, "");
        assert_eq!(r.code, code, "{args:?}: {}{}", r.out, r.err);
        assert!(!r.err.is_empty(), "{args:?} says why");
    }
    let r = m.say(&[], "");
    assert!((r.out + &r.err).contains("veloguard — an AI proposes"));
    has(&m.ok(&["help"]), "Protection");
}
