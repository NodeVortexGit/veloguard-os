//! sudo, for AI agents on VeloGuardOS (the link /usr/share/veloguard/agents/bin/sudo;
//! its help is below). veloguard-agent puts that folder first on an agent's PATH,
//! so `sudo …` there asks you to Approve or Deny (veloguard-elevate).
use std::ffi::OsString;
use std::io::Read;
use std::os::fd::FromRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};

use crate::cmd;

const HELP: &str = "\
sudo, for AI agents on VeloGuardOS. veloguard-agent puts this directory first
on an agent's PATH, so when the agent runs `sudo …` the command is shown to
you with Approve / Deny instead of failing on a password prompt it can't
answer (\"a terminal is required to read the password\"). Approved → it runs
as root and the agent gets its output and exit status, like real sudo.

Understood: sudo [-n -E -H -S -A -k -P] [-u root] [VAR=value …] COMMAND …,
-v / -K (no-ops: nothing is cached — each command is asked for), -l, -V.
Refused: -i / -s (an interactive root shell can't be approved command by
command) and other users than root.";

/// The command line, or why we stop here (what to print, the exit code).
struct Request { user: OsString, password: bool, rest: usize }

fn parse(argv: &[OsString]) -> Result<Request, (String, i32)> {
    let (mut r, mut i) = (Request { user: "root".into(), password: false, rest: 0 }, 0);
    let say = |s: &str, rc: i32| Err((s.to_string(), rc));
    while i < argv.len() {
        let a = argv[i].as_bytes();
        let from = |at: usize| OsString::from_vec(a[at..].to_vec());
        match a {
            b"-u" | b"--user" => {
                let Some(u) = argv.get(i + 1) else { return say("sudo: option requires an argument -- 'u'", 1) };
                r.user.clone_from(u);
                i += 1;
            }
            _ if a.starts_with(b"-u") => r.user = from(2),
            _ if a.starts_with(b"--user=") => r.user = from(7),
            b"-S" | b"--stdin" => r.password = true,
            b"-n" | b"--non-interactive" | b"-E" | b"--preserve-env" | b"-H" | b"--set-home" | b"-A" | b"--askpass" | b"-k" | b"--reset-timestamp"
            | b"-P" | b"--preserve-groups" => {}
            _ if a.starts_with(b"--preserve-env=") => {}
            b"-v" | b"--validate" | b"-K" | b"--remove-timestamp" => return say("", 0),
            b"-l" | b"--list" => return say("VeloGuard: every root command an agent runs is shown to you for Approve/Deny.", 0),
            b"-V" | b"--version" => return say("sudo (VeloGuard agent approval → veloguard-elevate)", 0),
            b"-h" | b"--help" => return say(HELP, 0),
            b"-i" | b"--login" | b"-s" | b"--shell" => {
                return say("sudo: an interactive root shell can't be approved command by command — run each command with sudo", 1);
            }
            b"--" => { i += 1; break; }
            _ if a.len() > 1 && a[0] == b'-' => return say(&format!("sudo (VeloGuard): unsupported option {}", argv[i].to_string_lossy()), 1),
            _ => break,
        }
        i += 1;
    }
    r.rest = i;
    Ok(r)
}

/// NAME=value, as `env` takes it.
fn assignment(a: &[u8]) -> bool {
    let name = a.iter().position(|c| *c == b'=').map(|i| &a[..i]).unwrap_or_default();
    name.first().is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') && name.iter().all(|c| c.is_ascii_alphanumeric() || *c == b'_')
}

/// Takes one line off our input, byte by byte: the rest belongs to the command.
fn drop_line() {
    // SAFETY: standard input, borrowed: ManuallyDrop keeps it open
    let mut input = std::mem::ManuallyDrop::new(unsafe { std::fs::File::from_raw_fd(0) });
    let mut byte = [0u8];
    while input.read(&mut byte).is_ok_and(|n| n == 1) && byte[0] != b'\n' {}
}

pub fn main(args: &[String]) -> i32 {
    let argv = super::raw(args);
    let r = match parse(&argv) {
        Ok(r) => r,
        Err((said, 0)) => { if !said.is_empty() { println!("{said}"); } return 0 }
        Err((said, rc)) => { eprintln!("{said}"); return rc }
    };
    if r.user != "root" && r.user != "0" && r.user != "#0" {
        eprintln!("sudo (VeloGuard): only root is supported, not '{}'", r.user.to_string_lossy());
        return 1;
    }
    // `sudo -S` gets the password on stdin; there is none to check here — drop that
    // line so it doesn't end up in the command's input.
    if r.password { drop_line(); }
    let rest = &argv[r.rest..];
    let envs = rest.iter().take_while(|a| assignment(a.as_bytes())).count();
    if envs == rest.len() {
        eprintln!("usage: sudo COMMAND [ARGS...]");
        return 1;
    }
    let agent = cmd::env_or("VELOGUARD_AGENT", "an AI agent");
    let mut run: Vec<OsString> = vec!["veloguard-elevate".into(), "--agent".into(), agent.into(), "--".into()];
    if envs > 0 { run.push("env".into()); }
    run.extend_from_slice(rest);
    cmd::exec(&run)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_names_are_assignments() {
        for (a, yes) in [("A=1", true), ("_x9=", true), ("9A=1", false), ("a-b=1", false), ("=1", false), ("make", false)] {
            assert_eq!(assignment(a.as_bytes()), yes, "{a}");
        }
    }

    #[test]
    fn options_are_taken_off() {
        let p = |w: &[&str]| parse(&w.iter().map(OsString::from).collect::<Vec<_>>()).map(|r| (r.user, r.password, r.rest));
        assert_eq!(p(&["-n", "-ubob", "-S", "id", "-x"]), Ok(("bob".into(), true, 3)));
        assert_eq!(p(&["--", "-i"]), Ok(("root".into(), false, 1)));
        assert_eq!(p(&["-"]).map(|r| r.2), Ok(0));
        assert_eq!(p(&["-nE"]).map_err(|e| e.1), Err(1));
    }
}
