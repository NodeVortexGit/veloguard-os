//! veloguard-elevate — run ONE command as root after you approve it on screen.
//! This is what `sudo` becomes inside an AI agent's session (veloguard-agent
//! puts /usr/share/veloguard/agents/bin first on the agent's PATH), and what the
//! guard's MCP tool `sudo_run` uses: agents have no terminal to type a password
//! into, so the request is shown to you — which agent (read from the process
//! tree, not taken on its word), the exact command, the folder, its reason —
//! with Approve / Deny (Deny is the default; no answer in 2 minutes is a Deny).
//! Every request is in the guard's audit log. Its usage is below.
//!
//! The dialog is drawn by the root helper (veloguard-elevate-root) on your real
//! compositor, so the program asking can't answer it for you.
use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

use crate::cmd;

const ROOT_HELPER: &str = "/opt/veloguard/bin/veloguard-elevate-root";

const USAGE: &str = "\
veloguard-elevate — run ONE command as root after you approve it on screen.
This is what `sudo` becomes inside an AI agent's session (veloguard-agent
puts /usr/share/veloguard/agents/bin first on the agent's PATH), and what the
guard's MCP tool `sudo_run` uses: agents have no terminal to type a password
into, so the request is shown to you — which agent (read from the process
tree, not taken on its word), the exact command, the folder, its reason —
with Approve / Deny (Deny is the default; no answer in 2 minutes is a Deny).
Every request is in the guard's audit log.

  veloguard-elevate [--agent NAME] [--reason TEXT] [--timeout SECS] [--] COMMAND [ARGS...]
  veloguard-elevate [--reason TEXT] --grant 90m|2h|1h30m   # from inside an agent: ask once
                                     #   to let THIS agent run root commands unasked
                                     #   for that long (at most 4 h)
  veloguard-elevate --revoke | --grant-status [--json]

";

#[derive(Debug, PartialEq)]
enum Asked {
    /// Run the command from this argument on.
    Run(usize),
    /// Hand this flag (and its value) to the helper.
    Helper(Vec<OsString>),
    Help,
    Wrong,
}

/// The options before the command: the agent's name, what is passed through, and what is asked.
fn parse(argv: &[OsString], agent: &mut OsString) -> (Vec<OsString>, Asked) {
    let mut opts: Vec<OsString> = Vec::new();
    let mut i = 0;
    while i < argv.len() {
        let a = argv[i].as_bytes();
        let next = argv.get(i + 1);
        let value = |at: usize| OsString::from_vec(a[at..].to_vec());
        match a {
            b"--agent" => match next {
                Some(v) => { agent.clone_from(v); i += 1; }
                None => return (opts, Asked::Wrong),
            },
            b"--reason" | b"--timeout" => match next {
                Some(v) => { opts.extend([argv[i].clone(), v.clone()]); i += 1; }
                None => return (opts, Asked::Wrong),
            },
            b"--report" | b"--json" => opts.push(argv[i].clone()),
            b"--grant" => {
                return match next {
                    Some(v) => (opts, Asked::Helper(vec![argv[i].clone(), v.clone()])),
                    None => (opts, Asked::Wrong),
                };
            }
            b"--revoke" | b"--grant-status" => {
                if next.is_some_and(|v| v == "--json") { opts.push("--json".into()); }
                return (opts, Asked::Helper(vec![argv[i].clone()]));
            }
            b"-h" | b"--help" => return (opts, Asked::Help),
            b"--" => return (opts, Asked::Run(i + 1)),
            _ if a.starts_with(b"--agent=") => *agent = value(8),
            _ if a.starts_with(b"--reason=") => opts.extend(["--reason".into(), value(9)]),
            _ if a.starts_with(b"--timeout=") => opts.extend(["--timeout".into(), value(10)]),
            _ if a.starts_with(b"-") => return (opts, Asked::Wrong),
            _ => break,
        }
        i += 1;
    }
    (opts, Asked::Run(i))
}

/// $PWD as a shell has it: the path the person came by, while it still is where we are.
fn folder() -> OsString {
    let same = |p: &PathBuf| match (std::fs::metadata(p), std::fs::metadata(".")) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    };
    let said = std::env::var_os("PWD").map(PathBuf::from).filter(|p| p.is_absolute() && same(p));
    said.or_else(|| std::env::current_dir().ok()).unwrap_or_default().into_os_string()
}

pub fn main(args: &[String]) -> i32 {
    let argv = super::raw(args);
    let mut agent: OsString = cmd::env_or("VELOGUARD_AGENT", "a program").into();
    let (opts, asked) = parse(&argv, &mut agent);
    let helper: Vec<OsString> = vec!["pkexec".into(), ROOT_HELPER.into(), "--agent".into(), agent];
    match asked {
        Asked::Help => { print!("{USAGE}"); 0 }
        Asked::Helper(flag) => cmd::exec(&[helper, opts, flag].concat()),
        Asked::Run(at) if at < argv.len() => {
            let command = argv[at..].to_vec();
            if cmd::is_root() {
                return cmd::exec(&command); // already root: nothing to ask
            }
            cmd::exec(&[helper, vec!["--cwd".into(), folder()], opts, vec!["--".into()], command].concat())
        }
        _ => { eprint!("{USAGE}"); 2 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(words: &[&str]) -> (Vec<OsString>, Asked, OsString) {
        let (argv, mut agent) = (words.iter().map(OsString::from).collect::<Vec<_>>(), OsString::from("a program"));
        let (opts, asked) = parse(&argv, &mut agent);
        (opts, asked, agent)
    }

    #[test]
    fn options_stop_at_the_command() {
        let (opts, asked, agent) = ask(&["--agent=Codex", "--reason=a=b", "--timeout", "60", "id", "--grant"]);
        assert_eq!((opts, asked, agent), (["--reason", "a=b", "--timeout", "60"].map(OsString::from).to_vec(), Asked::Run(4), "Codex".into()));
        assert_eq!(ask(&["--", "-x"]).1, Asked::Run(1));
        assert_eq!(ask(&["-x", "id"]).1, Asked::Wrong);
        assert_eq!(ask(&["--reason"]).1, Asked::Wrong);
        assert_eq!(ask(&["--grant", "2h", "more"]).1, Asked::Helper(vec!["--grant".into(), "2h".into()]));
        assert_eq!(ask(&["--grant-status", "--json"]).0, [OsString::from("--json")]);
    }
}
