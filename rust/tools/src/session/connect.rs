//! veloguard-agent-connect — install VeloGuard's plugin into your AI agents, so
//! each one has the guard's MCP tools, its rules, and a guard check before its
//! shell and file-edit tools — wherever you open it from, not only through
//! veloguard-agent. Run as you (not root); safe to run again (it refreshes).
//!
//!   veloguard-agent-connect [AGENT...]     # default: every installed agent
//!   veloguard-agent connect codex          # same, through the launcher
//!   veloguard-agent-connect --refresh      # after an update: the agents connected
//!                                          # here, when what's shipped has changed
//!
//! Each agent keeps its own copy of the plugin, so an update (a new skill, new
//! tools) reaches it only when it's connected again: --refresh does that at the
//! start of your session (veloguard-agent-refresh.service) and right after
//! `veloguard update`. It remembers which agents were connected and what was
//! shipped then; on a machine connected before it kept that list, it finds them
//! by the plugin they already have.
//!
//!   claude-code  /plugin: the "veloguard" plugin from the OS's own marketplace
//!                (/usr/share/veloguard/agents/claude-plugin, read in place).
//!   codex        the portable Agent Plugin via a local marketplace + plugin add.
//!                The check comes from the OS's managed policy
//!                (/etc/codex/requirements.toml) when it's there.
//!   hermes       the portable Agent Plugin (MCP tools + skill) and a native
//!                Hermes plugin with the check (pre_tool_call), both enabled.
//!   openclaw     the portable Agent Plugin (MCP tools + skill) and a native one
//!                with the check (before_tool_call: blocks, or asks you).
//!   kimi         Kimi Code installs plugins from its own UI only, so the same
//!                parts go into its config: mcp.json, the skill, a PreToolUse hook.
//!
//! Then your standing instructions (veloguard-agent prompt) go into each agent's
//! own instructions file, so every agent you open follows the same prompt.
use std::fs::{DirBuilder, OpenOptions};
use std::io::{IsTerminal, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use sha2::{Digest, Sha256};

use super::json::{self, Json};
use crate::{cmd, files, util};

const AGENTS: [&str; 5] = ["claude-code", "codex", "hermes", "openclaw", "kimi"];
/// Root's own: no agent can edit its check.
const HOOK: &str = "/opt/veloguard/bin/veloguard-hook";

fn say(line: &str) { cmd::say("veloguard", line); }
fn warn(line: &str) { cmd::warn("veloguard", line); }

fn report(path: &Path, result: std::io::Result<()>) {
    if let Err(e) = result { eprintln!("veloguard-agent-connect: {}: {e}", path.display()); }
}

struct Connect {
    share: PathBuf,
    state: PathBuf,
    /// A self-contained copy of the portable plugin, symlinks resolved.
    stage: PathBuf,
    /// "AGENT DIGEST": connected here, with what was shipped then.
    connected: PathBuf,
    /// Each agent is connected in a process of its own, given this long: an agent's
    /// CLI that never answers (a login prompt, the network) costs that much, and the
    /// other agents are connected all the same. Its checks have the same bound.
    per_agent: String,
}

/// `cp -rL`: links followed, the source's modes under the umask.
fn copy_tree(src: &Path, dest: &Path, depth: usize) {
    let copy = |src: &Path, dest: &Path| -> std::io::Result<()> {
        let meta = std::fs::metadata(src)?;
        let mode = meta.permissions().mode() & 0o777;
        if meta.is_dir() {
            if !dest.is_dir() { DirBuilder::new().mode(mode | 0o700).create(dest)?; }
            for entry in std::fs::read_dir(src)? {
                let name = entry?.file_name();
                if depth < 32 { copy_tree(&src.join(&name), &dest.join(&name), depth + 1); }
            }
            return Ok(());
        }
        let mut from = std::fs::File::open(src)?;
        let mut to = OpenOptions::new().write(true).create(true).truncate(true).mode(mode).open(dest)?;
        std::io::copy(&mut from, &mut to).map(drop)
    };
    report(dest, copy(src, dest));
}

fn remove_all(path: &Path) {
    let gone = match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => return,
    };
    report(path, gone);
}

/// `LIST 2>/dev/null | grep WHAT` under pipefail: 0 when it's there and the list succeeded.
fn listed(argv: &[&str], there: impl Fn(&str) -> bool) -> i32 {
    let (rc, out) = cmd::get(argv);
    if there(&out) { rc } else { 1 }
}

fn has_veloguard(list: &str) -> bool { list.to_lowercase().contains("veloguard") }

/// The home of an agent's settings: its own variable, else a folder in ours.
fn config_home(var: &str, folder: &str) -> PathBuf { cmd::env(var).map_or_else(|| util::home().join(folder), PathBuf::from) }

fn is_empty(file: &Path) -> bool { !std::fs::metadata(file).is_ok_and(|m| m.len() > 0) }

/// `jq FILTER file`, written back. A file that isn't what the filter expects is left as it was.
fn rewrite_json(file: &Path, change: impl Fn(&mut Json) -> Option<()>) -> Option<()> {
    if is_empty(file) { report(file, std::fs::write(file, "{}\n")); }
    let text = std::fs::read(file).ok().and_then(|b| String::from_utf8(b).ok());
    let mut all = text.and_then(|t| json::parse(&t)).filter(|all| all.iter().all(|v| matches!(v, Json::Obj(_) | Json::Null)));
    // nothing but blank space counts as empty
    if all.as_ref().is_some_and(Vec::is_empty) { all = Some(vec![Json::Obj(Vec::new())]); }
    let done = all.and_then(|mut all| {
        for v in &mut all { change(v)?; }
        Some(all.iter().map(Json::pretty).collect::<Vec<_>>().join("\n") + "\n")
    });
    let Some(new) = done else {
        eprintln!("veloguard-agent-connect: {}: not the JSON expected, left as it was", file.display());
        return None;
    };
    report(file, std::fs::write(file, new));
    Some(())
}

/// VeloGuard's check among Codex's hooks, or (under the managed policy) none of ours there.
fn codex_hooks(doc: &mut Json, managed: bool) -> Option<()> {
    let before = doc.entry("hooks")?.entry("PreToolUse")?;
    let mut hooks = match std::mem::replace(before, Json::Null) {
        Json::Arr(all) => all,
        Json::Obj(all) => all.into_iter().map(|(_, v)| v).collect(),
        _ => Vec::new(),
    };
    hooks.retain(|h| !h.tostring().contains("veloguard"));
    if !managed {
        let hook = Json::obj([("type", Json::text("command")), ("command", Json::text(HOOK)), ("timeout", Json::Num("100".into())),
                              ("statusMessage", Json::text("VeloGuard is checking this"))]);
        hooks.push(Json::obj([("matcher", Json::text("Bash|apply_patch|Edit|Write")), ("hooks", Json::Arr(vec![hook]))]));
    }
    *before = Json::Arr(hooks);
    Some(())
}

fn kimi_server(doc: &mut Json) -> Option<()> {
    let env = Json::obj([("VELOGUARD_AGENT_AUTONOMY", Json::text("guarded"))]);
    *doc.entry("mcpServers")?.entry("veloguard")? = Json::obj([("command", Json::text("veloguard-mcp")), ("env", env)]);
    Some(())
}

fn contains(line: &[u8], word: &str) -> bool { line.windows(word.len()).any(|w| w == word.as_bytes()) }

fn ours(line: &[u8]) -> bool { contains(line, "guard_hook.py") || contains(line, "veloguard-hook") }

/// `command = "…our hook…"` brought up to date; anything after the string stays.
fn new_command(line: &[u8], command: &str) -> Vec<u8> {
    if let Some(rest) = line.strip_prefix(b"command = \"")
        && let Some(end) = rest.iter().position(|c| *c == b'"')
        && ours(&rest[..end])
    {
        return [command.as_bytes(), &rest[end + 1..]].concat();
    }
    line.to_vec()
}

fn new_timeout(line: &[u8]) -> Vec<u8> {
    if let Some(rest) = line.strip_prefix(b"timeout = ") {
        let digits = rest.iter().take_while(|c| c.is_ascii_digit()).count();
        if digits > 0 { return [&b"timeout = 100"[..], &rest[digits..]].concat(); }
    }
    line.to_vec()
}

/// The hook's block updated in place: its command, and the timeout on the line after it.
fn update_hook(config: &[u8], command: &str) -> Vec<u8> {
    let (body, end) = match config.strip_suffix(b"\n") { Some(body) => (body, &b"\n"[..]), None => (config, &b""[..]) };
    let mut lines = body.split(|c| *c == b'\n');
    let mut out = Vec::new();
    while let Some(line) = lines.next() {
        let line = new_command(line, command);
        let hook = line.starts_with(b"command = ") && contains(&line, "veloguard-hook");
        out.push(line);
        if hook && let Some(next) = lines.next() { out.push(new_timeout(next)); }
    }
    [&out.join(&b'\n'), end].concat()
}

/// Kimi's config.toml. Found by the hook's own name, not the comment: `kimi login`
/// rewrites this file and drops comments.
fn kimi_hook(config: &Path) -> std::io::Result<()> {
    let command = format!("command = \"{HOOK} 'Kimi Code'\"");
    match std::fs::read(config) {
        Ok(text) if ours(&text) => {
            let new = files::Temp::file(config.parent().unwrap_or(Path::new(".")), ".config.toml.")?;
            std::fs::write(new.path(), update_hook(&text, &command))?;
            std::fs::set_permissions(new.path(), std::fs::metadata(config)?.permissions())?;
            new.keep(config)
        }
        _ => {
            let block = format!("\n# veloguard-guard-hook — VeloGuard checks shell and file edits first (veloguard-agent-connect)\n[[hooks]]\n\
                                 event = \"PreToolUse\"\n{command}\ntimeout = 100\n");
            OpenOptions::new().append(true).create(true).open(config)?.write_all(block.as_bytes())
        }
    }
}

/// `sha256sum`'s line, odd names escaped as it does.
fn sum_line(hash: &str, name: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::new();
    for c in name {
        match c {
            b'\\' => escaped.extend(b"\\\\"),
            b'\n' => escaped.extend(b"\\n"),
            b'\r' => escaped.extend(b"\\r"),
            c => escaped.push(*c),
        }
    }
    let mark: &[u8] = if escaped.len() == name.len() { b"" } else { b"\\" };
    [mark, hash.as_bytes(), b"  ", &escaped, b"\n"].concat()
}

fn hex(bytes: &[u8]) -> String { Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect() }

/// The files under a folder, links followed, as `find -L . -type f ! -name '*.pyc'`.
fn shipped_files(dir: &Path, under: &[u8], found: &mut Vec<(Vec<u8>, PathBuf)>, depth: usize) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let (path, name) = (entry.path(), [under, b"/", entry.file_name().as_bytes()].concat());
        match std::fs::metadata(&path) {
            Ok(m) if m.is_dir() && depth < 32 => shipped_files(&path, &name, found, depth + 1),
            Ok(m) if m.is_file() && !name.ends_with(b".pyc") => found.push((name, path)),
            _ => {}
        }
    }
}

impl Connect {
    fn new() -> Connect {
        let share = PathBuf::from(cmd::env_or("VELOGUARD_AGENTS_SHARE", "/usr/share/veloguard/agents"));
        let state = cmd::env("XDG_DATA_HOME").map_or_else(|| util::home().join(".local/share"), PathBuf::from).join("veloguard");
        Connect { stage: state.join("agent-plugin"), connected: state.join("agents-connected"), share, state,
                  per_agent: cmd::env_or("VELOGUARD_CONNECT_TIMEOUT", "60") }
    }

    /// Agents copy the plugin in; links would dangle.
    fn stage(&self) {
        remove_all(&self.stage);
        report(&self.state, std::fs::create_dir_all(&self.state));
        copy_tree(&self.share.join("agent-plugin"), &self.stage, 0);
    }

    /// A digest of everything shipped for the agents.
    fn shipped(&self) -> String {
        let mut found = Vec::new();
        shipped_files(&self.share, b".", &mut found, 0);
        found.sort();
        let lines: Vec<u8> = found.iter().filter_map(|(name, path)| Some(sum_line(&hex(&std::fs::read(path).ok()?), name))).flatten().collect();
        hex(&lines)
    }

    fn claude(&self) -> i32 {
        if !cmd::have("claude") { return 2; }
        let market = self.share.join("claude-plugin");
        if !cmd::ok(&["claude".as_ref(), "plugin".as_ref(), "marketplace".as_ref(), "add".as_ref(), market.as_os_str()]) {
            cmd::ok(&["claude", "plugin", "marketplace", "update", "veloguard"]);
        }
        cmd::ok(&["claude", "plugin", "install", "veloguard@veloguard", "--scope", "user"]);
        listed(&["claude", "plugin", "list"], |l| l.contains("veloguard@veloguard"))
    }

    /// The plugin brings the MCP tools and skill; Codex CLI runs plugin hooks only
    /// in its desktop app, so the check goes into ~/.codex/hooks.json too (Codex
    /// asks you once to trust it: /hooks).
    fn codex(&self) -> i32 {
        if !cmd::have("codex") { return 2; }
        if !cmd::ok(&["codex".as_ref(), "plugin".as_ref(), "marketplace".as_ref(), "add".as_ref(), self.stage.as_os_str()]) {
            cmd::ok(&["codex", "plugin", "marketplace", "upgrade", "veloguard"]);
        }
        cmd::ok(&["codex", "plugin", "add", "veloguard@veloguard"]);
        // The OS's managed policy carries the check: trusted by policy, can't be
        // switched off from inside Codex. Only without it does the check go into
        // the user's own hooks.json.
        let managed = files::read("/etc/codex/requirements.toml").contains("veloguard");
        let hooks = config_home("CODEX_HOME", ".codex").join("hooks.json");
        if let Some(dir) = hooks.parent() { report(dir, std::fs::create_dir_all(dir)); }
        if rewrite_json(&hooks, |doc| codex_hooks(doc, managed)).is_none() { return 1; }
        listed(&["codex", "plugin", "list"], has_veloguard)
    }

    /// Local plugins are folders in ~/.hermes/plugins (install takes catalog/git
    /// sources only). Two: the portable one (MCP tools + skill) and a native one
    /// for the check — Hermes runs no hooks from portable plugins.
    fn hermes(&self) -> i32 {
        if !cmd::have("hermes") { return 2; }
        let plugins = config_home("HERMES_HOME", ".hermes").join("plugins");
        report(&plugins, std::fs::create_dir_all(&plugins));
        remove_all(&plugins.join("veloguard"));
        remove_all(&plugins.join("veloguard-guard"));
        copy_tree(&self.stage.join("veloguard"), &plugins.join("veloguard"), 0);
        copy_tree(&self.share.join("hermes-plugin/veloguard-guard"), &plugins.join("veloguard-guard"), 0);
        for plugin in ["veloguard", "veloguard-guard"] {
            if !cmd::ok(&["hermes", "plugins", "enable", plugin]) { return 1; }
        }
        if listed(&["hermes", "mcp", "list"], |l| l.contains("veloguard")) != 0 {
            let mut add = super::command(&["hermes", "mcp", "add", "veloguard", "--command", "veloguard-mcp"]);
            super::pipe_in(add.stdout(Stdio::null()).stderr(Stdio::null()), b"Y\n");
        }
        listed(&["hermes", "plugins", "list"], |l| l.lines().any(|l| l.contains("veloguard-guard") && l.contains("enabled")))
    }

    /// --accept-capabilities: consent to what VeloGuard's own plugins declare (an
    /// MCP server; a before_tool_call hook), the step OpenClaw otherwise stops at.
    /// Two: the portable one (MCP tools + skill — OpenClaw runs no bundle hooks)
    /// and a native one with the check (blocks, or asks you).
    fn openclaw(&self) -> i32 {
        if !cmd::have("openclaw") { return 2; }
        for plugin in [self.stage.join("veloguard"), self.share.join("openclaw-plugin/veloguard-guard")] {
            let install: [&std::ffi::OsStr; 6] = ["openclaw".as_ref(), "plugins".as_ref(), "install".as_ref(), plugin.as_os_str(),
                                                  "--force".as_ref(), "--accept-capabilities".as_ref()];
            cmd::ok(&install);
        }
        listed(&["openclaw", "plugins", "list"], |l| l.to_lowercase().contains("veloguard-guard"))
    }

    fn kimi(&self) -> i32 {
        if !cmd::have("kimi") { return 2; }
        let home = config_home("KIMI_CODE_HOME", ".kimi-code");
        let skills = home.join("skills");
        report(&skills, std::fs::create_dir_all(&skills));
        remove_all(&skills.join("veloguard-guard"));
        copy_tree(&self.stage.join("veloguard/skills/veloguard-guard"), &skills.join("veloguard-guard"), 0);
        if rewrite_json(&home.join("mcp.json"), kimi_server).is_none() { return 1; }
        let config = home.join("config.toml");
        match kimi_hook(&config) {
            Ok(()) => 0,
            Err(e) => { report(&config, Err(e)); 1 }
        }
    }

    fn one(&self, agent: &str) -> i32 {
        match agent {
            "claude-code" => self.claude(),
            "codex" => self.codex(),
            "hermes" => self.hermes(),
            "openclaw" => self.openclaw(),
            "kimi" => self.kimi(),
            _ => 1,
        }
    }

    /// Connected before there was a list: its plugin is there.
    fn connected_before(&self, agent: &str) -> bool {
        let bounded = |cli: &str, there: fn(&str) -> bool| {
            cmd::have(cli) && {
                let mut c = super::command(&["timeout", "-k", "5", &self.per_agent, cli, "plugin", "list"]);
                if cli == "openclaw" { c = super::command(&["timeout", "-k", "5", &self.per_agent, cli, "plugins", "list"]); }
                c.stdin(Stdio::null()).stderr(Stdio::null()).output().is_ok_and(|o| o.status.success() && there(&String::from_utf8_lossy(&o.stdout)))
            }
        };
        match agent {
            "hermes" => config_home("HERMES_HOME", ".hermes").join("plugins/veloguard").is_dir(),
            "kimi" => config_home("KIMI_CODE_HOME", ".kimi-code").join("skills/veloguard-guard").is_dir(),
            "claude-code" => bounded("claude", |l| l.contains("veloguard@veloguard")),
            "codex" => bounded("codex", has_veloguard),
            "openclaw" => bounded("openclaw", has_veloguard),
            _ => false,
        }
    }

    /// The agents --refresh owes a new copy: those connected with something older.
    fn stale(&self, now: &str) -> Vec<String> {
        if self.connected.is_file() {
            let list = files::read(&self.connected);
            let lines = list.split_inclusive('\n').filter_map(|l| l.strip_suffix('\n'));
            let entries = lines.map(|l| l.trim_matches([' ', '\t'])).map(|l| l.split_once([' ', '\t']).unwrap_or((l, "")));
            return entries.filter(|(a, d)| !a.is_empty() && d.trim_start_matches([' ', '\t']) != now).map(|(a, _)| a.to_string()).collect();
        }
        let found: Vec<String> = AGENTS.iter().filter(|a| self.connected_before(a)).map(|a| a.to_string()).collect();
        // looked once: from now on, the list — each found one owed its refresh
        // ("-") until it gets it, so one that fails now is tried again next time
        let list: String = found.iter().map(|a| format!("{a} -\n")).collect();
        report(&self.connected, std::fs::create_dir_all(&self.state).and_then(|()| std::fs::write(&self.connected, list)));
        found
    }

    /// Remembered with what they now have, for the next update (one that failed
    /// keeps its old line: the next session tries again).
    fn remember(&self, ok: &[&str], now: &str) {
        let old = files::read(&self.connected);
        let mut lines: Vec<String> = old.lines().filter(|l| !ok.iter().any(|a| l.strip_prefix(a).is_some_and(|r| r.starts_with(' '))))
            .map(String::from).chain(ok.iter().map(|a| format!("{a} {now}"))).collect();
        lines.sort();
        let new = self.state.join("agents-connected.new");
        let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
        report(&self.connected, std::fs::create_dir_all(&self.state).and_then(|()| std::fs::write(&new, text))
            .and_then(|()| std::fs::rename(&new, &self.connected)));
    }

    fn run(&self, args: &[String]) -> i32 {
        let now = self.shipped();
        let mut want = args.to_vec();
        if args.first().is_some_and(|a| a == "--refresh") {
            want = self.stale(&now);
            if want.is_empty() { return 0; } // nothing new shipped (or nothing connected)
        }
        if want.is_empty() { want = AGENTS.map(String::from).to_vec(); }
        self.stage();
        let (mut rc, mut ok) = (0, Vec::new());
        // ourselves, even if an update has just replaced the file
        let me = format!("/proc/{}/exe", std::process::id());
        for a in want.iter().map(String::as_str) {
            if !AGENTS.contains(&a) {
                warn(&format!("unknown agent '{a}'"));
                rc = 1;
                continue;
            }
            if std::io::stdout().is_terminal() { say(&format!("{a}: connecting…")); }
            let mut one = super::command(&["timeout", "-k", "5", &self.per_agent, &me, "veloguard-agent-connect", "--one", a]);
            match super::status(one.stdin(Stdio::null())) {
                0 => { say(&format!("{a}: VeloGuard plugin connected")); ok.push(a); }
                2 => say(&format!("{a}: not installed — skipped")),
                124 | 137 => {
                    warn(&format!("{a}: no answer from its CLI in {} s — skipped (later: veloguard-agent connect {a})", self.per_agent));
                    rc = 1;
                }
                _ => { warn(&format!("{a}: couldn't connect the VeloGuard plugin (try: veloguard-agent connect {a})")); rc = 1; }
            }
        }
        if cmd::have("veloguard") {
            let sync: Vec<&str> = ["veloguard", "prompt", "sync"].into_iter().chain(want.iter().map(String::as_str)).collect();
            cmd::out(&sync).lines().filter(|l| !l.contains("already has it")).for_each(|l| println!("{l}"));
        }
        if !ok.is_empty() { self.remember(&ok, &now); }
        rc
    }
}

pub fn main(args: &[String]) -> i32 {
    if cmd::is_root() {
        warn("run as your own user, not root");
        return 1;
    }
    let path = format!("{}/.local/bin:{}", util::home().display(), cmd::env_or("PATH", ""));
    // SAFETY: one thread
    unsafe { std::env::set_var("PATH", path) };
    let connect = Connect::new();
    // (internal) one agent, in its own process: the caller bounds it
    if args.first().is_some_and(|a| a == "--one") {
        return connect.one(args.get(1).map_or("", String::as_str));
    }
    connect.run(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CMD: &str = "command = \"/opt/veloguard/bin/veloguard-hook 'Kimi Code'\"";

    #[test]
    fn an_old_hook_block_is_updated_in_place() {
        let old = "a = 1\ncommand = \"python3 /x/guard_hook.py 'Kimi'\" # mine\ntimeout = 10 # s\ncommand = \"other\"\ntimeout = 5";
        let new = format!("a = 1\n{CMD} # mine\ntimeout = 100 # s\ncommand = \"other\"\ntimeout = 5");
        assert_eq!(update_hook(old.as_bytes(), CMD), new.as_bytes());
        assert_eq!(update_hook(format!("{new}\n").as_bytes(), CMD), format!("{new}\n").as_bytes());
    }

    #[test]
    fn our_hook_is_there_once() {
        let mut doc = json::parse(r#"{"x":1,"hooks":{"PreToolUse":[{"c":"veloguard-hook"},{"c":"mine"}]}}"#).unwrap().remove(0);
        codex_hooks(&mut doc, true).unwrap();
        assert_eq!(doc.tostring(), r#"{"x":1,"hooks":{"PreToolUse":[{"c":"mine"}]}}"#);
        codex_hooks(&mut doc, false).unwrap();
        codex_hooks(&mut doc, false).unwrap();
        assert_eq!(doc.tostring().matches("VeloGuard is checking").count(), 1);
        assert_eq!(codex_hooks(&mut Json::Arr(Vec::new()), true), None);
    }

    #[test]
    fn sums_look_like_sha256sums() {
        assert_eq!(sum_line("ab", b"./x y"), b"ab  ./x y\n");
        assert_eq!(sum_line("ab", b"./a\\b"), b"\\ab  ./a\\\\b\n");
    }
}
