//! veloguard-notify — a VeloGuard desktop notification that can hand what it's
//! about to an AI agent:
//!
//!   veloguard-notify TITLE [BODY]                  # plain
//!   veloguard-notify --error TITLE [BODY]          # + "Ask an AI agent"
//!   veloguard-notify --incident ID TITLE [BODY]    # + "Investigate" (the guard caught something)
//!
//! Clicking the notification asks your default agent; the button lets you pick
//! one. Either way it opens through the agent's VeloGuard plugin
//! (veloguard-agent ask), with the text handed over as data.
use std::fs::File;
use std::os::fd::AsRawFd;

use crate::cmd;

pub fn main(args: &[String]) -> i32 {
    let mut args = args;
    let mut incident = None; // Some(None): an error; Some(Some(id)): an incident
    match args.first().map(String::as_str) {
        Some("--error") => (incident, args) = (Some(None), &args[1..]),
        Some("--incident") => {
            incident = Some(Some(args.get(1).filter(|i| !i.is_empty()).map_or("latest", String::as_str)));
            args = args.get(2..).unwrap_or(args); // (no ID: nothing is taken off, as `shift 2` did)
        }
        _ => {}
    }
    let title = args.first().filter(|t| !t.is_empty()).map_or("VeloGuard", String::as_str);
    let body = args.get(1).map_or("", String::as_str);
    if !cmd::have("notify-send") {
        eprintln!("{title}: {body}");
        return 0;
    }
    let Some(incident) = incident else { return cmd::exec(&["notify-send", "-a", "VeloGuard", title, body]) };
    if in_background() { ask(incident, title, body) } else { 0 }
}

/// True in a child of our own that nobody waits for; the caller goes on at once.
fn in_background() -> bool {
    // SAFETY: we have a single thread; the descriptors replaced are our own standard ones
    unsafe {
        if libc::fork() != 0 { return false; }
        libc::signal(libc::SIGINT, libc::SIG_IGN);
        libc::signal(libc::SIGQUIT, libc::SIG_IGN);
        if let Ok(null) = File::options().read(true).write(true).open("/dev/null") {
            for fd in 0..3 { libc::dup2(null.as_raw_fd(), fd); }
        }
    }
    true
}

/// It asks the person, so it waits as long as the Approve / Deny dialog does:
/// 2 minutes (critical ones never expire by themselves in most notification
/// daemons, and an unbounded --wait stayed alive for days). No answer: nothing
/// happens, and the balloon is left as a plain note — no dead buttons.
fn ask(incident: Option<&str>, title: &str, body: &str) -> i32 {
    let text = if body.is_empty() { title.to_string() } else { format!("{title}: {body}") };
    let (urgency, button, about) = match incident {
        Some(id) => ("critical", "Investigate with an AI agent…", ["--incident", id]),
        None => ("normal", "Ask an AI agent…", ["--text", &text]),
    };
    let pick = format!("pick={button}");
    let (rc, out) = cmd::get(&["timeout", "120", "notify-send", "-a", "VeloGuard", "-u", urgency, "-p", "-t", "120000", "--wait",
                               "-A", "default=Ask my default agent", "-A", &pick, title, body]);
    let mut lines = out.split('\n');
    let id = lines.next().filter(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()));
    let action = lines.next().unwrap_or("");
    if rc == 124 {
        if let Some(id) = id {
            let lead = if body.is_empty() { String::new() } else { format!("{body} — ") };
            let note = format!("{lead}no answer in 2 minutes, so nothing was done.");
            cmd::ok(&["notify-send", "-a", "VeloGuard", "-u", "low", "-r", id, title, &note]);
        }
        return 0;
    }
    match action {
        "default" => cmd::exec(&[&["veloguard-agent", "ask", "--to", "default"][..], &about].concat()),
        "pick" => cmd::exec(&[&["veloguard-agent", "ask"][..], &about].concat()),
        _ => 0,
    }
}
