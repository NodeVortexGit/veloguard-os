//! veloguard-install-agents — the AI coding agents VeloGuard can use as its
//! brain: Claude Code, Codex, Kimi Code, Hermes Agent, OpenClaw. Run by the
//! installer for the new account; also the way to add one later:
//!   sudo install-agents.sh [--user NAME] [AGENT...]     (agents_help.txt says all of it)
//! Each comes from the vendor's own channel; third-party installers and npm run
//! as THE USER, never as root; only the distro packages are installed as root.
//! Best-effort and resumable: every agent is queued first and struck off once
//! installed, so one failing never costs the others —
//! veloguard-agents-pending.service installs the rest on the first online boot.
use std::env::consts::ARCH;
use std::os::unix::fs::PermissionsExt;

use super::{Step, boot_unit, exists_user, first_person, need_root, packaged, pipe, say, strike, warn};
use crate::{cmd, files};

const ALL: [&str; 5] = ["claude-code", "codex", "kimi", "hermes", "openclaw"];
const DEFAULT: [&str; 3] = ["claude-code", "codex", "kimi"]; // what the installer's AI agents page ticks
const PENDING: &str = "/var/lib/veloguard/agents-pending";
const UNIT: &str = "/etc/systemd/system/veloguard-agents-pending.service";
const WANTS: &str = "/etc/systemd/system/multi-user.target.wants/veloguard-agents-pending.service";
const HELP: &str = include_str!("agents_help.txt");

/// A step never gets longer than this.
const TIMEOUT: [&str; 6] = ["timeout", "-s", "INT", "-k", "30", "900"];

#[derive(Default)]
struct Asked { user: String, prompt: String, pending: bool, queue_only: bool, want: Vec<String> }

fn parse(args: &[String]) -> Result<Option<Asked>, i32> {
    let mut a = Asked::default();
    let mut rest = args.iter();
    let value = |rest: &mut std::slice::Iter<String>| rest.next().cloned().unwrap_or_default();
    while let Some(arg) = rest.next() {
        match arg.as_str() {
            "--user" => a.user = value(&mut rest),
            "--prompt-b64" => a.prompt = value(&mut rest),
            "--pending" => a.pending = true,
            "--queue-only" => a.queue_only = true,
            "-h" | "--help" => {
                print!("{HELP}");
                return Ok(None);
            }
            o if o.starts_with('-') => {
                warn(&format!("unknown option {o}"));
                return Err(2);
            }
            o if o.starts_with("${") => {} // a Calamares value that wasn't filled in
            o => a.want.push(o.into()),
        }
    }
    Ok(Some(a))
}

/// The installer's base64 (only [A-Za-z0-9+/=]: no text of yours reaches a
/// shell), at most 16000 bytes of it; None when it isn't base64.
fn decode(b64: &str) -> Option<Vec<u8>> {
    const DIGITS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let data = b64.trim_end_matches('=');
    let padding = b64.len() - data.len();
    if data.is_empty() || padding > 2 || (padding > 0 && b64.len() % 4 != 0) || data.len() % 4 == 1 { return None; }
    let (mut out, mut bits, mut held) = (Vec::new(), 0u32, 0);
    for c in data.bytes() {
        bits = bits << 6 | DIGITS.iter().position(|d| *d == c)? as u32;
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out.truncate(16000);
    Some(out)
}

/// Your standing instructions (the installer's AI agents page): one prompt for
/// whichever brain. Written as the user, 0600 from the first byte: root never
/// follows a link somebody put into the home.
fn save_prompt(text: &[u8], user: &User) {
    let dir = format!("{}/.config/veloguard", user.account.home);
    let file = format!("{dir}/system-prompt.md");
    let to = |argv: &[&str], input: &[u8]| cmd::feed(&[&["runuser", "-u", &user.name, "--"], argv].concat(), input).0 == 0;
    let ready = to(&["mkdir", "-p", &dir], b"") && to(&["chmod", "700", &dir], b"") && to(&["install", "-m", "600", "/dev/null", &file], b"");
    if ready && to(&["tee", &file], text) {
        say(&format!("your standing instructions for the agent are saved ({} bytes)", text.len()));
    } else {
        warn(&format!("{file}: not saved"));
    }
}

/// As the user, with a clean, predictable environment (the chroot has no session).
struct User { name: String, account: files::Account }

impl User {
    fn command(&self, argv: &[&str]) -> Vec<String> {
        let (name, home) = (&self.name, &self.account.home);
        let env = [format!("HOME={home}"), format!("USER={name}"), format!("LOGNAME={name}"), "SHELL=/bin/bash".into(),
                   format!("PATH={home}/.local/bin:/usr/local/bin:/usr/bin"), format!("LANG={}", cmd::env_or("LANG", "C.UTF-8")), "TERM=dumb".into()];
        ["runuser", "-u", name, "--", "env", "-i"].into_iter().map(String::from).chain(env)
            .chain(TIMEOUT.iter().chain(argv).map(|s| s.to_string())).collect()
    }

    /// With nothing to read from.
    fn run(&self, argv: &[&str]) -> bool {
        let full = self.command(argv);
        std::process::Command::new(&full[0]).args(&full[1..]).stdin(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
    }

    /// `curl … | bash …`, both as the user: the vendor's own way.
    fn run_script(&self, url: &str, bash: &[&str]) -> bool {
        let (curl, bash) = (self.command(&["curl", "-fsSL", url]), self.command(bash));
        fn strs(v: &[String]) -> Vec<&str> { v.iter().map(String::as_str).collect() }
        pipe(&strs(&curl), &strs(&bash)).1 == 0
    }

    fn npm(&self, package: &str) -> bool {
        let prefix = format!("{}/.local", self.account.home);
        packages(&["nodejs", "npm"]) && self.run(&["npm", "install", "-g", "--prefix", &prefix, "--no-fund", "--no-audit", package])
    }

    fn installed(&self, agent: &str) -> bool {
        let runs = |p: &str| {
            std::fs::metadata(format!("{}/{p}", self.account.home)).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
        };
        match agent {
            "claude-code" => runs(".local/bin/claude"),
            "codex" => runs(".local/bin/codex") || cmd::have("codex"),
            "kimi" => runs(".local/bin/kimi"),
            "hermes" => runs(".local/bin/hermes") || runs(".hermes/hermes-agent/venv/bin/hermes"),
            _ => runs(".local/bin/openclaw") || cmd::have("openclaw"),
        }
    }

    fn install(&self, agent: &str) -> bool {
        let local = format!("{}/.local", self.account.home);
        self.run(&["mkdir", "-p", &format!("{local}/bin")]);
        match agent {
            "claude-code" => self.run_script("https://claude.ai/install.sh", &["bash"]),
            "codex" if packaged("openai-codex", ARCH) => packages(&["openai-codex"]),
            "codex" => self.npm("@openai/codex"), // OpenAI's own, with an ARM build
            "kimi" => self.npm("@moonshot-ai/kimi-code"),
            "hermes" => packages(&["git"]) && self.run_script("https://hermes-agent.nousresearch.com/install.sh",
                                                             &["bash", "-s", "--", "--non-interactive", "--skip-browser", "--skip-computer-use"]),
            // the user's own prefix: npm's install scripts run as the user, and updates need no root
            _ => self.npm("openclaw@latest"),
        }
    }
}

/// The distro's own packages, as root.
fn packages(names: &[&str]) -> bool {
    cmd::pacman(|| cmd::run(&[&TIMEOUT[..], &["pacman", "-S", "--noconfirm", "--needed"], names].concat())) == 0
}

/// The queue: who it is for, then an agent a line.
fn queued(text: &str) -> (String, Vec<String>) {
    let user = text.lines().find_map(|l| l.strip_prefix("user=")).unwrap_or("").to_string();
    (user, text.lines().filter(|l| !l.is_empty() && !l.starts_with("user=")).map(String::from).collect())
}

pub fn main(args: &[String]) -> Step {
    need_root("run as root (sudo, or: veloguard-agent install <agent>)")?;
    let Some(mut a) = parse(args)? else { return Ok(()) };
    let none = a.want.iter().any(|w| w == "none");
    if none {
        a.want.clear();
    } else if a.want.iter().any(|w| w == "all") {
        a.want = ALL.map(String::from).to_vec();
    }
    if a.pending {
        if std::fs::metadata(PENDING).map_or(0, |m| m.len()) == 0 {
            let _ = std::fs::remove_file(PENDING);
            return Ok(());
        }
        (a.user, a.want) = queued(&files::read(PENDING));
    }
    if a.user.is_empty() { a.user = cmd::env_or("SUDO_USER", ""); }
    if a.user.is_empty() { a.user = first_person(); }
    let account = files::account(&a.user).filter(|_| exists_user(&a.user));
    let Some(account) = account else {
        warn(&format!("no such user '{}' — pass --user NAME", a.user));
        return Err(1);
    };
    if a.user == "root" {
        warn("agents are per-user — pass --user NAME (not root)");
        return Err(1);
    }
    if a.want.is_empty() && !none { a.want = DEFAULT.map(String::from).to_vec(); }
    if let Some(unknown) = a.want.iter().find(|w| !ALL.contains(&w.as_str())) {
        warn(&format!("unknown agent '{unknown}' (have: {})", ALL.join(" ")));
        return Err(2);
    }
    let user = User { name: a.user, account };
    // "none" (or a value Calamares didn't fill in) means there are none
    if a.prompt != "none" && let Some(text) = decode(&a.prompt).filter(|t| !t.is_empty()) {
        save_prompt(&text, &user);
    }
    if none {
        println!("no AI agents picked — nothing to install");
        return Ok(());
    }
    install_all(&user, &a.want, a.queue_only)
}

fn install_all(user: &User, want: &[String], queue_only: bool) -> Step {
    // queue everything first, strike off as each lands
    let queue = format!("user={}\n{}\n", user.name, want.join("\n"));
    if let Err(e) = std::fs::create_dir_all("/var/lib/veloguard").and_then(|()| std::fs::write(PENDING, queue)) {
        warn(&format!("{PENDING}: {e}"));
    }
    let _ = boot_unit("veloguard-agents-pending.service", include_str!("agents_pending.service"));
    if queue_only {
        // the fast installer: nothing downloaded now, everything on the first online boot
        say(&format!("AI agents queued for the first online boot: {}", want.join(" ")));
        return Ok(());
    }

    let mut failed = Vec::new();
    for agent in want.iter().map(String::as_str) {
        if user.installed(agent) {
            say(&format!("{agent}: already installed"));
        } else {
            say(&format!("installing {agent} for {}…", user.name));
            if !user.install(agent) || !user.installed(agent) {
                warn(&format!("{agent}: not installed yet"));
                failed.push(agent);
                continue;
            }
            say(&format!("{agent}: installed"));
        }
        strike(PENDING, agent);
    }

    // VeloGuard's plugin into every agent that's there (best-effort)
    let connect = "/usr/local/bin/veloguard-agent-connect";
    if std::fs::metadata(connect).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) && !user.run(&[connect]) {
        warn("some agents didn't take the VeloGuard plugin — later: veloguard-agent connect");
    }

    if failed.is_empty() {
        for f in [PENDING, UNIT, WANTS] { let _ = std::fs::remove_file(f); }
        say(&format!("AI agents ready: {} — pick one as the brain: veloguard-agent set <agent>", want.join(" ")));
        return Ok(());
    }
    let failed = failed.join(" ");
    warn(&format!("still to install: {failed} — retried on the next online boot (or: veloguard-agent install {failed})"));
    Err(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prompt_is_base64_and_cut_short() {
        let d = |s| decode(s).map(|b| String::from_utf8_lossy(&b).into_owned());
        assert_eq!(["YWI=", "YWI", "YWJj", "YQ=="].map(|s| d(s).unwrap()), ["ab", "ab", "abc", "a"]);
        for bad in ["", "A", "YQ=", "====", "YQ===", "a b", "${gs[x]}", "Y=Q="] { assert_eq!(decode(bad), None, "{bad}"); }
        assert_eq!(decode(&"YWFh".repeat(6000)).unwrap().len(), 16000);
    }

    #[test]
    fn the_queue_says_who_and_what() {
        assert_eq!(queued("user=eve\ncodex\n\nkimi\n"), ("eve".into(), vec!["codex".into(), "kimi".into()]));
    }
}
