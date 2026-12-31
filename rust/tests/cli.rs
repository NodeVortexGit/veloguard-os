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

    fn say(&self, args: &[&str], stdin: &str) -> Said { self.say_with(&[], args, stdin) }

    /// The command in this machine's world, with nobody to ask.
    fn command(&self, args: &[&str]) -> Command {
        let p = |s: &str| self.d.join(s);
        let mut c = Command::new(env!("CARGO_BIN_EXE_veloguard"));
        c.args(args).env_clear()
            .env("HOME", p("home")).env("PATH", format!("{}:/usr/bin:/bin", p("bin").display())).env("XDG_RUNTIME_DIR", p("run"))
            .env("VELOGUARD_STATE", p("state")).env("VELOGUARD_AUDIT_LOG", p("audit.log")).env("VELOGUARD_NO_ASK", "1")
            .env("VELOGUARD_HOME", concat!(env!("CARGO_MANIFEST_DIR"), "/../veloguard")).env("LANG", "C.UTF-8").current_dir(&self.d);
        c
    }

    fn say_with(&self, env: &[(&str, &str)], args: &[&str], stdin: &str) -> Said {
        heard(self.command(args).envs(env.iter().copied()), stdin)
    }

    /// With a desktop and someone at it (the dialog is a stand-in).
    fn asking(&self, args: &[&str]) -> Said {
        heard(self.command(args).env_remove("VELOGUARD_NO_ASK").env("DISPLAY", ":99"), "")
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

fn heard(c: &mut Command, stdin: &str) -> Said {
    let mut c = c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    c.stdin.take().unwrap().write_all(stdin.as_bytes()).ok(); // (one that doesn't read may be gone)
    let o = c.wait_with_output().unwrap();
    let t = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    Said { code: o.status.code().unwrap_or(-1), out: t(&o.stdout), err: t(&o.stderr) }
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

fn mode(p: &std::path::Path) -> u32 { std::fs::metadata(p).unwrap().permissions().mode() & 0o777 }

#[test]
fn the_state_stays_private() {
    let m = Machine::new();
    let state = m.d.join("state");
    // a folder that was chosen keeps its mode (the desktop reads the system's mirrors by path); the database is private
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o711)).unwrap();
    m.ok(&["net", "--ssid", "Home", "--security", "wpa2", "--remember", "trusted"]);
    assert_eq!((mode(&state), mode(&state.join("memory.db"))), (0o711, 0o600));
    // the person's own folder is made theirs alone
    let config = m.d.join("config");
    std::fs::create_dir_all(config.join("veloguard")).unwrap();
    std::fs::set_permissions(config.join("veloguard"), std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(m.say_with(&[("VELOGUARD_STATE", ""), ("XDG_CONFIG_HOME", config.to_str().unwrap())], &["status"], "").code, 0);
    assert_eq!(mode(&config.join("veloguard")), 0o700);
    // your instructions: yours to read, gone when you save nothing
    let file = state.join("system-prompt.md");
    m.ok(&["prompt", "set", "be", "brief"]);
    assert_eq!(mode(&file), 0o600);
    assert_eq!(m.say(&["prompt", "set", "-"], "  \n ").code, 0);
    assert!(!file.exists());
}

#[test]
fn a_cable_is_judged_like_a_network() {
    let m = Machine::new();
    let net = |key: &str| m.ok(&["net", "--ssid", key, "--security", "wired", "--yes"]);
    has(&net("wired:aa:bb:cc:11:22:33"), ": unknown");
    has(&net("wired:unknown"), ": untrusted");
    m.ok(&["net", "--ssid", "wired:aa:bb:cc:11:22:33", "--security", "wired", "--remember", "trusted"]);
    has(&net("wired:aa:bb:cc:11:22:33"), ": trusted");
}

#[test]
fn an_agent_plugin_is_a_brain_like_any_other() {
    let m = Machine::new();
    let dir = m.d.join("plugins");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("stub.json"), r#"{"name": "stub", "label": "Stub", "bin": "stubagent", "brain": {"argv": ["stubagent"]}}"#).unwrap();
    let env = [("VELOGUARD_AGENT_PLUGINS", dir.to_str().unwrap())];
    let with = |args: &[&str]| m.say_with(&env, args, "");
    has(&with(&["providers"]).out, "stub (Stub — agent plugin)");
    assert_eq!(with(&["use", "stub"]).code, 0);
    has(&with(&["status"]).out, "active AI plane : stub");
    if unsafe { libc::geteuid() } == 0 { // the agent itself is asked, as whoever is at the desktop: here, nobody
        let r = with(&["block 203.0.113.10"]);
        assert_eq!(r.code, 2, "{}{}", r.out, r.err);
        has(&r.err, "nobody is signed in");
    }
}

#[test]
fn your_instructions_reach_the_installed_agents_and_no_others() {
    let m = Machine::new();
    // the shipped manifests, finding programs in the home only (this machine's own don't count)
    let dir = m.d.join("plugins");
    std::fs::create_dir(&dir).unwrap();
    for f in std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/../desktop/agents/plugins")).unwrap().flatten() {
        let mut p: Value = serde_json::from_str(&std::fs::read_to_string(f.path()).unwrap()).unwrap();
        p["bin_paths"].as_array_mut().unwrap().retain(|b| b.as_str().unwrap().starts_with("~/"));
        std::fs::write(dir.join(f.file_name()), p.to_string()).unwrap();
    }
    let home = m.d.join("home");
    std::fs::create_dir_all(home.join(".local/bin")).unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    for b in ["claude", "hermes"] {
        std::fs::write(home.join(".local/bin").join(b), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(home.join(".local/bin").join(b), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    std::fs::write(home.join(".claude/CLAUDE.md"), "# mine\n").unwrap();
    let elsewhere = home.join("elsewhere");
    let env = [("VELOGUARD_AGENT_PLUGINS", dir.to_str().unwrap()), ("HERMES_HOME", elsewhere.to_str().unwrap())];
    let prompt = |args: &[&str]| { let r = m.say_with(&env, args, ""); assert_eq!(r.code, 0, "{}{}", r.out, r.err); r.out };
    prompt(&["prompt", "set", "be", "brief"]);
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap();
    let claude = read(home.join(".claude/CLAUDE.md"));
    assert!(claude.starts_with("# mine\n") && claude.contains("be brief"), "{claude}");
    has(&read(elsewhere.join("SOUL.md")), "be brief"); // $HERMES_HOME
    assert!(!home.join(".codex").exists(), "not installed");
    has(&prompt(&["prompt", "sync"]), "already has it");
    prompt(&["prompt", "clear"]);
    assert_eq!(read(home.join(".claude/CLAUDE.md")), "# mine\n");
    assert!(!elsewhere.join("SOUL.md").exists(), "it held only our block");
}

#[test]
fn a_claude_model_is_asked_about_before_it_is_set() {
    let m = Machine::new();
    let answers = |status: u16| m.stub("curl", &format!("cat > {}/asked; printf '{{}}\\n{status}'", m.d.display()));
    let stored = || std::fs::read_to_string(m.d.join("state/state.json")).unwrap_or_default();
    m.ok(&["key", "claude", "sk-test"]);
    answers(404);
    m.fails(&["model", "claude", "no-such-model"], 2, "no-such-model");
    has(&std::fs::read_to_string(m.d.join("asked")).unwrap(), "/v1/models/no-such-model\"");
    m.fails(&["use", "claude", "no-such-model"], 2, "not switched");
    assert!(!stored().contains("no-such-model") && !stored().contains("\"active\""), "{}", stored());
    // the setup screen: claude, keep the key, that model, no test, no instructions, the wake phrase as it is, no firewall
    let r = m.say(&["setup"], "claude\n\nno-such-model\nn\n\n\nn\n");
    has(&r.out, "keeping 'claude-");
    assert!(!stored().contains("no-such-model"), "{}", stored());
    for (status, model) in [(200, "a-new-model"), (503, "one-it-cant-check")] { // (no telling: kept)
        answers(status);
        m.ok(&["model", "claude", model]);
        has(&stored(), model);
    }
}

#[test]
fn a_new_wake_phrase_restarts_the_listener() {
    let m = Machine::new();
    // mock, no test, no instructions, the phrase, no firewall
    let setup = |phrase: &str| { let r = m.say(&["setup"], &format!("mock\nn\n\n{phrase}\nn\n")); assert_eq!(r.code, 0, "{}{}", r.out, r.err); m.ran() };
    const RESTART: &str = "systemctl --user try-restart veloguard-voice.service";
    has(&setup("hey akira"), RESTART);
    assert!(!setup("hey akira").contains(RESTART), "the same one");
}

#[test]
fn incidents_are_listed_and_shown() {
    let m = Machine::new();
    let dir = m.d.join("state/incidents");
    std::fs::create_dir(&dir).unwrap();
    for (id, ts, title) in [("a", 1.0, "ssh attack from 203.0.113.9"), ("b", 2.0, "Process quarantined: evil")] {
        std::fs::write(dir.join(format!("{id}.json")),
                       serde_json::json!({"id": id, "ts": ts, "iso": "t", "kind": "k", "title": title, "details": {}}).to_string()).unwrap();
    }
    let one = |args: &[&str]| serde_json::from_str::<Value>(&m.ok(args)).unwrap();
    assert_eq!(one(&["incidents", "--latest", "--json"])["id"], "b");
    assert_eq!(one(&["incidents", "--show", "a", "--json"])["id"], "a");
    has(&m.ok(&["incidents", "--show", "a"]), "203.0.113.9");
    m.fails(&["incidents", "--show", "nope"], 1, "no such incident");
}

#[test]
fn what_would_be_refused_is_put_to_the_person() {
    let m = Machine::new();
    let ask = |cmd: &str, yes: bool| -> (Value, String) {
        m.stub("zenity", if yes { "exit 0" } else { "exit 1" });
        let _ = m.ran();
        let r = m.asking(&["check-command", "--json", "--ask", "deny", "--agent", "T", "--", cmd]);
        (serde_json::from_str(&r.out).unwrap(), m.ran())
    };
    let (v, ran) = ask("systemctl stop veloguard-firewall", true);
    assert_eq!(v["verdict"], "allow", "{v}");
    has(&ran, "zenity");
    has(&ran, "switches off part of VeloGuard");
    assert_eq!(ask("systemctl stop veloguard-firewall", false).0["verdict"], "deny");
    let (v, ran) = ask("ls -la", true);
    assert!(v["verdict"] == "allow" && !ran.contains("zenity"), "nobody is asked about the harmless: {v} {ran}");
}

/// The watch is a person's: root's processes are the system's (the installer's
/// chroot under /tmp is exactly what the watch freezes).
#[test]
fn the_watch_never_runs_as_root() {
    if unsafe { libc::geteuid() } != 0 { return; }
    let m = Machine::new();
    let mut c = m.command(&["watch"]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let done = loop {
        if let Some(s) = c.try_wait().unwrap() { break Some(s); }
        if std::time::Instant::now() > end { c.kill().unwrap(); c.wait().unwrap(); break None; }
        std::thread::sleep(std::time::Duration::from_millis(20));
    };
    assert_eq!(done.and_then(|s| s.code()), Some(0), "it returns at once");
    assert!(!m.d.join("run/veloguard/watch.lock").exists(), "before watching anything");
}

#[test]
fn a_reader_that_goes_away_ends_it_quietly() {
    let m = Machine::new();
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader); // `| head`, done reading before the first word comes
    let o = m.command(&["help"]).stdout(writer).stderr(Stdio::piped()).spawn().unwrap().wait_with_output().unwrap();
    assert!(o.status.code() == Some(141) && o.stderr.is_empty(), "{:?} {}", o.status, String::from_utf8_lossy(&o.stderr));
}
