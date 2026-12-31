//! veloguard-agent — VeloGuard's AI agent, Omarchy-style: pick a default brain
//! once, and it stands in everywhere the guard reasons (intents, attack
//! analysis, voice) and opens with Super+Shift+A. Its usage is below.
//! (--in-window: what runs in the terminal it opens.)
use std::ffi::{OsStr, OsString};
use std::io::{IsTerminal, Read, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::process::Stdio;

use serde_json::Value;

use crate::{cmd, files, util};

const SELF: &str = "/usr/local/bin/veloguard-agent";
const BUILTIN: [&str; 2] = ["claude", "ollama"];
const INSTALL_AS: &str = "VeloGuard agent installer";

const USAGE: &str = "
veloguard-agent — VeloGuard's AI agent, Omarchy-style: pick a default brain
once, and it stands in everywhere the guard reasons (intents, attack
analysis, voice) and opens with Super+Shift+A.

Brains:
  claude       Anthropic API, in the guard (needs a key: veloguard key claude <KEY>)
  ollama       a LOCAL model via Ollama (private, free)
  claude-code  codex  kimi  hermes  openclaw
               coding agents, via their agent plugins
               (/usr/share/veloguard/agents/plugins). As the brain each one
               answers one-shot with tools off where its CLI allows, always in a
               throwaway sandbox; opened, it's the agent's own app with the
               guard's MCP tools attached — and `sudo` asks you to Approve/Deny.

  veloguard-agent                       # open your default agent
  veloguard-agent \"block 203.0.113.10 and raise the VPN\"   # one goal, through the guard
  veloguard-agent set <brain>           # choose + persist the default brain
  veloguard-agent pick                  # choose it from a menu
  veloguard-agent list                  # every brain: installed? signed in?
  veloguard-agent test [brain]          # one tiny question to the brain
  veloguard-agent install <agent>...    # install an agent now (Approve to proceed)
  veloguard-agent ask [--to AGENT] [--clipboard|--errors|--incident [ID]] [TEXT]
                                        # hand an error (or an incident) to the agent
                                        #   you pick — Super+Shift+E, or \"Ask an AI
                                        #   agent\" on a VeloGuard notification
  veloguard-agent connect [agent]...    # (re)install VeloGuard's plugin into agents
  veloguard-agent prompt [edit|set TEXT|clear|show]
                                        # your standing instructions: the same prompt
                                        #   for every brain — switch agents, keep it
  veloguard-agent mcp                   # the MCP config for any other agent
  veloguard-agent setup                 # the guard's AI-plane wizard";

const MCP: &str = "{ \"mcpServers\": { \"veloguard\": { \"command\": \"veloguard-mcp\",
    \"env\": { \"VELOGUARD_AGENT_AUTONOMY\": \"guarded\" } } } }
";

/// Where something stopped: the exit code.
type Done = Result<(), i32>;

fn status(rc: i32) -> Done { if rc == 0 { Ok(()) } else { Err(rc) } }

fn fail(code: i32, said: &str) -> Done {
    eprintln!("{said}");
    Err(code)
}

fn note(text: &str) {
    if !cmd::have("notify-send") || cmd::run(&["notify-send", "VeloGuard agent", text]) != 0 {
        eprintln!("{text}");
    }
}

/// A desktop session (any of them): menus go through veloguard-dmenu, which
/// picks wofi, rofi or zenity for this desktop.
fn graphical() -> bool { cmd::graphical() && cmd::have("veloguard-dmenu") }

/// A menu over these rows: its exit code and what was picked.
fn dmenu(width: &str, height: &str, prompt: &str, rows: &[String]) -> (i32, String) {
    let list: String = rows.iter().map(|r| format!("{r}\n")).collect();
    cmd::feed(&["veloguard-dmenu", "--width", width, "--height", height, "-p", prompt], list.as_bytes())
}

/// The first word of a picked row.
fn first_word(choice: &str) -> &str { choice.split(' ').next().unwrap_or("") }

/// The agent plugins as the guard lists them: name label installed(1/0) signed-in(1/0) bin signin.
struct Plugins(String);

impl Plugins {
    fn read() -> Plugins { Plugins(cmd::out(&["veloguard", "agents", "tsv"])) }

    fn rows(&self) -> impl Iterator<Item = Vec<&str>> { self.0.lines().map(|l| l.split('\t').collect()) }

    fn names(&self) -> Vec<&str> { self.rows().map(|r| r[0]).collect() }

    fn has(&self, name: &str) -> bool { self.names().contains(&name) }

    /// Column `f` (from 0) of the plugin's row.
    fn field(&self, name: &str, f: usize) -> String {
        self.rows().filter(|r| r[0] == name).map(|r| r.get(f).copied().unwrap_or("")).collect::<Vec<_>>().join("\n")
    }
}

fn valid_brain(name: &str) -> bool { BUILTIN.contains(&name) || Plugins::read().has(name) }

fn default_file() -> PathBuf { cmd::env("VELOGUARD_AGENT_FILE").map_or_else(|| util::home().join(".config/veloguard/agent"), PathBuf::from) }

fn get_default() -> String { files::read(default_file()).split('\n').next().unwrap_or("").to_string() }

fn set_default(brain: &str) -> Done {
    let file = default_file();
    let parent = file.parent().filter(|p| !p.as_os_str().is_empty()).map(PathBuf::from).unwrap_or_else(|| ".".into());
    if let Err(e) = std::fs::create_dir_all(parent).and_then(|()| std::fs::write(&file, format!("{brain}\n"))) {
        return fail(1, &format!("veloguard-agent: {}: {e}", file.display()));
    }
    cmd::ok(&["veloguard", "use", brain]); // the guard's active brain too
    Ok(())
}

fn autonomy() -> String { cmd::env_or("VELOGUARD_AGENT_AUTONOMY", "guarded") }

fn print_mcp() {
    println!("Attach any MCP-capable coding agent to the guard so it drives the machine");
    println!("THROUGH the guard. Add this to the agent's MCP config (e.g. ./.mcp.json):");
    println!();
    let template = std::fs::read(cmd::env_or("VELOGUARD_MCP_TEMPLATE", "/usr/share/veloguard/agents/veloguard-mcp.json"));
    let _ = std::io::stdout().write_all(&template.unwrap_or_else(|_| MCP.into()));
}

/// A terminal running `argv` in our place; None when there is no desktop to open one on.
fn in_terminal(argv: &[OsString]) -> Option<i32> {
    let terminal = ["alacritty", "foot", "kitty", "xterm"].into_iter().find_map(util::which)?;
    if !cmd::graphical() {
        return None;
    }
    // a fixed app-id, so window rules/themes can single out the agent window
    let how: &[&str] = match terminal.file_name().and_then(OsStr::to_str) {
        Some("alacritty" | "kitty") => &["--class", "org.veloguard.agent", "-e"],
        Some("foot") => &["--app-id", "org.veloguard.agent"],
        _ => &["-e"],
    };
    let mut all = vec![terminal.into_os_string()];
    all.extend(how.iter().map(OsString::from));
    all.extend_from_slice(argv);
    Some(cmd::exec(&all))
}

/// Open the agent's own app from the home folder, with its `sudo` asking you.
fn open(label: &str, argv: &[OsString]) -> Done {
    let home = util::home();
    let before = std::env::current_dir().unwrap_or_default();
    if let Err(e) = std::env::set_current_dir(&home) {
        return fail(1, &format!("veloguard-agent: {}: {e}", home.display()));
    }
    // SAFETY: one thread
    unsafe {
        std::env::set_var("OLDPWD", std::env::var_os("PWD").unwrap_or_else(|| before.into()));
        std::env::set_var("PWD", &home);
    }
    let shim = cmd::env_or("VELOGUARD_AGENT_SHIM", "/usr/share/veloguard/agents/bin");
    let mut run: Vec<OsString> = vec!["env".into()];
    run.push(format!("PATH={shim}:{}/.local/bin:{}", home.display(), cmd::env_or("PATH", "")).into());
    run.push(format!("VELOGUARD_AGENT={label}").into());
    run.push(format!("VELOGUARD_AGENT_AUTONOMY={}", autonomy()).into());
    run.extend_from_slice(argv);
    status(in_terminal(&run).unwrap_or_else(|| cmd::exec(&run)))
}

/// Run one of our own windows' jobs: in a terminal, or here without a desktop.
fn window(job: &[OsString]) -> Done {
    let argv = [&[OsString::from(SELF), "--in-window".into()], job].concat();
    match in_terminal(&argv) {
        Some(rc) => status(rc),
        None => in_window(job),
    }
}

fn elevated_install(installer: &OsStr, agents: &[OsString]) -> Vec<OsString> {
    let user = cmd::out(&["id", "-un"]);
    let head: [&OsStr; 7] = ["veloguard-elevate".as_ref(), "--agent".as_ref(), INSTALL_AS.as_ref(), "--".as_ref(), installer, "--user".as_ref(),
                             user.as_ref()];
    head.iter().map(OsString::from).chain(agents.iter().cloned()).collect()
}

fn in_window(job: &[OsString]) -> Done {
    match job.first().and_then(|j| j.to_str()) {
        Some("install") if job.len() > 1 => {
            cmd::run(&elevated_install(&job[1], &job[2..]));
            println!();
            status(i32::from(files::ask("Press Enter to close…").is_none()))
        }
        // claude / ollama: the guard's own agent console (veloguard agent is one-shot per goal)
        Some("console") if job.len() > 2 => {
            let (brain, autonomy) = (job[1].to_string_lossy(), job[2].to_string_lossy());
            println!("🛡 VeloGuard agent ({brain}, autonomy={autonomy}) — type a goal, blank line to quit.");
            while let Some(goal) = files::ask("guard-agent> ") {
                let goal = goal.trim_matches([' ', '\t']);
                if goal.is_empty() { break; }
                cmd::run(&["veloguard", "agent", "--autonomy", &autonomy, goal]);
                println!();
            }
            Ok(())
        }
        _ => Err(2),
    }
}

fn install(agents: &[OsString]) -> Done {
    let plugins = Plugins::read();
    if agents.is_empty() {
        let have: String = plugins.names().iter().map(|n| format!("{n} ")).collect();
        return fail(2, &format!("usage: veloguard-agent install <agent>... (have: {have})"));
    }
    if let Some(a) = agents.iter().find(|a| !a.to_str().is_some_and(|a| plugins.has(a))) {
        return fail(2, &format!("no agent plugin '{}'", a.to_string_lossy()));
    }
    let installer = OsString::from(format!("{}/provision/install-agents.sh", cmd::env_or("VELOGUARD_HOME", "/opt/veloguard")));
    if std::io::stdout().is_terminal() {
        return status(cmd::exec(&elevated_install(&installer, agents)));
    }
    window(&[&["install".into(), installer], agents].concat())
}

/// The last 6000 bytes of the journal's errors and the failed units.
fn recent_errors() -> Vec<u8> {
    let output = |argv: &[&str]| super::command(argv).stderr(Stdio::null()).output().map(|o| o.stdout).unwrap_or_default();
    let mut all = b"## journalctl -b -p err (last 40)\n".to_vec();
    all.extend(output(&["journalctl", "-b", "-p", "err", "-n", "40", "--no-pager", "-o", "short"]));
    all.extend(b"\n## failed units\n");
    all.extend(output(&["systemctl", "--failed", "--no-legend"]));
    all.extend(output(&["systemctl", "--user", "--failed", "--no-legend"]));
    let mut tail = all.split_off(all.len().saturating_sub(6000));
    tail.retain(|c| *c != 0);
    while tail.ends_with(b"\n") { tail.pop(); }
    tail
}

/// An installed agent: the default first; a menu on a desktop.
fn pick_agent() -> Option<String> {
    let default = get_default();
    let plugins = Plugins::read();
    let mut rows: Vec<(bool, &str, &str)> = plugins.rows().filter(|r| r.get(2) == Some(&"1")).map(|r| (r[0] != default, r[0], r[1])).collect();
    rows.sort();
    let Some(first) = rows.first() else {
        note("No AI agent is installed — veloguard-agent install codex");
        return None;
    };
    if !graphical() || rows.len() == 1 {
        return Some(first.1.to_string());
    }
    let shown: Vec<String> = rows.iter().map(|r| format!("{:<12} {}", r.1, r.2)).collect();
    let (rc, choice) = dmenu("420", "300", "Send it to which agent?", &shown);
    (rc == 0).then(|| first_word(&choice).to_string())
}

#[derive(Default, Debug, PartialEq)]
struct Ask { to: String, source: &'static str, incident: String, text: String }

fn parse_ask(args: &[String]) -> Option<Ask> {
    let mut ask = Ask::default();
    let mut i = 0;
    while i < args.len() {
        let next = args.get(i + 1);
        match args[i].as_str() {
            "--to" => { ask.to = next?.clone(); i += 1; }
            "--clipboard" => ask.source = "clipboard",
            "--errors" => ask.source = "errors",
            "--incident" => {
                let id = next.filter(|n| !n.starts_with("--"));
                ask.source = "incident";
                ask.incident = id.filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| "latest".into());
                i += usize::from(id.is_some());
            }
            "--text" => { ask.text = next?.clone(); i += 1; }
            "--" => { ask.text = args[i + 1..].join(" "); break; }
            _ => { ask.text = args[i..].join(" "); break; }
        }
        i += 1;
    }
    Some(ask)
}

fn ask_about() -> Option<(&'static str, String)> {
    let rows = ["Text I copied (clipboard)", "Recent system errors", "Latest security incident"].map(String::from);
    let (_, picked) = dmenu("420", "220", "Ask an AI agent about…", &rows);
    if picked.starts_with("Text I copied") { Some(("clipboard", String::new())) }
    else if picked.starts_with("Recent system") { Some(("errors", String::new())) }
    else if picked.starts_with("Latest security") { Some(("incident", "latest".into())) }
    else { None }
}

fn hand_over(args: &[String]) -> Done {
    let mut ask = parse_ask(args).ok_or(1)?;
    let mut text = ask.text.clone().into_bytes();
    if text.is_empty() && ask.source.is_empty() && !std::io::stdin().is_terminal() {
        let _ = std::io::stdin().read_to_end(&mut text);
        while text.ends_with(b"\n") { text.pop(); }
    }
    if text.is_empty() && ask.source.is_empty() && graphical() {
        let Some((source, incident)) = ask_about() else { return Ok(()) };
        (ask.source, ask.incident) = (source, incident);
    }
    let wayland = cmd::env("WAYLAND_DISPLAY").is_some();
    match ask.source {
        "clipboard" => {
            let get: &[&str] = if wayland { &["wl-paste", "-n"] } else { &["xclip", "-o", "-selection", "clipboard"] };
            text = cmd::out(get).into_bytes();
        }
        "errors" => text = recent_errors(),
        "incident" => {
            text = cmd::out(&["veloguard", "incidents", "--show", &ask.incident]).into_bytes();
            if text.is_empty() {
                note("No incident to investigate — the guard hasn't caught anything");
                return Err(1);
            }
        }
        _ => {}
    }
    let kind = if ask.source == "incident" { "incident" } else { "error" };
    let mut to = ask.to;
    if to == "default" {
        to = Some(get_default()).filter(|d| Plugins::read().has(d)).unwrap_or_default();
    }
    if to.is_empty() {
        let Some(picked) = pick_agent() else { return Ok(()) };
        to = picked;
    }
    let plugins = Plugins::read();
    if !plugins.has(&to) {
        return fail(2, &format!("no agent '{to}' (have: {})", plugins.names().iter().map(|n| format!("{n} ")).collect::<String>()));
    }
    let (rc, answer) = cmd::feed(&["veloguard", "agents", "handoff", &to, kind], &text);
    if rc != 0 {
        note(&format!("Couldn't open {to}"));
        return Err(1);
    }
    let Some(handoff) = serde_json::from_str::<Value>(&answer).ok().filter(Value::is_object) else {
        return fail(5, "veloguard-agent: the guard's hand-over isn't readable");
    };
    let word = |v: &Value| v.as_str().map_or_else(|| v.to_string(), String::from);
    let label = word(&handoff["label"]);
    let clip = match &handoff["clipboard"] { Value::Null | Value::Bool(false) => String::new(), v => word(v).trim_end_matches('\n').to_string() };
    let argv: Vec<OsString> = handoff["argv"].as_array().into_iter().flatten().map_while(Value::as_str).map(OsString::from).collect();
    if !clip.is_empty() {
        let put: &[&str] = if wayland { &["wl-copy"] } else { &["xclip", "-selection", "clipboard"] };
        if super::pipe_in(super::command(put).stderr(Stdio::null()), clip.as_bytes()) == 0 {
            note(&format!("{label} opens next — paste the request with Ctrl+Shift+V"));
        }
    }
    open(&label, &argv)
}

/// Choose the default brain from a menu; its name.
fn pick() -> Result<String, i32> {
    let plugins = Plugins::read();
    let mut rows = vec![("claude".to_string(), "Claude API (in the guard)".to_string()), ("ollama".into(), "Ollama — local model".into())];
    rows.extend(plugins.rows().map(|r| {
        let col = |i: usize| r.get(i).copied().unwrap_or("");
        (col(0).to_string(), format!("{}{}", col(1), if col(2) == "1" { "" } else { " — not installed" }))
    }));
    let shown: Vec<String> = rows.iter().map(|(name, label)| format!("{name:<12} {label}")).collect();
    let (rc, choice) = dmenu("460", "340", "VeloGuard agent brain", &shown);
    let name = first_word(&choice).to_string();
    if rc != 0 || !valid_brain(&name) {
        return Err(1);
    }
    set_default(&name)?;
    note(&format!("Default agent → {name}"));
    let plugins = Plugins::read();
    if plugins.has(&name) && plugins.field(&name, 2) != "1" {
        // its own terminal, detached: pick's caller keeps going
        note(&format!("{} isn't installed yet — installing it (Approve to proceed)", plugins.field(&name, 1)));
        cmd::detached(&[SELF, "install", &name]);
    }
    Ok(name)
}

/// No command word: the default agent, or everything said as one goal for the guard.
fn default_or_goal(args: &[OsString]) -> Done {
    let mut brain = get_default();
    if brain.is_empty() {
        if !graphical() {
            return fail(1, "no default agent brain — run: veloguard-agent set <brain>  (veloguard-agent list)");
        }
        let Ok(picked) = pick() else { return Ok(()) };
        brain = picked;
    }
    // the brain's name ends up in commands below — only accept real values, whatever the file contains
    if !valid_brain(&brain) {
        return fail(2, &format!("unknown agent brain '{brain}' — run: veloguard-agent set <brain>"));
    }
    cmd::ok(&["veloguard", "use", &brain]);
    let goal = OsString::from_vec(args.iter().map(|a| a.as_bytes()).collect::<Vec<_>>().join(&b' '));
    if !goal.is_empty() {
        let autonomy = autonomy();
        let run: [&OsStr; 5] = ["veloguard".as_ref(), "agent".as_ref(), "--autonomy".as_ref(), autonomy.as_ref(), &goal];
        return status(cmd::exec(&run)); // through the guard, any brain
    }
    let plugins = Plugins::read();
    if !plugins.has(&brain) {
        return window(&["console".into(), brain.into(), autonomy().into()]);
    }
    // the agent's own app, attached to the guard: its MCP tools drive the machine
    // through policy/consent/audit
    let launch = super::command(&["veloguard", "agents", "launch", &brain]).stderr(Stdio::inherit()).output();
    let launch = launch.map(|o| o.stdout).unwrap_or_default();
    let mut argv: Vec<OsString> = launch.split(|c| *c == 0).map(|a| OsStr::from_bytes(a).to_os_string()).collect();
    if argv.last().is_some_and(|a| a.is_empty()) { argv.pop(); }
    if argv.is_empty() {
        note(&format!("{} isn't installed — veloguard-agent install {brain}", plugins.field(&brain, 1)));
        return Err(1);
    }
    open(&plugins.field(&brain, 1), &argv)
}

fn run(args: &[String], raw: &[OsString]) -> Done {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    let rest = raw.get(1..).unwrap_or_default();
    match arg(0) {
        "set" => {
            let brain = arg(1);
            if !valid_brain(brain) {
                let plugins = Plugins::read();
                let all: Vec<&str> = BUILTIN.into_iter().chain(plugins.names()).collect();
                return fail(2, &format!("usage: veloguard-agent set <{}>", all.join("|")));
            }
            set_default(brain)?;
            println!("default agent brain → {brain}");
            cmd::ok(&["veloguard", "prompt", "sync"]); // same prompt, different brain
            let plugins = Plugins::read();
            if plugins.has(brain) && plugins.field(brain, 2) != "1" {
                println!("  not installed yet: veloguard-agent install {brain}");
            }
            Ok(())
        }
        "pick" => pick().map(drop),
        "list" => {
            status(cmd::run(&["veloguard", "agents", "list"]))?;
            println!("\n  built in: claude (API key)  ollama (local)");
            Ok(())
        }
        "test" => {
            let brain = if arg(1).is_empty() { get_default() } else { arg(1).to_string() };
            let plugins = Plugins::read();
            if plugins.has(&brain) {
                return status(cmd::exec(&["veloguard", "agents", "test", &brain]));
            }
            fail(2, &format!("test is for agent plugins (have: {})", plugins.names().iter().map(|n| format!("{n} ")).collect::<String>()))
        }
        "install" => install(rest),
        "ask" => hand_over(&args[1..]),
        "connect" => status(cmd::exec(&[&[OsString::from("veloguard-agent-connect")], rest].concat())),
        "prompt" => {
            let said: &[OsString] = if rest.is_empty() || (rest.len() == 1 && rest[0].is_empty()) { &[] } else { rest };
            let said = if said.is_empty() { vec!["show".into()] } else { said.to_vec() };
            status(cmd::exec(&[vec!["veloguard".into(), "prompt".into()], said].concat()))
        }
        "mcp" => { print_mcp(); Ok(()) }
        "setup" => status(cmd::exec(&["veloguard", "setup"])),
        "-h" | "--help" => { println!("{USAGE}"); Ok(()) }
        "--in-window" => in_window(rest),
        _ => default_or_goal(raw),
    }
}

pub fn main(args: &[String]) -> i32 { run(args, &super::raw(args)).err().unwrap_or(0) }

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(words: &[&str]) -> Option<Ask> { parse_ask(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>()) }

    #[test]
    fn what_is_asked() {
        let a = ask(&["--to", "codex", "--incident", "--clipboard", "--incident", "7", "why", "--to"]).unwrap();
        assert_eq!(a, Ask { to: "codex".into(), source: "incident", incident: "7".into(), text: "why --to".into() });
        assert_eq!(ask(&["--incident", ""]).unwrap().incident, "latest");
        assert_eq!(ask(&["--", "--errors"]).unwrap().text, "--errors");
        assert_eq!(ask(&["--text"]), None);
    }

    #[test]
    fn plugins_are_rows_of_columns() {
        let p = Plugins("codex\tCodex\t1\t0\nkimi\tKimi\t0".into());
        assert_eq!((p.names(), p.field("kimi", 2), p.field("codex", 9)), (vec!["codex", "kimi"], "0".into(), "".into()));
    }
}
