//! `veloguard setup` — the setup screen: which brain, your instructions for it,
//! "Hey Guard". A friendly front for use / key / model / prompt / voice.

use crate::ai::{self, Brain};
use crate::cli::{line, paint, status, unknown_claude_model};
use crate::executor::Executor;
use crate::{agent_plugins, audit, memory, owner_prompt, state, sys};
use serde_json::json;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DEFAULT_WAKE: &str = "hey guard";

/// The answer, or the default at a blank line (or no more input).
fn ask(prompt: &str, default: &str) -> String {
    print!("{prompt}{}: ", if default.is_empty() { String::new() } else { paint("2", &format!(" [{default}]")) });
    line().filter(|a| !a.is_empty()).unwrap_or_else(|| default.to_string())
}

fn yes(question: &str, default: &str) -> bool { ["y", "yes"].contains(&ask(question, default).to_lowercase().as_str()) }

/// An answer that isn't shown while it's typed; None when nothing came.
pub(crate) fn secret(prompt: &str) -> Option<String> {
    print!("{prompt}: ");
    // SAFETY: a termios of our own, for our own terminal (tcgetattr fills it in)
    let mut was: libc::termios = unsafe { std::mem::zeroed() };
    let term = std::io::stdin().is_terminal() && unsafe { libc::tcgetattr(0, &mut was) } == 0;
    if term {
        let mut hidden = was;
        hidden.c_lflag &= !libc::ECHO;
        unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &hidden) };
    }
    let said = line();
    if term {
        unsafe { libc::tcsetattr(0, libc::TCSAFLUSH, &was) };
        println!();
    }
    said.filter(|s| !s.is_empty())
}

/// A numbered menu; the number or the name picks.
fn choose(prompt: &str, options: &[(String, String)], default: usize) -> String {
    println!("{prompt}");
    for (i, (_, label)) in options.iter().enumerate() { println!("   {}) {label}", paint("1", &(i + 1).to_string())); }
    loop {
        let a = ask("  >", &default.to_string());
        if let Some((k, _)) = a.parse::<usize>().ok().and_then(|n| options.get(n.checked_sub(1)?)) { return k.clone(); }
        if let Some((k, _)) = options.iter().find(|(k, _)| *k == a.to_lowercase()) { return k.clone(); }
        println!("  please pick a number from the list.");
    }
}

/// A box around `lines`, as wide as they need.
fn boxed(lines: &[&str]) -> String {
    let w = lines.iter().map(|l| l.chars().count()).max().unwrap_or(0) + 4;
    let rows: String = lines.iter().map(|l| format!("│  {l:<n$}│\n", n = w - 2)).collect();
    format!("┌{0}┐\n{rows}└{0}┘", "─".repeat(w))
}

fn run_it(argv: &[&str]) { if let Err(e) = sys::command(argv).status() { println!("  ✗ {}: {e}", argv[0]); } }

/// Did it work? (Said when it didn't.)
fn kept(r: Result<(), String>) -> bool { r.map_err(|e| println!("  ✗ {e}")).is_ok() }

fn chosen(plane: &str) {
    if kept(state::set_active(plane)) {
        audit::record(json!({"control": "setup", "plane": plane, "model": state::model_for(plane), "result": "ok"}));
    }
}

fn test(provider: &str) {
    println!("  testing {provider} …");
    match ai::get(provider, &state::config_for(provider)).and_then(|b: Box<dyn Brain>| b.parse("block 203.0.113.10")) {
        Ok(a) => println!("  {} ok — test intent parsed as: {}", paint("1;32", "✓"), a.kind.name()),
        Err(e) => println!("  {} failed: {e}", paint("1;31", "✗")),
    }
}

fn claude() {
    println!("\n  Claude (Anthropic API) — most capable brain. Only the intent/prompt leaves the box; the key is stored chmod 600 \
              and never logged.");
    if let Some(k) = secret("  API key (blank keeps existing / uses $ANTHROPIC_API_KEY)") { kept(state::set_key("claude", &k)); }
    let old = state::model_for("claude").unwrap_or_default();
    let model = ask("  model", &old);
    match (model != old).then(|| unknown_claude_model(&model)).flatten() {
        Some(no) => println!("  ✗ {no} — keeping '{old}'"),
        None => { kept(state::set_model("claude", &model)); }
    }
    chosen("claude");
    println!("  → Claude plane selected.");
}

fn ollama() {
    println!("\n  Ollama (LOCAL model) — private, free, offline. Needs `ollama serve` running and the model pulled (`ollama pull <model>`).");
    kept(state::set_host("ollama", &ask("  host", &state::host_for("ollama").unwrap_or_default())));
    kept(state::set_model("ollama", &ask("  model", &state::model_for("ollama").unwrap_or_default())));
    chosen("ollama");
    println!("  → Ollama plane selected — nothing leaves this machine.");
}

fn snn() {
    let path = ask("\n  SNN model path (blank = default, set later with 'veloguard model snn PATH')", "");
    if !path.is_empty() { kept(state::set_model("snn", &path)); }
    chosen("snn");
    println!("\n  → SNN plane selected — in-process, nothing leaves this machine.\n    ({})", ai::SNN_PENDING);
}

/// An AI agent as the brain: install it if needed, connect VeloGuard's plugin
/// into it (tools, rules, the check), sign in once, make it active.
fn agent(name: &str) {
    let Some(p) = agent_plugins::get(name) else { return };
    println!("\n  {} ({}) — as the brain it answers in a throwaway sandbox with its tools off; opened (Super+Shift+A) it's its own app \
              with VeloGuard's plugin.", p.label, p.vendor);
    let home = agent_plugins::my_home();
    if !p.installed(&home) {
        if yes(&format!("  {} isn't installed. Install it now? [Y/n]", p.label), "Y") { run_it(&["veloguard-agent", "install", name]); }
        if !p.installed(&home) { println!("  ✗ not installed — later: veloguard-agent install {name}"); return; }
    }
    if sys::which("veloguard-agent-connect").is_some() { run_it(&["veloguard-agent-connect", name]); }
    let how: Vec<&str> = p.signin.split('(').next().unwrap_or("").split_whitespace().collect();
    if let (Some(exe), Some((_, args))) = (p.find_bin(&home), how.split_first()) {
        if yes(&format!("  Sign in to {} now ({})? [Y/n]", p.label, p.signin), "Y") { run_it(&[&[exe.as_str()], args].concat()); }
    }
    chosen(name);
    println!("\n  → {} is the brain. Change it any time: veloguard-agent pick (or guard menu ▸ Switch AI agent…)", p.label);
}

/// Your standing instructions: one prompt, whichever brain.
fn instructions() {
    let now = owner_prompt::get();
    println!("\nYour instructions for the agent (optional): how you'd like it to work —\n  language, tone, what to always or never do. \
              Every brain gets the same prompt,\n  so it stays when you switch agents. Longer ones: veloguard-agent prompt edit.");
    if !now.is_empty() { println!("  now: {}", paint("2", &sys::clip(&now, 240))); }
    let t = ask(if now.is_empty() { "  instructions (blank to skip)" } else { "  instructions (blank keeps them, '-' clears them)" }, "");
    if t.is_empty() { return; }
    if !kept(owner_prompt::put(if t == "-" { "" } else { &t }).map(drop)) { return; }
    println!("  → {}", if t == "-" { "cleared" } else { "saved; every brain gets it" });
    for l in owner_prompt::sync(&[]) { println!("  {l}"); }
}

// --- "Hey Guard" -------------------------------------------------------------------------

pub fn voice_program() -> String { crate::guard_home().join("bin/veloguard-voiced").to_string_lossy().into_owned() }

/// Where install-voice.sh put the models (root-owned, read-only).
pub fn voice_models() -> PathBuf {
    let own = std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{}/.local/share", sys::home()));
    [std::env::var("VELOGUARD_VOICE_MODELS").unwrap_or_default(), "/opt/veloguard/voice-models".into(), format!("{own}/veloguard/voice-models")]
        .into_iter().filter(|d| !d.is_empty()).map(PathBuf::from).find(|d| d.join("lib").is_dir())
        .unwrap_or_else(|| "/opt/veloguard/voice-models".into())
}

pub fn voice_socket() -> PathBuf {
    let run = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", sys::uid()));
    Path::new(&run).join("veloguard/voice.sock")
}

/// Letters and spaces (apostrophes too); whether the spotter can spell it is asked
/// of the voice program.
pub fn phrase_ok(p: &str) -> bool {
    (2..=41).contains(&p.len()) && p.as_bytes()[0].is_ascii_alphabetic() && p.bytes().all(|b| b.is_ascii_alphabetic() || b == b'\'' || b == b' ')
}

pub fn title(phrase: &str) -> String {
    let word = |w: &str| w.char_indices().nth(1).map_or(w.to_uppercase(), |(i, _)| w[..i].to_uppercase() + &w[i..]);
    phrase.split_whitespace().map(word).collect::<Vec<_>>().join(" ")
}

/// What the voice program says of a phrase, and why. Fine also when there's no
/// telling (before the engines are installed, or no answer).
#[derive(Debug, PartialEq)]
enum Spot { Fine, Never(String), Hardly(String) }

fn spot(program: &str, phrase: &str, installed: bool) -> Spot {
    if !phrase_ok(phrase) { return Spot::Never(format!("wake phrase '{phrase}': letters and spaces only")); }
    // (it says the phrase to itself and listens: slow on a small board)
    let said = installed.then(|| sys::capture(&mut sys::command(&[program, "check-phrase", phrase]), None, Some(Duration::from_secs(60))).ok()).flatten();
    match said {
        Some(d) if d.code == 1 => Spot::Never(d.complaint().trim().to_string()),
        Some(d) if d.code == 3 => Spot::Hardly(d.complaint().trim().to_string()),
        _ => Spot::Fine,
    }
}

fn voice() {
    let old = memory::pref("wake_word", DEFAULT_WAKE);
    let mut phrase = ask("\nVoice: your wake phrase (blank to skip voice)", &old).to_lowercase();
    if phrase.is_empty() { return; }
    let installed = voice_models().join("lib").is_dir() && Path::new(&voice_program()).exists();
    if installed { println!("  listening to the phrase …"); }
    let keep = match spot(&voice_program(), &phrase, installed) {
        Spot::Fine => false,
        Spot::Never(why) => { println!("  ✗ {why}"); true }
        Spot::Hardly(why) => { println!("  ✗ {why}"); !yes("  Use it anyway? [y/N]", "N") }
    };
    if keep {
        println!("  keeping '{old}'");
        phrase = old.clone();
    }
    kept(memory::set_pref("wake_word", &phrase));
    if phrase != old { // a listener that's running reads the phrase as it starts
        let _ = sys::run(&["systemctl", "--user", "try-restart", "veloguard-voice.service"], Duration::from_secs(30));
    }
    if !installed || sys::which("veloguard-voice").is_none() {
        println!("  wake phrase: '{phrase}'. The voice engines aren't installed yet:\n    sudo /opt/veloguard/provision/install-voice.sh   \
                  then: veloguard-voice on");
        return;
    }
    if !yes(&format!("  Turn on “{}” now (it listens on this computer only)? [Y/n]", title(&phrase)), "Y") {
        println!("  later: veloguard-voice on  (or the quick panel's Hey Guard)");
        return;
    }
    run_it(&["veloguard-voice", "on"]);
    if !yes("  Set up Voice ID now, so only your voice wakes it? [Y/n]", "Y") { println!("  later: veloguard-voice setup"); return; }
    for _ in 0..40 { // the listener loads its models first
        if voice_socket().exists() { return run_it(&["veloguard-voice", "enroll"]); }
        std::thread::sleep(Duration::from_millis(500));
    }
    println!("  the listener didn't start — later: veloguard-voice setup");
}

pub fn run() -> i32 {
    println!("\n{}", paint("1;36", &boxed(&["VeloGuardOS  ·  setup", "AI-first. Local-only brain. Nothing leaves."])));
    if !std::io::stdin().is_terminal() { println!("(non-interactive input — reading answers from stdin)"); }

    let own = |k: &str, l: &str| (k.to_string(), l.to_string());
    let mut planes = vec![own("ollama", "Ollama       — a LOCAL model, private & free (needs `ollama serve`)"),
                          own("claude", "Claude API   — Anthropic API, most capable (needs an API key)")];
    planes.extend(agent_plugins::load_all().into_iter().map(|p| {
        let tag = if p.installed(&agent_plugins::my_home()) { "installed" } else { "not installed yet — installs now" };
        (p.name, format!("{:<12} — AI agent ({}), via its plugin · {tag}", p.label, p.vendor))
    }));
    planes.push(own("snn", "SNN          — VeloGuard's built-in local neural brain (lands soon)"));
    planes.push(own("mock", "Mock         — offline keyword mode; deterministic, works today"));
    match choose("\nChoose your AI plane (the brain the guard thinks with):", &planes, planes.len()).as_str() {
        "claude" => claude(),
        "ollama" => ollama(),
        "snn" => snn(),
        "mock" => { chosen("mock"); println!("\n  → offline mock mode. Run 'veloguard setup' again any time."); }
        name => agent(name),
    }
    let active = state::active(None);
    if active != "snn" && yes("\nTest the brain now? [Y/n]", "Y") { test(&active); }

    instructions();
    voice();

    if yes("\nInitialize the VeloGuard firewall table now? [y/N]", "N") {
        let root = sys::euid() == 0;
        if !root { println!("  (not root — showing what it WOULD do; re-run with sudo to apply)"); }
        match Executor::new(root).setup() { Ok(t) => t.lines().for_each(|l| println!("  {l}")), Err(e) => println!("  ✗ {e}") }
    }
    println!("\n{}", paint("1;32", "── setup complete ──"));
    status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_fits_its_lines() {
        let b = boxed(&["VeloGuardOS  ·  setup", "short"]);
        let w: Vec<usize> = b.lines().map(|l| l.chars().count()).collect();
        assert!(w.len() == 4 && w.iter().all(|n| *n == w[0]), "{b}");
    }

    #[test]
    fn wake_phrases_are_letters_and_spaces() {
        for ok in ["hey guard", "it's me", "Akira"] { assert!(phrase_ok(ok), "{ok}"); }
        for no in ["", "x", "hey 9000", " hey", "héy guard", &"a".repeat(42)] { assert!(!phrase_ok(no), "{no}"); }
        assert_eq!(title("hey guard"), "Hey Guard");
    }

    #[test]
    fn the_voice_program_says_whether_a_phrase_can_be_heard() {
        let d = sys::TempDir::new("vg-spot-").unwrap();
        let program = d.join("voiced").to_string_lossy().into_owned();
        sys::write_file(&d.join("voiced"), b"#!/bin/sh\ncase \"$2\" in never) echo no >&2; exit 1;; hardly) echo maybe >&2; exit 3;; broken) exit 2;; esac\n", 0o755).unwrap();
        assert_eq!(spot(&program, "never", true), Spot::Never("no".into()));
        assert_eq!(spot(&program, "hardly", true), Spot::Hardly("maybe".into()));
        for p in ["fine", "broken"] { assert_eq!(spot(&program, p, true), Spot::Fine, "{p}"); }
        assert_eq!(spot(&program, "never", false), Spot::Fine);
        assert!(matches!(spot(&program, "hey 9000", false), Spot::Never(_)));
    }
}
