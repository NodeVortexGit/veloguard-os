//! The `veloguard` command: put a security intent through the guard, look after
//! the machine, choose the brain. Every verb a person, a unit or a helper calls
//! is here or one call away (wizard.rs: setup, update.rs: update, watch.rs,
//! sysdeploy.rs).

use crate::actions::{Action, ActionType};
use crate::ai::{self, Brain};
use crate::executor::Executor;
use crate::policy::{self, Decision, Engine, Verdict};
use crate::pyjson::repr;
use crate::{agent, agent_plugins, analyst, approve, audit, cmdguard, honeypot, incident, integrity, ip, mcp, memory, microvm, netclass,
            owner_prompt, shlex, state, sys, sysdeploy, update, updater, vlayer, watch, wizard};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const USAGE: &str = r#"veloguard — an AI proposes, the policy decides, you say yes

  veloguard "block 203.0.113.10"                 what it would do (a dry run)
  veloguard --apply "block 203.0.113.10"         for real; asks where it matters
       [--yes] [--adapter BRAIN] [--policy FILE]
  veloguard --setup [--apply]                    the guard's own firewall table

The brain (a change counts from the next question on)
  setup                            the setup screen
  status | providers               what's active, what there is
  use BRAIN [MODEL]                claude, ollama, snn, mock, or an installed agent
  model BRAIN MODEL
  key claude [KEY]                 your Anthropic API key (asked for when left out)
  host ollama URL
  prompt [show | set TEXT | set - | edit | clear | sync]
                                   your standing instructions: one prompt, any brain
  agents [list | test NAME]        the AI agents on this machine

Protection
  net --ssid NAME [--security KIND] [--apply] [--yes]   judge a network; VPN if untrusted
  watch [status]                   downloads, new processes, incidents (a user service)
  incidents [--latest | --show ID] [--json]
  honeypot [--ports 2222,8080] [--analyze] [--block] [--apply]
  analyze CAPTURE                  have the brain diagnose a honeypot capture
  run-safe [--tier light|strong|vm] [--net] [--apply] COMMAND…
  detonate FILE [--seconds N]      run it in a throwaway micro-VM, without a network
  integrity check | update | reseal
  audit verify
  update …                         see veloguard update --help
  voice [status | test WAV… | enroll-files WAV… | forget]

Agents
  agent [--autonomy read|guarded|full] [--apply] [--max-steps N] "GOAL"
  mcp                              the MCP server (Claude Code, Codex, …)
  check-command [--json] [--read PATH | --write PATH] [-- COMMAND…]
  approve --agent NAME [--reason WHY] [--class C] [--cwd DIR] -- WHAT"#;

// --- reading arguments, asking, printing ----------------------------------------------

/// A verb's arguments: switches, options with a value (`--x V`, `--x=V`; the
/// value is taken as it is, even with a leading dash: whoever runs an access
/// point names the network), and the plain words.
#[derive(Default)]
pub(crate) struct Args { on: HashSet<String>, val: HashMap<String, String>, pub rest: Vec<String> }

impl Args {
    /// Err: the exit code, the reason already said. `command`: the options end at
    /// the first plain word (what follows is somebody else's command line).
    pub fn parse(usage: &str, args: &[String], switches: &[&str], values: &[&str], command: bool) -> Result<Args, i32> {
        let (mut out, mut it) = (Args::default(), args.iter());
        let wrong = |why: String| { eprintln!("veloguard: {why}\nusage: veloguard {usage}"); Err(2) };
        while let Some(a) = it.next() {
            let (k, v) = a.split_once('=').filter(|_| a.starts_with("--")).map_or((a.as_str(), None), |(k, v)| (k, Some(v)));
            if values.contains(&k) {
                match v.map(str::to_string).or_else(|| it.next().cloned()) {
                    Some(v) => { out.val.insert(k.into(), v); }
                    None => return wrong(format!("{k} needs a value")),
                }
            } else if v.is_none() && switches.contains(&k) {
                out.on.insert(k.into());
            } else if ["-h", "--help"].contains(&k) {
                println!("usage: veloguard {usage}");
                return Err(0);
            } else if a == "--" {
                out.rest.extend(it.by_ref().cloned());
            } else if a.starts_with('-') && a.len() > 1 {
                return wrong(format!("unknown option {a}"));
            } else {
                out.rest.push(a.clone());
                if command { out.rest.extend(it.by_ref().cloned()); }
            }
        }
        Ok(out)
    }

    pub fn on(&self, k: &str) -> bool { self.on.contains(k) }

    pub fn get(&self, k: &str) -> Option<&str> { self.val.get(k).map(String::as_str) }
}

/// One line from the person; None at the end of the input.
pub(crate) fn line() -> Option<String> {
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    std::io::stdin().read_line(&mut s).ok().filter(|n| *n > 0).map(|_| s.trim().to_string())
}

/// Yes, said out loud: no input, or anything else, is a no.
pub(crate) fn said_yes() -> bool { line().is_some_and(|a| ["y", "yes"].contains(&a.to_lowercase().as_str())) }

pub(crate) fn paint(code: &str, s: &str) -> String {
    if std::io::stdout().is_terminal() { format!("\x1b[{code}m{s}\x1b[0m") } else { s.to_string() }
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str { v.get(k).and_then(Value::as_str).unwrap_or("") }

/// `f` with the parsed arguments, or parse's own exit code.
macro_rules! args {
    ($($a:expr),*) => { match Args::parse($($a),*) { Ok(a) => a, Err(code) => return code } };
}

fn failed(why: impl std::fmt::Display) -> i32 { eprintln!("veloguard: {why}"); 1 }

// --- the brain ------------------------------------------------------------------------------

struct Active { brain: Box<dyn Brain>, provider: String, model: Option<String> }

/// The active brain; None (and why, on stderr) when it can't start.
fn active() -> Option<Active> {
    let provider = state::active(None);
    let cfg = state::config_for(&provider);
    match ai::get(&provider, &cfg) {
        Ok(brain) => Some(Active { brain, provider, model: cfg.model }),
        Err(e) => { eprintln!("  (AI analysis disabled: {e})"); None }
    }
}

/// The API's no to a Claude model id, asked when it's set rather than at the
/// first question (None: it has it, or there's no telling: offline, no key).
pub(crate) fn unknown_claude_model(model: &str) -> Option<String> {
    ai::Claude::new(Some(model), state::get_key("claude")).check_model()
}

fn use_brain(rest: &[String]) -> i32 {
    let Some(p) = rest.first() else { eprintln!("usage: veloguard use BRAIN [MODEL]"); return 2 };
    if !state::providers().contains(p) {
        eprintln!("unknown provider {} (choices: {})", repr(p), state::providers().join(", "));
        return 2;
    }
    let model = rest.get(1);
    if let Some(no) = model.filter(|_| p == "claude").and_then(|m| unknown_claude_model(m)) {
        eprintln!("not switched: {no}");
        return 2;
    }
    if let Err(e) = state::set_active(p).and_then(|()| model.map_or(Ok(()), |m| state::set_model(p, m))) { return failed(e); }
    println!("active AI plane → {p}{}", model.map(|m| format!("  (model: {m})")).unwrap_or_default());
    match p.as_str() {
        "snn" => println!("  ⚠ {}", ai::SNN_PENDING),
        "claude" if state::get_key("claude").is_none() => println!("  ⚠ no Claude API key yet — set one: veloguard key claude"),
        "ollama" => println!("  ℹ using local Ollama at {} — make sure `ollama serve` is running and the model is pulled",
                             state::host_for("ollama").unwrap_or_default()),
        _ => if let Some(pl) = agent_plugins::get(p) {
            let st = pl.status(&agent_plugins::my_home());
            if st["installed"] != true { println!("  ⚠ {} is not installed — veloguard-agent install {p}", pl.label); }
            else if st["config"] != true { println!("  ⚠ {} looks signed out — sign in once: {}", pl.label, pl.signin); }
            println!("  ℹ {} answers as the brain in a throwaway sandbox; check it with: veloguard agents test {p}", pl.label);
        },
    }
    audit::record(json!({"control": "use", "provider": p, "model": (p != "mock").then(|| state::model_for(p)).flatten(), "result": "ok"}));
    0
}

fn set_model(rest: &[String]) -> i32 {
    let [p, model, ..] = rest else { eprintln!("usage: veloguard model BRAIN MODEL"); return 2 };
    if p == "mock" || !state::providers().contains(p) {
        eprintln!("cannot set a model for {}", repr(p));
        return 2;
    }
    let rec = |result: &str| audit::record(json!({"control": "model", "provider": p, "model": model, "result": result}));
    if let Some(no) = (p == "claude").then(|| unknown_claude_model(model)).flatten() {
        eprintln!("not set: {no}");
        rec("unknown model");
        return 2;
    }
    if let Err(e) = state::set_model(p, model) { return failed(e); }
    println!("{p} model → {model}");
    rec("ok");
    0
}

fn set_key(rest: &[String]) -> i32 {
    if rest.first().map(String::as_str) != Some("claude") { eprintln!("usage: veloguard key claude [KEY]"); return 2; }
    let key = rest.get(1).filter(|k| *k != "-").cloned().or_else(|| wizard::secret("Claude API key")).unwrap_or_default();
    if key.is_empty() { eprintln!("no key given — nothing changed"); return 2; }
    if let Err(e) = state::set_key("claude", &key) { return failed(e); }
    println!("claude API key stored (chmod 600, never logged)");
    audit::record(json!({"control": "key", "provider": "claude", "result": "ok"}));
    0
}

fn set_host(rest: &[String]) -> i32 {
    let [p, url, ..] = rest else { eprintln!("usage: veloguard host ollama URL"); return 2 };
    if p != "ollama" || !(url.starts_with("http://") || url.starts_with("https://")) {
        eprintln!("usage: veloguard host ollama URL   (http://… or https://…)");
        return 2;
    }
    if let Err(e) = state::set_host(p, url) { return failed(e); }
    println!("ollama host → {url}");
    audit::record(json!({"control": "host", "provider": p, "host": url, "result": "ok"}));
    0
}

fn providers() -> i32 {
    for p in state::providers() {
        println!("  {p}{}", match p.as_str() {
            "mock" => " (offline keyword fallback)".to_string(),
            "snn" => " (local SNN brain — model pending)".into(),
            "claude" => " (Anthropic API — needs a key)".into(),
            "ollama" => " (local model via Ollama — private, free)".into(),
            _ => agent_plugins::get(&p).map(|pl| format!(" ({} — agent plugin)", pl.label)).unwrap_or_default(),
        });
    }
    0
}

pub(crate) fn status() -> i32 {
    let active = state::active(None);
    println!("active AI plane : {active}\nproviders:");
    let model = |p: &str| state::model_for(p).unwrap_or_default();
    for p in state::providers() {
        println!("  {} {p:<11}{}", if p == active { "➤" } else { " " }, match p.as_str() {
            "mock" => String::new(),
            "snn" => format!(" model={}  [model code pending]", state::model_for("snn").unwrap_or_else(|| "(default path)".into())),
            "claude" => format!(" model={}  ({})", model("claude"), if state::get_key("claude").is_some() { "key set" } else { "no key" }),
            "ollama" => format!(" model={}  host={}", model("ollama"), state::host_for("ollama").unwrap_or_default()),
            _ => agent_plugins::get(&p).map(|pl| {
                let st = pl.status(&agent_plugins::my_home());
                format!(" {}: {}", pl.label, if st["installed"] != true { "not installed" } else if st["config"] != true { "installed, signed out?" }
                                             else { "installed" })
            }).unwrap_or_default(),
        });
    }
    0
}

fn agents(rest: &[String]) -> i32 {
    let home = agent_plugins::my_home();
    let get = |name: &str| agent_plugins::get(name).ok_or_else(|| {
        let have: Vec<String> = agent_plugins::load_all().into_iter().map(|p| p.name).collect();
        eprintln!("no agent plugin {} (have: {})", repr(name), have.join(", "));
        2
    });
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    match words[..] {
        [] | ["list"] => {
            let active = state::active(None);
            for p in agent_plugins::load_all() {
                let st = p.status(&home);
                let say = if st["installed"] != true { "not installed".to_string() }
                    else if st["config"] != true { format!("installed — sign in: {}", p.signin) } else { "installed".into() };
                println!("  {} {:<12} {:<14} {say}", if p.name == active { "➤" } else { " " }, p.name, p.label);
            }
            0
        }
        ["json"] => { println!("{}", Value::from(agent_plugins::load_all().iter().map(|p| p.status(&home)).collect::<Vec<_>>())); 0 }
        // for veloguard-agent: name, label, installed, signed in, program, how to sign in
        ["tsv"] => {
            for p in agent_plugins::load_all() {
                let st = p.status(&home);
                let bit = |k: &str| if st[k] == true { "1" } else { "0" };
                println!("{}", [&p.name, &p.label, bit("installed"), bit("config"), text(&st, "bin"), &p.signin].join("\t"));
            }
            0
        }
        // …and its own app's command line, NUL-separated
        ["launch", name] => match get(name) {
            Ok(p) => match p.launch_argv(&home) {
                Some(argv) => { print!("{}\0", argv.join("\0")); 0 }
                None => 1,
            },
            Err(code) => code,
        },
        ["test", name] => match get(name) {
            Err(code) => code,
            Ok(p) => match agent_plugins::run_brain(name, "You are a connectivity check. Follow the instruction exactly.",
                                                    "Reply with exactly the word VELOGUARD-OK and nothing else.",
                                                    state::config_for(name).model.as_deref(), 120) {
                Err(e) => { println!("✗ {}: {e}", p.label); 1 }
                Ok(t) => {
                    let ok = t.contains("VELOGUARD-OK");
                    println!("{} {} answered: {}", if ok { "✓" } else { "✗" }, p.label, repr(sys::head(&t, 200)));
                    if ok { 0 } else { 1 }
                }
            },
        },
        ["handoff", name, kind] => match agent_plugins::handoff(name, kind, &cmdguard::read_stdin(), None) {
            Ok(v) => { println!("{v}"); 0 }
            Err(e) => { eprintln!("{e}"); 1 }
        },
        _ => { eprintln!("usage: veloguard agents [list | json] | test NAME | handoff NAME error|incident  (the text on stdin)"); 2 }
    }
}

/// Your standing instructions for VeloGuard's agent — one prompt, any brain.
fn prompt(rest: &[String]) -> i32 {
    let words: Vec<&str> = rest.iter().map(String::as_str).collect();
    let saved = |t: Result<String, String>| match t {
        Err(e) => failed(e),
        Ok(t) => {
            if t.is_empty() { println!("standing instructions cleared"); }
            else { println!("standing instructions saved ({} characters)", t.chars().count()); }
            for l in owner_prompt::sync(&[]) { println!("  {l}"); }
            0
        }
    };
    match words[..] {
        [] | ["show"] => {
            let t = owner_prompt::get();
            if t.is_empty() { println!("no standing instructions yet — veloguard-agent prompt edit"); return 0; }
            println!("{t}");
            let files: Vec<String> = owner_prompt::instruction_files(&sys::home()).into_iter().map(|(_, l, _)| l).collect();
            eprintln!("\n({} — every brain gets it, and the agents' own files: {})", owner_prompt::path().display(),
                      if files.is_empty() { "no agent installed yet".into() } else { files.join(", ") });
            0
        }
        ["set", "-"] => saved(owner_prompt::put(&cmdguard::read_stdin())),
        ["set", ..] => saved(owner_prompt::put(&words[1..].join(" "))),
        ["clear"] => saved(owner_prompt::put("")),
        ["edit"] => {
            let f = owner_prompt::path();
            if !f.exists() { // an empty one to write in (yours only)
                if let Err(e) = sys::write_file(&f, b"", 0o600) { return failed(format!("can't write {}: {e}", f.display())); }
            }
            let editor = ["VISUAL", "EDITOR"].iter().find_map(|v| std::env::var(v).ok().filter(|v| !v.is_empty())).unwrap_or("nano".into());
            let argv = shlex::split(&editor).ok().filter(|a| !a.is_empty()).unwrap_or_else(|| vec!["nano".into()]);
            if let Err(e) = sys::command(&argv).arg(&f).status() { return failed(format!("{}: {e}", argv[0])); }
            saved(owner_prompt::put(&std::fs::read_to_string(&f).unwrap_or_default()))
        }
        ["sync", ..] => {
            let done = owner_prompt::sync(&rest[1..]);
            for l in &done { println!("  {l}"); }
            if done.is_empty() { println!("  every agent already has it"); }
            0
        }
        _ => { eprintln!("usage: veloguard prompt [show | set TEXT | set - | edit | clear | sync [AGENT…]]"); 2 }
    }
}

// --- networks: judge this one, the VPN up if it isn't trusted -------------------------------

/// bin/veloguard-vpn, quietly: did it say yes?
fn vpn(args: &[&str]) -> bool {
    let helper = crate::executor::vpn_helper();
    sys::capture(sys::command(&[helper.as_str()]).args(args), None, Some(Duration::from_secs(30))).is_ok_and(|d| d.ok())
}

/// The VPN up, past the policy (it allows that by itself) and on record. The
/// executor protects itself: no tunnel without a real endpoint, and one that
/// comes up dead goes down again. That is a clean, audited answer here: this
/// runs unattended from NetworkManager, where failing safe must not mean
/// killing the network.
fn vpn_up(ex: &Executor, profile: &str, note: &str) -> String {
    let rec = |extra: Value| {
        let mut e = json!({"control": "net", "action": "vpn_up", "target": profile, "note": note});
        for (k, v) in extra.as_object().cloned().unwrap_or_default() { e[k] = v; }
        audit::record(e);
    };
    let mut a = Action::new(ActionType::VpnUp, if profile.is_empty() { json!({}) } else { json!({"target": profile}) });
    if let Err(e) = a.validate() { // (the profile is a stored preference)
        rec(json!({"result": "invalid", "error": e}));
        return format!("VPN not applied — {e}");
    }
    let d = policy::evaluate(&policy::default_path(), &a);
    if d.verdict == Verdict::Deny { return format!("VPN blocked by policy: {}", d.reason); }
    // Was a tunnel already carrying the traffic? Then it isn't ours to drop
    // later: only a VPN raised HERE is marked auto-started (trusting the network
    // takes that one down again — veloguard-vpn drop-auto).
    let was_up = ex.apply && vpn(&["active"]);
    let (out, result) = match ex.vpn_up(a.target()) { Ok(o) => (o, "executed"), Err(e) => (format!("VPN not applied — {e}"), "failed") };
    if ex.apply && result == "executed" && !was_up { vpn(&["mark-auto", note]); }
    rec(json!({"result": result, "output": out}));
    out
}

fn net(rest: &[String]) -> i32 {
    let a = args!("net [--ssid NAME] [--bssid MAC] [--security KIND] [--apply] [--yes] [--remember trusted|untrusted]", rest,
                  &["--apply", "--yes"], &["--ssid", "--bssid", "--security", "--remember"], false);
    let some = |k: &str| a.get(k).filter(|v| !v.is_empty());
    let (ssid, bssid, security) = (some("--ssid"), some("--bssid"), some("--security"));
    let label = ssid.or(bssid).unwrap_or("(unknown)");
    let remember = |trust: &str| memory::set_network_trust(ssid, bssid, security, trust);
    if let Some(trust) = a.get("--remember") { // what the person said (veloguard-wifi-trust): kept, nothing else done
        if !["trusted", "untrusted"].contains(&trust) { eprintln!("--remember trusted | untrusted"); return 2; }
        return match remember(trust) {
            Ok(()) => { println!("network '{label}': remembered as {trust}"); 0 }
            Err(e) => failed(e),
        };
    }
    let (verdict, reason) = netclass::classify(ssid, bssid, security);
    println!("network '{label}': {verdict} — {reason}");
    let _ = memory::log_decision("network", label, verdict, &reason);
    let ex = Executor::new(a.on("--apply"));
    let up = |note: String| println!("  {}", vpn_up(&ex, &memory::pref("vpn_profile", "veloguard"), &note));
    match verdict {
        "trusted" => println!("  trusted — no VPN needed."),
        "untrusted" => { println!("  untrusted → auto-protecting (no questions)."); up(format!("auto on {label}")); }
        _ => { // ask the person when there is one; else fail safe
            if std::io::stdin().is_terminal() && !a.on("--yes") {
                print!("  trust '{label}'? [y/N] ");
                let yes = said_yes();
                if let Err(e) = remember(if yes { "trusted" } else { "untrusted" }) { eprintln!("  can't remember that: {e}"); }
                if yes { println!("  remembered as trusted — no VPN."); return 0; }
            } else { println!("  non-interactive → failing safe."); }
            up(format!("unknown net {label}"));
        }
    }
    0
}

// --- the honeypot: decoys, and what to do with who comes ----------------------------------------

/// Never blocked, whatever they did: the gateways, the DNS servers, this
/// machine's own addresses.
fn neighbours_to_keep() -> HashSet<IpAddr> {
    let mut said = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default().lines()
        .filter_map(|l| l.strip_prefix("nameserver")).collect::<Vec<_>>().join(" ");
    let run = |argv: &[&str]| sys::run(argv, Duration::from_secs(5)).1;
    said += &format!(" {}", run(&["resolvectl", "dns"]));
    for fam in ["-4", "-6"] {
        let list = |argv: &[&str]| serde_json::from_str::<Vec<Value>>(&run(argv)).unwrap_or_default();
        for r in list(&["ip", "-j", fam, "route", "show", "default"]) { said += &format!(" {}", text(&r, "gateway")); }
        for i in list(&["ip", "-j", fam, "addr"]).iter().flat_map(|a| a["addr_info"].as_array().cloned().unwrap_or_default()) {
            said += &format!(" {}", text(&i, "local"));
        }
    }
    // (an address may carry a zone or a DNS name: fe80::1%wlan0, 9.9.9.9#dns.quad9.net)
    said.split_whitespace().filter_map(|w| ip::parse(w.split(['%', '#']).next()?).ok()).collect()
}

/// A visitor from the local network — where nearly all of a laptop's probes come
/// from (public Wi-Fi, a compromised device at home) — may be blocked though the
/// policy protects private ranges from everything else; the gateway, DNS and our
/// own addresses never are.
fn lan_blockable(addr: &str, keep: impl Fn() -> HashSet<IpAddr>) -> bool {
    ip::parse(addr).is_ok_and(|a| ip::lan(&a) && !keep().contains(&a))
}

/// Block a caught attacker (--block is the consent).
fn auto_block(ex: &Executor, engine: &Mutex<Engine>, addr: &str, keep: impl Fn() -> HashSet<IpAddr>) -> String {
    let mut a = Action::new(ActionType::BlockIp, json!({"ip": addr}));
    if let Err(e) = a.validate() { return format!("not blocked: {e}"); }
    let mut engine = engine.lock().unwrap_or_else(|e| e.into_inner());
    let d = engine.evaluate(&a); // protected ranges, then the rate limit
    if d.verdict == Verdict::Deny {
        // A LAN visitor may pass the protected ranges and nothing else. The
        // engine says no there before it gets to the rate limit, so overriding
        // any no let one attacker cycling through spoofed neighbours' addresses
        // grow the kernel's blocklist without bound.
        if !d.reason.contains("protected range") || !lan_blockable(addr, keep) { return format!("not blocked: {}", d.reason); }
        if !engine.rate_ok() { return "not blocked: rate limit exceeded".into(); }
    }
    let rec = |k: &str, v: &str| audit::record(json!({"control": "honeypot", "action": "block_ip", "params": a.params,
                                                      "result": if k == "error" { "failed" } else { "executed" }, k: v}));
    match ex.block_ip(a.text("ip")) {
        Err(e) => { rec("error", &e); format!("not blocked: {e}") }
        Ok(out) => { engine.record(&a); rec("output", &out); out }
    }
}

fn run_honeypot(rest: &[String]) -> i32 {
    let a = args!("honeypot [--ports 2222,8080,2323] [--analyze] [--block] [--apply]", rest, &["--analyze", "--block", "--apply"],
                  &["--ports"], false);
    let ports: Result<Vec<u16>, _> = a.get("--ports").unwrap_or("2222,8080,2323").split(',').map(str::trim).filter(|p| !p.is_empty())
        .map(|p| p.parse::<u16>().map_err(|_| p.to_string())).collect();
    let ports = match ports { Ok(p) => p, Err(p) => { eprintln!("not a port: {p}"); return 2; } };
    let (analyze, block) = (a.on("--analyze"), a.on("--block"));
    if let Some(b) = analyze.then(active).flatten() {
        let tier = analyst::tier(&b.provider);
        println!("  AI analysis: {}/{} → '{tier}' tier", b.provider, b.model.as_deref().unwrap_or("-"));
    }
    let ex = Executor::new(a.on("--apply"));
    let on_capture = move |cap: &Value| {
        let (service, from, bytes) = (text(cap, "service"), text(cap, "src_ip"), &cap["bytes"]);
        println!("\n[capture] {service} from {from}:{}  {bytes}B", cap["src_port"]);
        let _ = memory::log_decision("honeypot", from, "captured", &format!("{service} {bytes}B"));
        let report = analyze.then(active).flatten().map(|b| analyst::analyze(cap, b.brain.as_ref(), &b.provider, b.model.as_deref()));
        if let Some(r) = &report { println!("  ── AI diagnosis ({}) ──\n  {}", text(r, "tier"), text(r, "report").replace('\n', "\n  ")); }
        let blocked = block.then(|| auto_block(&ex, &Engine::shared(&policy::default_path()), from, neighbours_to_keep));
        if let Some(b) = &blocked { println!("  {b}"); }
        // An incident the person (and the agent they pick) can look into.
        if let Err(e) = incident::save("honeypot", &format!("{service} attack from {from} ({bytes} B)"),
                                       json!({"capture": cap, "diagnosis": report, "auto_block": blocked}), true) { eprintln!("  {e}"); }
    };
    println!("VeloGuard honeypot starting on ports {}", ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", "));
    honeypot::run(&ports, Some(Arc::new(on_capture)));
    0
}

fn analyze(rest: &[String]) -> i32 {
    let a = args!("analyze CAPTURE  (a .json or .jsonl file from the honeypot)", rest, &[], &[], false);
    let [file] = &a.rest[..] else { eprintln!("usage: veloguard analyze CAPTURE"); return 2 };
    let t = match std::fs::read_to_string(file) { Ok(t) => t, Err(e) => { eprintln!("{file}: {e}"); return 2; } };
    let last = t.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("{}");
    let cap: Value = match serde_json::from_str(&t).or_else(|_| serde_json::from_str(last)) {
        Ok(c) => c,
        Err(e) => { eprintln!("bad capture file: {e}"); return 2; }
    };
    let Some(b) = active() else { return 2 };
    let r = analyst::analyze(&cap, b.brain.as_ref(), &b.provider, b.model.as_deref());
    println!("── AI diagnosis ({} · {}/{}) ──\n{}", text(&r, "tier"), b.provider, b.model.as_deref().unwrap_or("-"), text(&r, "report"));
    0
}

// --- an uncertain program, isolated --------------------------------------------------------------

fn run_safe(rest: &[String]) -> i32 {
    let a = args!("run-safe [--tier light|strong|vm] [--net] [--apply] COMMAND…", rest, &["--apply", "--net"], &["--tier"], true);
    let Some(app) = a.rest.first() else { eprintln!("usage: veloguard run-safe [--tier light|strong|vm] [--net] [--apply] COMMAND…"); return 2 };
    let tier = match a.get("--tier") {
        Some(t) => t.to_string(),
        None => { // the brain judges how hard to sandbox
            let b = active();
            let (risk, why) = vlayer::assess_risk(app, b.as_ref().map(|b| b.brain.as_ref()), b.as_ref().map_or("mock", |b| &b.provider));
            println!("  risk: {risk} — {why}");
            vlayer::tier_for_risk(risk).to_string()
        }
    };
    let (chosen, degraded) = vlayer::resolve(&tier, &vlayer::available());
    println!("  isolation tier: {chosen}{}", if degraded { format!("  (degraded from '{tier}' — not installed)") } else { String::new() });
    let mut action = Action::new(ActionType::SandboxRun, json!({"target": shlex::join(&a.rest), "tier": tier, "net": a.on("--net")}));
    if let Err(e) = action.validate() { eprintln!("{e}"); return 2; }
    let d = policy::evaluate(&policy::default_path(), &action);
    if d.verdict == Verdict::Deny { eprintln!("DENIED: {}", d.reason); return 1; }
    let done = Executor::new(a.on("--apply")).run(&action);
    let mut entry = json!({"control": "run-safe", "target": action.text("target"), "tier": chosen, "net": a.on("--net"), "apply": a.on("--apply"),
                           "result": if done.is_ok() { "executed" } else { "failed" }}); // (what the program printed isn't the log's business)
    if let Err(e) = &done { entry["error"] = sys::head(e, 2000).into(); }
    audit::record(entry);
    match done { Ok(o) => { println!("{o}"); 0 } Err(e) => { eprintln!("FAILED: {e}"); 1 } }
}

fn detonate(rest: &[String]) -> i32 {
    let a = args!("detonate FILE [--seconds N]", rest, &[], &["--seconds"], false);
    let ([file], Ok(secs)) = (&a.rest[..], a.get("--seconds").unwrap_or("30").parse::<u64>()) else {
        eprintln!("usage: veloguard detonate FILE [--seconds N]");
        return 2;
    };
    println!("detonating {file} in a Firecracker micro-VM (no network, {secs} s)…");
    let r = microvm::detonate(file, secs);
    println!("{}", microvm::as_text(&r));
    let ok = r["ok"] == true;
    audit::record(json!({"control": "detonate", "file": file, "result": if ok { "ok" } else { "failed" }, "exit": r["exit"], "error": r["error"]}));
    if ok { 0 } else { 1 }
}

// --- agents ---------------------------------------------------------------------------------------

/// Give the active brain a goal; it drives the guard's tools.
fn run_agent(rest: &[String]) -> i32 {
    let usage = "agent [--autonomy read|guarded|full] [--apply] [--max-steps N] \"GOAL\"";
    let a = args!(usage, rest, &["--apply"], &["--autonomy", "--max-steps"], false);
    let Some(steps) = a.get("--max-steps").unwrap_or("8").parse::<usize>().ok().filter(|n| (1..=50).contains(n)) else {
        eprintln!("--max-steps must be an integer 1-50");
        return 2;
    };
    let autonomy = a.get("--autonomy").filter(|x| crate::dispatch::AUTONOMY.contains(x)).unwrap_or("guarded");
    let goal = a.rest.join(" ").trim().to_string();
    if goal.is_empty() { eprintln!("usage: veloguard {usage}"); return 2; }
    let provider = state::active(None);
    if provider == "mock" { eprintln!("agent needs a reasoning brain — run: veloguard use claude|ollama, or an installed agent"); return 2; }
    let apply = a.on("--apply");
    println!("agent: {provider}/{} · autonomy={autonomy} · {}", state::config_for(&provider).model.as_deref().unwrap_or("-"),
             if apply { "APPLY" } else { "dry-run" });
    let r = agent::run(&goal, &provider, autonomy, apply, steps);
    for s in &r.steps {
        println!("  → {}({}) :: {}", text(s, "tool"), s["args"], s["result"].get("status").and_then(Value::as_str).unwrap_or("ok"));
    }
    println!("\n{}", if r.last.is_empty() { "(no summary)" } else { &r.last });
    audit::record(json!({"control": "agent", "goal": goal, "autonomy": autonomy, "steps": r.steps.len(), "result": "done"}));
    0
}

/// Put something the guard restricts to the person: Approve / Deny.
fn ask_person(rest: &[String]) -> i32 {
    let a = args!("approve --agent NAME [--reason WHY] [--class C] [--cwd DIR] -- WHAT", rest, &[], &["--agent", "--reason", "--class", "--cwd"], false);
    let what = if rest.iter().any(|x| x == "--") { a.rest.join(" ") } else { cmdguard::read_stdin() };
    let agent = a.get("--agent").map(str::to_string).or_else(|| std::env::var("VELOGUARD_AGENT").ok()).filter(|n| !n.is_empty())
        .unwrap_or_else(|| "An AI agent".into());
    let (reason, class) = (a.get("--reason").unwrap_or(""), a.get("--class").unwrap_or(""));
    let (ok, how) = approve::ask(&agent, &what, reason, class, a.get("--cwd").filter(|d| !d.is_empty()), None);
    audit::record(json!({"control": "agent-approval", "agent": agent, "class": class, "reason": reason, "what": sys::head(&what, 2000),
                         "result": if ok { "approved" } else { "denied" }, "how": how}));
    println!("{}", json!({"approved": ok, "how": how}));
    if ok { 0 } else { 1 }
}

// --- what the guard knows ---------------------------------------------------------------------------

fn incidents(rest: &[String]) -> i32 {
    let a = args!("incidents [--latest | --show ID] [--json]", rest, &["--latest", "--json"], &["--show"], false);
    if a.on("--latest") || a.get("--show").is_some() {
        let id = a.get("--show").unwrap_or("latest");
        let Some(i) = incident::get(id) else { eprintln!("{}", if id == "latest" { "no incidents" } else { "no such incident" }); return 1 };
        println!("{}", if a.on("--json") { serde_json::to_string_pretty(&i).unwrap_or_default() } else { incident::as_text(&i, 8000) });
        return 0;
    }
    let rows = incident::latest(20);
    if a.on("--json") { println!("{}", Value::from(rows)); }
    else if rows.is_empty() { println!("no incidents — nothing caught"); }
    else { for r in rows { println!("  {:<34} {}", text(&r, "id"), text(&r, "title")); } }
    0
}

/// `reseal` takes in only the files that are exactly what the deployed release
/// put there (it needs the updater's record).
fn check_integrity(rest: &[String]) -> i32 {
    if rest.first().map(String::as_str) != Some("reseal") { return integrity::main(rest); }
    if sys::euid() != 0 { eprintln!("integrity needs root (the baseline is root-only)"); return 2; }
    let u = updater::Updater::system();
    match u.lock() {
        Ok(_held) => { for l in u.reseal_to_release() { println!("{l}"); } 0 }
        Err(e) => { eprintln!("integrity reseal: {e}"); 1 }
    }
}

fn verify_audit(rest: &[String]) -> i32 {
    if rest.first().map(String::as_str) != Some("verify") { eprintln!("usage: veloguard audit verify [FILE]"); return 2; }
    match audit::verify(&rest.get(1).map_or_else(audit::log_path, PathBuf::from)) {
        Ok(m) => { println!("✓ {m}"); 0 }
        Err(m) => { println!("✗ {m}"); 1 }
    }
}

// --- an intent: the brain proposes, the policy judges, you say yes, the kernel does --------------------

fn confirm(a: &Action, d: &Decision) -> bool {
    eprint!("\n  VeloGuard wants to: {}\n  reason: {}\n  policy: {}\n  approve? [y/N] ", a.describe(),
            if a.rationale.is_empty() { "(none)" } else { &a.rationale }, d.reason);
    said_yes()
}

fn intent(argv: &[String]) -> i32 {
    let a = args!("[--apply] [--yes] [--adapter BRAIN] [--policy FILE] \"INTENT\"   (veloguard help: everything else)", argv,
                  &["--apply", "--yes", "--setup", "--version"], &["--adapter", "--policy"], false);
    if a.on("--version") { println!("VeloGuard {}", crate::version()); return 0; }
    let ex = Executor::new(a.on("--apply"));
    if a.on("--setup") { return match ex.setup() { Ok(t) => { println!("{t}"); 0 } Err(e) => failed(e) }; }
    let said = a.rest.join(" ");
    if said.trim().is_empty() { eprintln!("{USAGE}"); return 2; }
    let provider = state::active(a.get("--adapter"));
    let cfg = state::config_for(&provider);
    let mut act = match ai::get(&provider, &cfg).and_then(|b| b.parse(&said)) {
        Ok(a) => a,
        Err(e) => { eprintln!("AI plane error: {e}"); return 2; }
    };
    let kind = act.kind.name();
    if let Err(e) = act.validate() {
        eprintln!("rejected (malformed): {e}");
        audit::record(json!({"intent": said, "provider": provider, "action": kind, "result": "malformed", "error": e}));
        return 2;
    }
    let path = a.get("--policy").map_or_else(policy::default_path, PathBuf::from);
    let d = policy::evaluate(&path, &act);
    let rec = |result: &str, k: &str, v: &str| {
        let mut e = json!({"intent": said, "provider": provider, "model": cfg.model, "action": kind, "params": act.params, "rationale": act.rationale,
                           "verdict": d.verdict.name(), "reason": d.reason, "apply": ex.apply, "result": result});
        if !k.is_empty() { e[k] = v.into(); }
        audit::record(e);
    };
    if d.verdict == Verdict::Deny {
        eprintln!("DENIED: {} — {}", act.describe(), d.reason);
        rec("denied", "", "");
        return 1;
    }
    if d.verdict == Verdict::NeedsApproval && !a.on("--yes") && !confirm(&act, &d) {
        eprintln!("aborted by user");
        rec("aborted_by_user", "", "");
        return 1;
    }
    match ex.run(&act) {
        Err(e) => { eprintln!("FAILED: {} — {e}", act.describe()); rec("failed", "error", &e); 1 }
        Ok(out) => { policy::record(&path, &act); println!("{out}"); rec("executed", "output", &out); 0 }
    }
}

/// The voice assistant is a program of its own (the speech engines are shared
/// libraries, which this static one can't load): it takes this one's place.
fn voice(rest: &[String]) -> i32 {
    use std::os::unix::process::CommandExt;
    let p = wizard::voice_program();
    if !Path::new(&p).exists() {
        eprintln!("voice: not installed — run: sudo /opt/veloguard/provision/install-voice.sh");
        return 2;
    }
    failed(format!("{p}: {}", sys::command(&[p.as_str()]).args(rest).exec()))
}

pub fn main() -> i32 {
    sys::quiet_when_unread();
    let argv: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    let Some((verb, rest)) = argv.split_first() else { println!("{USAGE}"); return 0 };
    match verb.as_str() {
        "help" | "-h" | "--help" => { println!("{USAGE}"); 0 }
        "setup" => wizard::run(),
        "use" => use_brain(rest),
        "model" => set_model(rest),
        "key" => set_key(rest),
        "host" => set_host(rest),
        "status" => status(),
        "providers" => providers(),
        "agents" => agents(rest),
        "prompt" => prompt(rest),
        "net" => net(rest),
        "honeypot" => run_honeypot(rest),
        "analyze" => analyze(rest),
        "run-safe" => run_safe(rest),
        "detonate" => detonate(rest),
        "watch" => watch::main(rest),
        "incidents" => incidents(rest),
        "integrity" => check_integrity(rest),
        "audit" => verify_audit(rest),
        "update" => update::main(rest),
        "agent" => run_agent(rest),
        "approve" => ask_person(rest),
        "check-command" => {
            let (code, out) = cmdguard::cli(rest, &mut cmdguard::read_stdin);
            print!("{out}");
            code
        }
        "mcp" => { mcp::serve(); 0 }
        "voice" => voice(rest),
        "brain-stdio" => { println!("{}", agent_plugins::brain_stdio(&cmdguard::read_stdin())); 0 } // (agent_plugins::as_session_user)
        "sysdeploy" => sysdeploy::main(rest), // the updater's, out of the release it puts in place
        _ => intent(&argv),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(a: &[&str]) -> Vec<String> { a.iter().map(|s| s.to_string()).collect() }

    #[test]
    fn options_with_values_take_them_as_they_are() {
        let a = Args::parse("", &v(&["--ssid", "--evil", "--yes", "--security=open", "x"]), &["--yes"], &["--ssid", "--security"], false).ok().unwrap();
        assert_eq!((a.get("--ssid"), a.get("--security"), a.on("--yes"), &a.rest), (Some("--evil"), Some("open"), true, &v(&["x"])));
        assert_eq!(Args::parse("", &v(&["--ssid"]), &[], &["--ssid"], false).err(), Some(2));
        assert_eq!(Args::parse("", &v(&["--nope"]), &[], &[], false).err(), Some(2));
        // a command keeps its own options
        let a = Args::parse("", &v(&["--apply", "ls", "--apply", "--x"]), &["--apply"], &[], true).ok().unwrap();
        assert_eq!((a.on("--apply"), a.rest), (true, v(&["ls", "--apply", "--x"])));
    }

    #[test]
    fn a_visitor_from_the_lan_may_be_blocked_never_the_gateway_or_dns() {
        let keep = || HashSet::from(["192.168.1.1", "fd00::1"].map(|a| a.parse::<IpAddr>().unwrap()));
        for (ip, ok) in [("192.168.1.66", true), ("10.0.0.9", true), ("192.168.1.1", false), ("fd00:0::1", false), ("fd00::2", true),
                         ("127.0.0.1", false), ("169.254.1.1", false), ("224.0.0.1", false), ("0.0.0.0", false), ("8.8.8.8", false), ("x", false)] {
            assert_eq!(lan_blockable(ip, keep), ok, "{ip}");
        }
    }

    #[test]
    fn spoofed_neighbours_run_into_the_rate_limit() {
        let mut p = policy::default_policy();
        p["rate_limit"] = json!({"max_actions": 3, "window_seconds": 60});
        let (ex, engine) = (Executor::new(false), Mutex::new(Engine::new(p)));
        let said: Vec<String> = (10..15).map(|n| auto_block(&ex, &engine, &format!("192.168.1.{n}"), HashSet::new)).collect();
        assert!(said[..3].iter().all(|s| s.starts_with("[dry-run] nft")), "{said:?}");
        assert!(said[3..].iter().all(|s| s == "not blocked: rate limit exceeded"), "{said:?}");
        let gateway = || HashSet::from(["192.168.1.1".parse().unwrap()]);
        assert!(auto_block(&ex, &Mutex::new(Engine::new(policy::default_policy())), "192.168.1.1", gateway).contains("protected range"));
    }
}
