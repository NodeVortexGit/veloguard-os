//! veloguard-netid — which network is this machine on, as the guard sees it.
//!
//! One answer for every part of the guard (auto-protect, the trust toggle, the
//! bar, the login check), Wi-Fi and wired alike — zero trust: an unknown cable
//! is no more trustworthy than an unknown Wi-Fi.
//!
//!   veloguard-netid              # TSV: kind  key  label  security  iface
//!   veloguard-netid --json
//!   veloguard-netid --resolve    # wired: ping the gateway once if its MAC isn't known yet
//!
//!   kind      wifi | wired | none
//!   key       what trust is stored under: the SSID for Wi-Fi; for wired
//!             "wired:<gateway MAC>" — a cable has no name, the router behind it
//!             does (the same every time you plug into that network)
//!   label     for people: the SSID, or the NetworkManager connection's name
//!   security  Wi-Fi's (wpa2, open…); "wired" for cables
//!
//! The interface carrying the default route decides (tunnels skipped: under a
//! VPN it's the network the tunnel runs over). Prints "none" when offline.
//! Never trusts what it can't identify: a wired network whose gateway MAC
//! can't be read gets key "wired:unknown", which is never in the trusted list.
use std::time::Duration;

use serde_json::{Value, json};

use crate::util::{dumps, run_for, unescape};

const TUNNELS: &[&str] = &["wg", "tun", "tap", "proton", "nordlynx", "nordtun", "tailscale", "zt", "wt", "ipsec",
                           "ppp", "veth", "docker", "br-", "virbr"];

fn run(argv: &[&str]) -> String {
    run_for(argv, Duration::from_secs(5))
}

fn list(text: &str) -> Vec<Value> {
    serde_json::from_str::<Value>(text).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

/// (interface, gateway) of the best default route that isn't a tunnel's, v4 then v6.
fn default_route() -> Option<(String, String)> {
    for family in ["-4", "-6"] {
        let mut routes: Vec<Value> = list(&run(&["ip", "-j", family, "route", "show", "default"]))
            .into_iter()
            .filter(|r| !text(r, "dev").is_empty() && !TUNNELS.iter().any(|t| text(r, "dev").starts_with(t)))
            .collect();
        routes.sort_by_key(|r| r.get("metric").and_then(Value::as_i64).unwrap_or(0));
        let best = routes.iter().find(|r| !text(r, "gateway").is_empty()).or(routes.first());
        if let Some(r) = best {
            return Some((text(r, "dev").into(), text(r, "gateway").into()));
        }
    }
    None
}

/// The SSID this interface is on, and its security.
fn wifi(iface: &str) -> Option<(String, String)> {
    run(&["nmcli", "-t", "-f", "ACTIVE,SECURITY,SSID", "dev", "wifi", "list", "ifname", iface])
        .lines()
        .find_map(|l| l.strip_prefix("yes:"))
        .map(|rest| {
            let (sec, ssid) = rest.split_once(':').unwrap_or((rest, ""));
            (unescape(ssid), if sec.is_empty() { "open".into() } else { sec.into() })
        })
}

fn is_mac(s: &str) -> bool {
    let p: Vec<&str> = s.split(':').collect();
    p.len() == 6 && p.iter().all(|x| x.len() == 2 && x.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
}

fn gateway_mac(iface: &str, gw: &str, resolve: bool) -> String {
    if gw.is_empty() {
        return String::new();
    }
    for attempt in 0..2 {
        for n in list(&run(&["ip", "-j", "neigh", "show", gw, "dev", iface])) {
            let mac = text(&n, "lladdr").to_ascii_lowercase();
            if is_mac(&mac) {
                return mac;
            }
        }
        if attempt > 0 || !resolve {
            break;
        }
        run(&["ping", "-c", "1", "-W", "1", "-I", iface, gw]);
    }
    String::new()
}

fn connection_name(iface: &str) -> String {
    run(&["nmcli", "-t", "-f", "DEVICE,CONNECTION", "device"])
        .lines()
        .filter_map(|l| l.split_once(':'))
        .find(|(dev, con)| *dev == iface && !con.is_empty())
        .map_or_else(|| iface.to_string(), |(_, con)| unescape(con))
}

fn identify(resolve: bool) -> Value {
    let Some((iface, gw)) = default_route() else {
        return json!({ "kind": "none", "key": "", "label": "not connected", "security": "", "iface": "" });
    };
    if iface.starts_with("wl")
        && let Some((ssid, security)) = wifi(&iface)
    {
        return json!({ "kind": "wifi", "key": ssid, "label": ssid, "security": security, "iface": iface });
    }
    let mac = gateway_mac(&iface, &gw, resolve);
    json!({
        "kind": "wired", "key": format!("wired:{}", if mac.is_empty() { "unknown" } else { &mac }),
        "label": connection_name(&iface), "security": "wired", "iface": iface, "gateway": gw, "gateway_mac": mac,
    })
}

pub fn main(args: &[String]) -> i32 {
    let n = identify(args.iter().any(|a| a == "--resolve"));
    if args.iter().any(|a| a == "--json") {
        println!("{}", dumps(&n));
    } else {
        // TSV; tabs/newlines in an SSID (attacker-chosen) can't split fields
        let clean = |k: &str| text(&n, k).replace(['\t', '\r', '\n'], " ");
        println!("{}", ["kind", "key", "label", "security", "iface"].map(clean).join("\t"));
    }
    0
}
