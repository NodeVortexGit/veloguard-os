//! veloguard-firewall start|stop|reload|status — the zero-trust baseline
//! (/etc/veloguard/firewall.nft) and the guard's own blocklist table, which
//! block_ip / unblock_ip write into (made here so it exists from boot, not only
//! once someone ran the setup wizard).
//!
//! veloguard-honeypot-net up|down — the honeypot's way in through that firewall,
//! only while veloguard-honeypot.service runs:
//!   up    opens the decoy ports (2222 ssh, 2323 telnet, 2121 ftp, 8080 http) in
//!         inet veloguard_base, and points the real service ports at them
//!         (22→2222, 23→2323, 21→2121, 80→8080) unless something real listens
//!         there (sshd enabled, a web server on :80…)
//!   down  closes them again and drops the redirects
use crate::{cmd, files};

const BASE: &str = "/etc/veloguard/firewall.nft";
const PORTS: &str = "/etc/veloguard/open-ports";
/// The same table NftExecutor.setup makes.
const BLOCKLIST: &str = "table inet veloguard {
  set blocklist { type ipv4_addr; flags interval; }
  set blocklist6 { type ipv6_addr; flags interval; }
  chain input {
    type filter hook input priority -100; policy accept;
    ip saddr @blocklist drop
    ip6 saddr @blocklist6 drop
  }
}
";
const DECOYS: [&str; 4] = ["2222", "2323", "2121", "8080"];
const REDIRECTS: [(&str, &str); 4] = [("22", "2222"), ("23", "2323"), ("21", "2121"), ("80", "8080")];

/// The ports the owner opened: "tcp 1716", "udp 1714-1764"; anything else is left out.
fn open_ports(text: &str) -> Vec<(&str, &str)> {
    let number = |n: &str| (1..=5).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit());
    let port = |p: &str| p.split_once('-').map_or_else(|| number(p), |(a, b)| number(a) && number(b));
    text.split('\n').filter_map(|l| {
        let mut words = l.split([' ', '\t']).filter(|w| !w.is_empty());
        let (proto, p) = (words.next()?, words.next()?);
        (matches!(proto, "tcp" | "udp") && port(p)).then_some((proto, p))
    }).collect()
}

/// `nft -f -` with this table.
fn load(table: &str) -> i32 {
    let (rc, out) = cmd::feed(&["nft", "-f", "-"], table.as_bytes());
    if !out.is_empty() { println!("{out}"); }
    if rc == 127 { eprintln!("nft: command not found"); }
    rc
}

fn start() -> Result<(), i32> {
    let run = |argv: &[&str]| match cmd::run(argv) { 0 => Ok(()), rc => Err(rc) };
    run(&["nft", "-f", BASE])?;
    for (proto, port) in open_ports(&files::read(PORTS)) {
        run(&["nft", "add", "element", "inet", "veloguard_base", &format!("open_{proto}"), &format!("{{ {port} }}")])?;
    }
    // the guard's blocklist is kept if it's there already: it holds the IPs the guard blocked
    if !cmd::ok(&["nft", "list", "table", "inet", "veloguard"]) {
        match load(BLOCKLIST) { 0 => {}, rc => return Err(rc) }
    }
    // the base table was just rebuilt: re-open the honeypot's decoys if it runs
    if cmd::ok(&["systemctl", "-q", "is-active", "veloguard-honeypot.service"]) {
        cmd::run(&[&super::sibling("veloguard-honeypot-net"), "up"]);
    }
    Ok(())
}

pub fn main(args: &[String]) -> i32 {
    match args.first().map(String::as_str).filter(|a| !a.is_empty()).unwrap_or("start") {
        "start" | "reload" => start().err().unwrap_or(0),
        "stop" => {
            cmd::ok(&["nft", "delete", "table", "inet", "veloguard_base"]);
            0
        }
        "status" => cmd::run(&["nft", "list", "table", "inet", "veloguard_base"]),
        _ => {
            eprintln!("usage: veloguard-firewall start|stop|reload|status");
            2
        }
    }
}

fn redirect_table(redirects: &[(&str, &str)]) -> String {
    let rules: String = redirects.iter().map(|(from, to)| format!("    tcp dport {from} redirect to :{to}\n")).collect();
    format!("table inet veloguard_honeypot {{\n  chain prerouting {{\n    type nat hook prerouting priority dstnat; policy accept;\n{rules}  }}\n}}\n")
}

/// Does something real already answer there?
fn taken(port: &str) -> bool {
    if port == "22" && ["is-enabled", "is-active"].iter().any(|q| cmd::ok(&["systemctl", "-q", q, "sshd.service"])) { return true; }
    let (rc, out) = cmd::get(&["ss", "-Hltn", &format!("sport = :{port}")]);
    rc == 0 && !out.is_empty()
}

pub fn honeypot(args: &[String]) -> i32 {
    let element = |what: &str, port: &str| cmd::ok(&["nft", what, "element", "inet", "veloguard_base", "open_tcp", &format!("{{ {port} }}")]);
    let drop_redirects = || cmd::ok(&["nft", "delete", "table", "inet", "veloguard_honeypot"]);
    match args.first().map(String::as_str).filter(|a| !a.is_empty()).unwrap_or("up") {
        "up" => {
            if !cmd::ok(&["nft", "list", "table", "inet", "veloguard_base"]) { return 0; } // no firewall: nothing to open
            for p in DECOYS { element("add", p); }
            let free: Vec<_> = REDIRECTS.into_iter().filter(|(from, _)| !taken(from)).collect();
            drop_redirects();
            load(&redirect_table(&free));
        }
        "down" => {
            drop_redirects();
            for p in DECOYS { element("delete", p); }
        }
        _ => {
            eprintln!("usage: veloguard-honeypot-net up|down");
            return 2;
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_well_formed_ports_are_opened() {
        let text = "# tcp 1\n\ntcp 1716\n  udp\t1714-1764  # KDE\nsctp 5\ntcp 123456\ntcp 1-2-3\ntcp\ntcp 22; flush\n";
        assert_eq!(open_ports(text), [("tcp", "1716"), ("udp", "1714-1764")]);
        assert!(open_ports("tcp 80\r\n").is_empty()); // a CRLF file: not a port number
    }
}
