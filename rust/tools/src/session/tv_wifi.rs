//! veloguard-tv-wifi — Wi-Fi for the VeloGuard TV launcher (its Wi-Fi page).
//!
//!   veloguard-tv-wifi list          the networks in range (nmcli -t lines)
//!   veloguard-tv-wifi up SSID [UUID]  connect with what's saved here (UUID:
//!                                   with exactly that profile);
//!                                   exit 10 = it needs a password
//!   veloguard-tv-wifi join SSID     connect; the password comes on stdin (a
//!                                   command line can be read by any process)
//!   veloguard-tv-wifi open SSID     connect to a network without a password
//!
//! On failure the last line says why, short enough for a TV screen.
use std::io::{BufRead, Read, Seek, Write};
use std::process::Stdio;

use crate::{cmd, files};

fn known(ssid: &str) -> bool { cmd::out(&["nmcli", "-e", "no", "-g", "NAME", "connection", "show"]).lines().any(|l| l == ssid) }

fn forget(ssid: &str) {
    if known(ssid) { cmd::ok(&["nmcli", "connection", "delete", "id", ssid]); }
}

/// nmcli's reason, in a few words (only its Error line: its own "Password:"
/// prompt is in the output too).
fn why(output: &str) -> String {
    let err = output.lines().filter_map(|l| l.find("Error: ").map(|i| &l[i..])).next_back().unwrap_or("");
    let has = |words: &[&str]| words.iter().any(|w| err.contains(w));
    if has(&["Secrets", "secrets", "802-11-wireless-security", "psk"]) { "Wrong password".into() }
    else if has(&["No network with SSID", "could not be found"]) { "That network is out of range now".into() }
    else if has(&["Timeout", "timeout", "timed out"]) { "The network didn't answer".into() }
    else if err.is_empty() { "That didn't work".into() }
    else { err.trim_start_matches("Error: ").into() }
}

/// `argv… 2>&1 </dev/null`: did it succeed, and what it said.
fn attempt(argv: &[&str]) -> (bool, String) {
    match super::command(argv).stdin(Stdio::null()).output() {
        Ok(o) => (o.status.success(), String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned()),
        Err(_) => (false, String::new()),
    }
}

/// Connects with the password on nmcli's input, which stays open after it: when
/// the router refuses it, nmcli asks a second time and waits — that question IS
/// the answer. Returns the exit code of the whole join.
fn join(ssid: &str, password: &[u8]) -> i32 {
    // the saved profile, if any, is the one whose password was refused
    forget(ssid);
    // nmcli's output goes to a file with no name: nothing is left behind, however we end
    let file = files::Temp::file(cmd::env_or("XDG_RUNTIME_DIR", "/tmp"), "veloguard-tv-wifi.")
        .and_then(|t| Ok(std::fs::OpenOptions::new().read(true).append(true).open(t.path())?));
    let mut file = match file {
        Ok(f) => f,
        Err(e) => { eprintln!("veloguard-tv-wifi: {e}"); return 1; }
    };
    let said = |file: &mut std::fs::File| {
        let mut bytes = Vec::new();
        let _ = file.rewind().and_then(|()| file.read_to_end(&mut bytes));
        String::from_utf8_lossy(&bytes).into_owned()
    };
    let mut refused = false;
    let mut ok = false;
    let mut nmcli = super::command(&["nmcli", "--wait", "45", "--ask", "device", "wifi", "connect", ssid]);
    let spawned = file.try_clone().and_then(|o| Ok((o.try_clone()?, o))).and_then(|(e, o)| nmcli.stdin(Stdio::piped()).stdout(o).stderr(e).spawn());
    if let Ok(mut child) = spawned {
        let mut input = child.stdin.take();
        // SAFETY: a changed disposition; nmcli got the default back already
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
        if let Some(pipe) = input.as_mut() { let _ = pipe.write_all(&[password, b"\n"].concat()); }
        // SAFETY: as above
        unsafe { libc::signal(libc::SIGPIPE, libc::SIG_DFL) };
        while matches!(child.try_wait(), Ok(None)) {
            if said(&mut file).contains("are required to access") {
                refused = true;
                // SAFETY: our own child, not yet waited for
                unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
                break;
            }
            cmd::sleep(0.3);
        }
        ok = child.wait().is_ok_and(|s| s.success());
        drop(input);
    }
    if ok && !refused {
        return 0;
    }
    // don't keep a profile that never worked
    forget(ssid);
    println!("{}", if refused { "Wrong password".into() } else { why(&said(&mut file)) });
    1
}

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    let (what, ssid) = (arg(0), arg(1));
    match what {
        "list" => return cmd::exec(&["nmcli", "-t", "-f", "IN-USE,SSID,SIGNAL,SECURITY", "device", "wifi", "list", "--rescan", "auto"]),
        "up" | "join" | "open" => {
            if ssid.is_empty() {
                println!("which network?");
                return 2;
            }
        }
        _ => {
            eprintln!("usage: veloguard-tv-wifi list | up SSID [UUID] | join SSID | open SSID");
            return 2;
        }
    }
    match what {
        "up" => {
            // a profile can have another name than its network
            let uuid = arg(2);
            if !uuid.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-') {
                eprintln!("veloguard-tv-wifi: not a profile's UUID");
                return 2;
            }
            if uuid.is_empty() && !known(ssid) {
                return 10;
            }
            let (key, which) = if uuid.is_empty() { ("id", ssid) } else { ("uuid", uuid) };
            let (ok, output) = attempt(&["nmcli", "connection", "up", key, which]);
            if ok {
                return 0;
            }
            let why = why(&output);
            println!("{why}");
            if why == "Wrong password" { 10 } else { 1 }
        }
        "join" => {
            let mut password = Vec::new();
            let _ = std::io::stdin().lock().read_until(b'\n', &mut password);
            if password.ends_with(b"\n") { password.pop(); }
            password.retain(|c| *c != 0);
            if password.is_empty() {
                println!("No password given");
                return 1;
            }
            join(ssid, &password)
        }
        _ => {
            let (ok, output) = attempt(&["nmcli", "device", "wifi", "connect", ssid]);
            if ok {
                return 0;
            }
            println!("{}", why(&output));
            1
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn nmclis_reason_in_a_few_words() {
        for (said, want) in [("Password: Error: Secrets were required", "Wrong password"), ("Error: Timeout expired.", "The network didn't answer"),
                             ("x\nError: a\nError: No network with SSID 'y' found.", "That network is out of range now"),
                             ("Error: Device busy", "Device busy"), ("nothing", "That didn't work")] {
            assert_eq!(super::why(said), want, "{said}");
        }
    }
}
