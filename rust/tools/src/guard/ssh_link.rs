//! veloguard-ssh-link — the headless SSH link picked in the installer.
//!
//! From boot on, this machine keeps searching for the computer you named
//! (user@host[:port]) and, once it answers, holds an SSH connection to it with
//! a reverse tunnel — so from THAT computer you can always reach this one:
//!
//!     ssh -p <port> <you>@localhost          (run on the linked computer)
//!
//! whatever address this machine got. It retries forever, with backoff.
//!
//!   sudo veloguard-ssh-link authorize   first time: check the computer's
//!                                    fingerprint, let it trust this machine
//!                                    (its password once), and bring back its
//!                                    public keys so you can log in here
//!   veloguard-ssh-link status        where the link stands, how to reach it
//!   veloguard-ssh-link run           the service itself (veloguard-ssh-link.service)
//!
//! Security
//! - Never trust-on-first-use in the background: the service only connects to a
//!   host key that `authorize` already confirmed with you (fingerprint shown).
//! - On the linked computer this machine's key is
//!     restrict,port-forwarding,permitlisten="localhost:<p1>",
//!     permitlisten="localhost:<p2>",permitopen="127.0.0.1:9",command="false"
//!   — no shell, no pty, no TCP listener but those two, no -L pivot. OpenSSH
//!   has no authorized_keys option for Unix-socket forwards, though: for full
//!   confinement link to a dedicated account there and give it
//!   `AllowStreamLocalForwarding no` (authorize prints the sshd_config lines).
//! - This machine's sshd listens on localhost only (the tunnel's end, never the
//!   network) and takes keys only: authorize installs the linked user's public
//!   keys here.
//! - Two tunnel ports: after an unclean drop (power loss, new address, the other
//!   side asleep) its sshd can keep the old listener for a long time; the link
//!   then moves to the other port instead of waiting it out.
use std::path::Path;
use std::process::{Command, Stdio};

use crate::{cmd, files, util};

const CONF: &str = "/etc/veloguard/ssh-link.conf";
const RUNTIME: &str = "/run/veloguard-ssh-link";
const STATUS: &str = "/run/veloguard-ssh-link/status.issue";

struct Link {
    target: String,
    ssh_port: String,
    tunnel: String,
    other: String,
    user: String,
    key: String,
    known: String,
}

/// KEY=value, parsed and never sourced: the value must look like an address or a
/// number. The first such line counts.
fn conf(text: &str, key: &str) -> String {
    let plain = |v: &&str| v.chars().all(|c| c.is_ascii_alphanumeric() || "@._:-".contains(c));
    let mut values = text.split('\n').filter_map(|l| l.strip_prefix(key)?.strip_prefix('='));
    values.find(plain).unwrap_or("").to_string()
}

impl Link {
    fn read() -> Result<Link, i32> {
        let text = files::read(CONF);
        let tunnel = conf(&text, "TUNNEL_PORT");
        let other = match tunnel.parse::<u32>() {
            Ok(p) => (p + 1000).to_string(),
            Err(_) if tunnel.is_empty() => String::new(),
            Err(_) => {
                eprintln!("veloguard-ssh-link: {CONF}: TUNNEL_PORT={tunnel} is not a number");
                return Err(1);
            }
        };
        // The service's StateDirectory (DynamicUser): a link into /var/lib/private
        // while it runs; root can always use the latter.
        let state = "/var/lib/veloguard-ssh-link";
        let state = if Path::new(state).is_dir() { state } else { "/var/lib/private/veloguard-ssh-link" };
        let ssh_port = Some(conf(&text, "SSH_PORT")).filter(|p| !p.is_empty()).unwrap_or_else(|| "22".into());
        Ok(Link { target: conf(&text, "TARGET"), user: conf(&text, "BOX_USER"), ssh_port, tunnel, other,
                  key: format!("{state}/id_ed25519"), known: format!("{state}/known_hosts") })
    }

    fn host(&self) -> &str { self.target.split_once('@').map_or(&self.target, |(_, h)| h) }

    fn public_key(&self) -> String { format!("{}.pub", self.key) }

    fn options(&self) -> Vec<String> {
        ["-F", "/dev/null", "-p", &self.ssh_port, "-o", &format!("UserKnownHostsFile={}", self.known), "-o", "ConnectTimeout=10"].map(str::to_string).to_vec()
    }

    /// The line for the linked computer's authorized_keys.
    fn authline(&self) -> String {
        let key = files::read(self.public_key());
        format!("restrict,port-forwarding,permitlisten=\"localhost:{}\",permitlisten=\"localhost:{}\",permitopen=\"127.0.0.1:9\",command=\"false\" {}",
                self.tunnel, self.other, key.trim_end_matches('\n'))
    }

    /// The state, shown above the console login.
    fn set_status(&self, state: &str, port: &str) {
        if !Path::new(RUNTIME).is_dir() { return; }
        // agetty --reload reprints the issue text WITHOUT clearing, so every change
        // stacked another banner on tty1. Clear, then redo the distro line with
        // agetty's own escapes (\S{PRETTY_NAME} \r (\l), as at boot).
        let user = if self.user.is_empty() { "<you>" } else { &self.user };
        let text = format!("\x1b[H\x1b[2J\\S{{PRETTY_NAME}} \\r (\\l)\n\nSSH link -> {}: {state}\n  From there: ssh -p {port} {user}@localhost    \
                            (details: veloguard-ssh-link status)\n\n", self.target);
        let new = format!("{STATUS}.tmp");
        if std::fs::write(&new, text).is_ok() && let Err(e) = std::fs::rename(&new, STATUS) { eprintln!("veloguard-ssh-link: {STATUS}: {e}"); }
    }

    /// One connection, until it ends: what ssh complained of.
    fn connect(&self, port: &str) -> String {
        let me = super::called_as("veloguard-ssh-link");
        let o = Command::new("ssh")
            .args(self.options())
            .args(["-i", &self.key, "-o", "IdentitiesOnly=yes", "-o", "StrictHostKeyChecking=yes", "-o", "BatchMode=yes"])
            .args(["-o", "ServerAliveInterval=20", "-o", "ServerAliveCountMax=3", "-o", "ExitOnForwardFailure=yes", "-o", "PermitLocalCommand=yes"])
            // LocalCommand runs once the connection is up: that's "connected"
            .args(["-o", &format!("LocalCommand={me} mark-connected {port}"), "-N", "-R", &format!("localhost:{port}:localhost:22"), &self.target])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .stdin(Stdio::inherit())
            .output();
        match o {
            Ok(o) => String::from_utf8_lossy(&o.stderr).trim_end_matches('\n').to_string(),
            Err(e) => format!("ssh: {e}"),
        }
    }

    /// What to show for ssh's complaint, and the port to try next.
    fn diagnose<'a>(&'a self, err: &str, port: &'a str) -> (Option<String>, &'a str) {
        let has = |what: &str| err.contains(what);
        let host = self.host();
        let text = if has("IDENTIFICATION HAS CHANGED") || has("Host key verification failed") {
            format!("NOT CONNECTING - {host} answered with a different host key (another machine?). If it was reinstalled: sudo rm {} && sudo veloguard-ssh-link authorize", self.known)
        } else if has("Permission denied") {
            "found it, but it doesn't trust this machine yet - log in here and run: sudo veloguard-ssh-link authorize".into()
        } else if has("forwarding failed") {
            // the other side still holds this port for an old session: use the other one
            let next = if port == self.tunnel { &self.other } else { &self.tunnel };
            return (Some(format!("its old session still holds the other port - switching to {next}")), next);
        } else if has("Could not resolve hostname") {
            format!("can't resolve '{host}' - is the name right? (sudoedit {CONF})")
        } else if has("Connection refused") {
            format!("{host} is up, but nothing answers on its port {} - is its SSH server running?", self.ssh_port)
        } else if has("Connection closed") || has("Connection reset") {
            format!("{host} hung up (blocked? too many attempts?) - retrying")
        } else {
            return (None, port);
        };
        (Some(text), port)
    }

    fn run(&self) -> i32 {
        if self.target.is_empty() || self.tunnel.is_empty() || std::fs::File::open(&self.key).is_err() {
            println!("no SSH link configured ({CONF} / {})", self.key);
            return 0;
        }
        let (mut delay, mut port) = (5, self.tunnel.as_str());
        loop {
            if !std::fs::metadata(&self.known).is_ok_and(|m| m.len() > 0) {
                // no confirmed host key yet: nothing to connect to safely
                self.set_status("waiting for you: log in here and run  sudo veloguard-ssh-link authorize", port);
                cmd::sleep(30.0);
                continue;
            }
            self.set_status("searching…", port);
            let start = util::now();
            let err = self.connect(port);
            if !err.is_empty() { eprintln!("ssh: {}", last_two(&err)); }
            let (state, next) = self.diagnose(&err, port);
            port = next;
            if let Some(state) = state { self.set_status(&state, port); }
            // a link that held for a while: come back fast; otherwise back off to 60 s
            delay = next_delay(delay, util::now() - start);
            cmd::sleep(delay as f64);
        }
    }

    fn status(&self) -> i32 {
        if self.target.is_empty() {
            println!("No SSH link configured.");
            return 0;
        }
        let shown = files::read(STATUS);
        let (state, port) = (shown_state(&shown), shown_port(&shown));
        let port = port.unwrap_or(&self.tunnel);
        let user = Some(self.user.clone()).filter(|u| !u.is_empty()).or_else(|| cmd::env("SUDO_USER")).unwrap_or_else(|| cmd::out(&["id", "-nu"]));
        println!("Linked computer : {} (ssh port {})", self.target, self.ssh_port);
        println!("Reach this one  : on {} run   ssh -p {port} {user}@localhost", self.target);
        println!("                  (port {}, or {} after an unclean drop — the state line says which)", self.tunnel, self.other);
        println!("State           : {}", state.filter(|s| !s.is_empty()).unwrap_or("service not running"));
        println!("Service         : {}", cmd::out(&["systemctl", "is-active", "veloguard-ssh-link.service"]));
        if std::fs::File::open(self.public_key()).is_ok() {
            println!("\nKey line for {}'s ~/.ssh/authorized_keys (sudo veloguard-ssh-link authorize adds it):", self.target);
            println!("{}", self.authline());
        } else {
            println!("\n(the key is readable by root: sudo veloguard-ssh-link status)");
        }
        0
    }

    /// What the linked computer's shell runs (`sh -s`, so any login shell will do):
    /// it replaces any older line for this key (also fixing a file that lacked its
    /// final newline), then hands back the user's public keys.
    fn remote_script(&self) -> String {
        format!(r#"umask 077
mkdir -p ~/.ssh && touch ~/.ssh/authorized_keys || exit 1
f=~/.ssh/authorized_keys
l=$(cat <<'VGLINE'
{}
VGLINE
)
b=$(printf '%s\n' "$l" | awk '{{print $(NF-1)}}')
case "$b" in AAAA*) ;; *) echo "bad key line" >&2; exit 1 ;; esac   # never grep -v ""
grep -vF -- "$b" "$f" > "$f.vgtmp"
printf '%s\n' "$l" >> "$f.vgtmp"
cat "$f.vgtmp" > "$f" && rm -f "$f.vgtmp"
echo VGKEYS-BEGIN; cat ~/.ssh/*.pub 2>/dev/null; echo VGKEYS-END
"#, self.authline())
    }

    fn authorize(&self) -> i32 {
        if !cmd::is_root() {
            eprintln!("run: sudo veloguard-ssh-link authorize");
            return 1;
        }
        if self.target.is_empty() || std::fs::File::open(self.public_key()).is_err() {
            eprintln!("no SSH link configured");
            return 1;
        }
        let (target, host) = (&self.target, self.host());
        let user = Some(self.user.clone()).filter(|u| !u.is_empty()).or_else(|| cmd::env("SUDO_USER")).unwrap_or_default();
        print!("Linking this machine to {target}.

1. ssh shows {host}'s key fingerprint. Check it ON {host} first:
       ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub
   Answer \"yes\" only if they match.
2. Then {target}'s password, once.

");
        let mut ssh = vec!["ssh".to_string()];
        ssh.extend(self.options());
        ssh.extend(["-o", "StrictHostKeyChecking=ask", "-o", "PubkeyAuthentication=no", "-o", "BatchMode=no", target, "sh", "-s"].map(str::to_string));
        let (rc, out) = cmd::feed(&ssh, self.remote_script().as_bytes());
        if rc != 0 {
            eprintln!("Couldn't add the key on {target} (wrong password, fingerprint refused, or it");
            eprintln!("allows keys only — then add this line to its ~/.ssh/authorized_keys by hand):");
            eprintln!("{}", self.authline());
            return 1;
        }
        println!("✓ {target} now accepts this machine's link (for its two tunnel ports only).");

        // Their public keys → this machine, so they can log in through the tunnel
        // (this sshd takes keys only).
        let keys = public_keys(&out);
        let account = Some(&user).filter(|u| !u.is_empty()).and_then(|u| files::account(u));
        if keys.is_empty() {
            println!("! {target} has no public key in ~/.ssh to log in here with. Create one there");
            println!("  (ssh-keygen -t ed25519) and run  sudo veloguard-ssh-link authorize  again.");
        } else if let Some(account) = account.filter(|a| !a.home.is_empty()) {
            if allow(&user, &account.home, &keys) {
                println!("✓ {} public key(s) from {target} may now log in here as {user}.", keys.len());
            } else {
                println!("! {user} can't write {}/.ssh/authorized_keys: {target}'s keys are NOT in it yet.", account.home);
                println!("  Put that file right and run  sudo veloguard-ssh-link authorize  again.");
            }
        }
        let name = target.rsplit_once('@').map_or(target.as_str(), |(u, _)| u);
        println!("
From {target}:   ssh -p {} {}@localhost
Hardening on {target} (optional, its /etc/ssh/sshd_config):
    ClientAliveInterval 30          # frees a dead link's port in ~2 min
    Match User {name}
        AllowStreamLocalForwarding no
        PermitTTY no                # only if that account is just for links", self.tunnel, if user.is_empty() { "<you>" } else { &user });
        let said = cmd::out(&["systemctl", "restart", "veloguard-ssh-link.service"]);
        if !said.is_empty() { println!("{said}"); }
        0
    }
}

/// Add these to the user's authorized_keys, each once; true when they're there.
/// Everything in their home is done as them: root following a link there could
/// write anywhere.
fn allow(user: &str, home: &str, keys: &[&str]) -> bool {
    let folder = format!("{home}/.ssh");
    let file = format!("{folder}/authorized_keys");
    let theirs = |argv: &[&str], input: &str| cmd::feed(&[&["runuser", "-u", user, "--"], argv].concat(), input.as_bytes());
    theirs(&["install", "-d", "-m", "700", &folder], "");
    // byte for byte: whether the last line is ended matters
    let read = Command::new("runuser").args(["-u", user, "--", "cat", "--", &file]).stderr(Stdio::null()).output();
    let there = read.map_or_else(|_| String::new(), |o| String::from_utf8_lossy(&o.stdout).into_owned());
    let (added, _) = theirs(&["tee", "-a", "--", &file], &missing(&there, keys));
    theirs(&["chmod", "600", "--", &file], "");
    added == 0
}

/// What to append to the file so that it holds every key, on lines of their own.
fn missing(there: &str, keys: &[&str]) -> String {
    let mut lines: Vec<&str> = there.split('\n').collect();
    let mut add = String::new();
    for k in keys {
        if !lines.contains(k) {
            if add.is_empty() && !there.is_empty() && !there.ends_with('\n') { add.push('\n'); }
            add = add + k + "\n";
            lines.push(k);
        }
    }
    add
}

/// The public keys between the two marks.
fn public_keys(out: &str) -> Vec<&str> {
    let kind = |k: &str| {
        let after = |p: &str, more: &str| k.strip_prefix(p).is_some_and(|r| !r.is_empty() && r.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || more.contains(c)));
        k == "ssh-ed25519" || k == "ssh-rsa" || after("ecdsa-sha2-", "-") || after("sk-", "@.-")
    };
    let mut inside = false;
    out.split('\n').filter(|l| {
        if *l == "VGKEYS-BEGIN" { inside = true; }
        let keep = inside && l.split_once(' ').is_some_and(|(k, _)| kind(k));
        if *l == "VGKEYS-END" { inside = false; }
        keep
    }).collect()
}

/// `tr -d '\r' | tail -n2 | tr '\n' ' '`
fn last_two(err: &str) -> String {
    let err = err.replace('\r', "");
    let lines: Vec<&str> = err.split_inclusive('\n').collect();
    lines[lines.len().saturating_sub(2)..].concat().replace('\n', " ")
}

fn next_delay(delay: u64, held: f64) -> u64 { if held > 60.0 { 5 } else if delay < 60 { delay * 2 } else { 60 } }

fn shown_state(issue: &str) -> Option<&str> {
    issue.split('\n').find_map(|l| l.strip_prefix("SSH link -> ")?.split_once(':')?.1.strip_prefix(' '))
}

/// The port in "ssh -p N " (the last such on its line).
fn shown_port(issue: &str) -> Option<&str> {
    issue.split('\n').find_map(|l| {
        let found: Vec<_> = l.match_indices("ssh -p ").collect();
        found.into_iter().rev().find_map(|(i, m)| {
            let rest = &l[i + m.len()..];
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            rest[digits..].starts_with(' ').then(|| &rest[..digits])
        })
    }).filter(|p| !p.is_empty())
}

pub fn main(args: &[String]) -> i32 {
    let link = match Link::read() {
        Ok(l) => l,
        Err(rc) => return rc,
    };
    match args.first().map(String::as_str).filter(|a| !a.is_empty()).unwrap_or("status") {
        "run" => link.run(),
        "mark-connected" => {
            link.set_status("connected", args.get(1).filter(|p| !p.is_empty()).unwrap_or(&link.tunnel));
            0
        }
        "status" => link.status(),
        "authorize" => link.authorize(),
        _ => {
            eprintln!("usage: veloguard-ssh-link status | authorize | run");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_configuration_is_only_addresses() {
        let text = "TARGET=$(reboot)\nTARGET=me@pc:22\nTARGET=other\nTUNNEL_PORT=22 \n";
        assert_eq!((conf(text, "TARGET").as_str(), conf(text, "TUNNEL_PORT").as_str()), ("me@pc:22", ""));
    }

    #[test]
    fn keys_backoff_and_what_is_shown() {
        let out = "ssh-rsa before\nVGKEYS-BEGIN\nssh-ed25519 AAA a@b\njunk\necdsa-sha2-nistp256 B\nsk-ssh-ed25519@openssh.com C\nssh-dss D\nVGKEYS-END\nssh-rsa after";
        assert_eq!(public_keys(out), ["ssh-ed25519 AAA a@b", "ecdsa-sha2-nistp256 B", "sk-ssh-ed25519@openssh.com C"]);
        assert_eq!([next_delay(5, 1.0), next_delay(40, 1.0), next_delay(80, 1.0), next_delay(60, 61.0)], [10, 80, 60, 5]);
        assert_eq!(last_two("a\r\nb\r\nc"), "b c");
        assert_eq!([missing("", &["a", "a"]), missing("a\n", &["a", "b"]), missing("x", &["b"])], ["a\n", "b\n", "\nb\n"]);
        let issue = "\x1b[H\\S\n\nSSH link -> me@h: connected\n  From there: ssh -p 2222 me@localhost    (details)\n";
        assert_eq!((shown_state(issue), shown_port(issue), shown_port("x")), (Some("connected"), Some("2222"), None));
    }
}
