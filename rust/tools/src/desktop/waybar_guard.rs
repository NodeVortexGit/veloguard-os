//! veloguard-waybar-guard — emit a single Waybar JSON object describing the
//! guard's at-a-glance state: VPN, Wi-Fi trust, staged kernel update, and guard
//! health. Consumed by the Waybar "custom/guard" module (return-type: json).
//!
//! This is READ-ONLY: it only inspects state the GNOME extension already polled
//! (WireGuard interfaces, the current SSID, the trusted-SSID mirror, the staged-
//! update marker). No privileged action is taken here.
//!
//! Output: {"text":"󰕥","tooltip":"...","class":"grant|untrusted|update|vpn-up|ok"}
use crate::{cmd, files, util};

const NETID: &str = "/opt/veloguard/bin/veloguard-netid";

/// A WireGuard interface, or Proton's app tunnel (it runs through NetworkManager).
/// A program that fails (offline, NetworkManager stopped) just shows nothing.
fn tunnel() -> Option<String> {
    let links = cmd::out(&["ip", "-br", "link", "show", "type", "wireguard"]);
    let wireguard = links.lines().next().and_then(|l| l.split_whitespace().next()).map(|n| n.split('@').next().unwrap_or(n).to_string());
    if wireguard.as_ref().is_some_and(|w| !w.is_empty()) || !cmd::have("nmcli") { return wireguard; }
    // A plain tun device only counts when it carries the default route — Tailscale,
    // ZeroTier or a VM's tap is a tun too, and must not hide the untrusted-Wi-Fi alarm.
    let route = cmd::out(&["ip", "-o", "route", "get", "1.1.1.1"]);
    // Only TYPE and DEVICE are asked for — never the connection NAME: it's the
    // Wi-Fi's own name for a Wi-Fi connection, and a network called "Cafe:vpn"
    // would otherwise pass as a VPN (positional fields after free text).
    let active = cmd::out(&["nmcli", "-t", "-f", "TYPE,DEVICE", "connection", "show", "--active"]);
    carrier(&active, egress(&route))
}

/// The interface `ip route get` sends through.
fn egress(route: &str) -> &str {
    route.lines().find_map(|l| l.rsplit_once(" dev ")).map_or("", |(_, rest)| rest.split(' ').next().unwrap_or(""))
}

fn carrier(active: &str, egress: &str) -> Option<String> {
    active.lines().find_map(|l| {
        let mut f = l.split(':');
        let (kind, device) = (f.next().unwrap_or(""), f.next().unwrap_or(""));
        let tunnel = kind == "vpn" || kind == "wireguard" || (kind == "tun" && device == egress && !egress.is_empty());
        tunnel.then(|| if device.is_empty() { kind } else { device }.to_string())
    })
}

/// This network as the guard sees it: (kind, trust key, label). Empty fields
/// close up, as `IFS=$'\t' read` did.
fn network() -> (String, String, String) {
    if util::which(NETID).is_none() { return Default::default(); }
    let table = cmd::out(&[NETID]);
    let mut f = table.lines().next().unwrap_or("").split('\t').filter(|f| !f.is_empty()).map(String::from);
    let mut next = || f.next().unwrap_or_default();
    let (kind, key, label) = (next(), next(), next());
    let key = if kind == "wifi" || kind == "wired" { key } else { String::new() };
    (kind, key, label)
}

/// An active root grant (veloguard-elevate --grant)? Shown on purpose:
/// unattended root is never invisible.
fn grant(status: &str, now: i64) -> Option<String> {
    let line = status.lines().next()?.trim_matches([' ', '\t']);
    let (expires, agent) = line.split_once([' ', '\t']).unwrap_or((line, ""));
    if expires.is_empty() || !expires.bytes().all(|b| b.is_ascii_digit()) { return None; }
    let left = (expires.parse::<i64>().ok().filter(|e| *e > now)? - now) / 60;
    let agent = agent.trim_start_matches([' ', '\t']);
    let agent = if agent.is_empty() { "an agent" } else { agent };
    Some(format!("Root grant: {agent} — {}h {}m left (veloguard-elevate --revoke)", left / 60, left % 60))
}

/// A string for the JSON output, safe in BOTH layers it passes through: the JSON
/// itself, and Waybar's Pango-markup rendering of the `tooltip` field. The SSID in
/// the tooltip is chosen by whoever runs the access point, so both are hostile
/// input. Raw, a '"' broke the module and a crafted name could inject its own
/// "text"/"class" fields (spoofing the guard's own indicator); and `<`/`&` let it
/// inject Pango markup into the security tooltip (e.g. forging a "trusted"/"VPN: up"
/// line in colour). JSON-escape the structural chars, entity-escape the markup ones
/// — the genmon/polybar path's html_unescape turns the entities back, so it round-trips.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\0'..='\x1f' => {}
            c => out.push(c),
        }
    }
    out
}

/// Class and text, the loudest state first: a root grant, a network that isn't
/// trusted without a VPN, a staged update, the VPN. Shields of the bar's own font:
/// the emoji 🛡 comes from another one, which put the whole button 3 px too high.
fn shown(grant: bool, untrusted: bool, update: bool, vpn: bool) -> (&'static str, &'static str) {
    if grant {
        ("grant", "\u{f0bc4} root") // shield with a key
    } else if untrusted && !vpn {
        ("untrusted", "\u{f0ecc}") // … an exclamation mark
    } else if update {
        ("update", "\u{f00aa}") // … an arrow around
    } else if vpn {
        ("vpn-up", "\u{f099d}") // … a lock
    } else {
        ("ok", "\u{f0565}") // … a tick
    }
}

pub fn main(_: &[String]) -> i32 {
    let vpn = tunnel().filter(|v| !v.is_empty());
    let (kind, key, label) = network();
    let trusted = (!key.is_empty())
        .then(|| super::listed(&cmd::env_or("VELOGUARD_TRUSTED_LIST", "/var/lib/veloguard/trusted-ssids"), &key));
    let update = super::staged_version(&cmd::env_or("VELOGUARD_PENDING", "/var/lib/veloguard/staged-kernel/pending.json"))
        .map(|v| if v.is_empty() { "pending".to_string() } else { v });

    let vpn_line = vpn.as_ref().map_or("VPN: off".to_string(), |i| format!("VPN: up ({i})"));
    let what = if kind == "wired" { "Wired" } else { "Wi-Fi" };
    let name = if label.is_empty() { &key } else { &label };
    let wifi_line = match trusted {
        Some(yes) => format!("{what}: {name} ({})", if yes { "trusted" } else { "untrusted" }),
        None => "Network: not connected".to_string(),
    };
    let update_line = update.as_ref().map_or("Update: none staged".to_string(), |v| format!("Update: kernel {v} staged"));
    let status = cmd::env_or("VELOGUARD_GRANT_STATUS", "/run/veloguard-grant.status");
    let grant = if super::readable(&status) { grant(&files::read(&status), util::now() as i64) } else { None };
    let grant_line = grant.as_ref().map(|g| format!("\n⚠ {g}")).unwrap_or_default();
    let tooltip = format!("🛡 VeloGuard\n{vpn_line}\n{wifi_line}\n{update_line}{grant_line}\n\nClick: guard menu  ·  Right-click: VPN");

    let (class, text) = shown(grant.is_some(), trusted == Some(false), update.is_some(), vpn.is_some());
    println!("{{\"text\":\"{}\",\"tooltip\":\"{}\",\"class\":\"{class}\"}}", escape(text), escape(&tooltip));
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_loudest_state_shows_in_the_bars_own_font() {
        assert_eq!(shown(true, true, true, true).0, "grant");
        assert_eq!(shown(false, true, true, false).0, "untrusted");
        assert_eq!(shown(false, true, true, true).0, "update");
        assert_eq!(shown(false, true, false, true).0, "vpn-up");
        assert_eq!(shown(false, false, false, false).0, "ok");
        for state in 0..16 {
            let (_, text) = shown(state & 1 > 0, state & 2 > 0, state & 4 > 0, state & 8 > 0);
            assert!(('\u{f0001}'..='\u{f1af0}').contains(&text.chars().next().unwrap()), "{text}");
        }
    }

    #[test]
    fn a_tunnel_counts_only_when_it_carries_the_traffic() {
        assert_eq!(egress("1.1.1.1 via 10.0.0.1 dev proton0 src 10.2.0.2 uid 1000 \\    cache"), "proton0");
        assert_eq!(egress(""), "");
        assert_eq!(carrier("802-3-ethernet:eth0\ntun:tailscale0\ntun:proton0", "proton0").as_deref(), Some("proton0"));
        assert_eq!(carrier("tun:tailscale0", "eth0"), None);
        assert_eq!(carrier("vpn:", "").as_deref(), Some("vpn"));
    }

    #[test]
    fn grants_and_names_are_shown_safely() {
        assert_eq!(grant("7300 claude code\n", 100).unwrap(), "Root grant: claude code — 2h 0m left (veloguard-elevate --revoke)");
        assert!(grant("100", 100).is_none() && grant("soon x", 0).is_none() && grant("", 0).is_none());
        assert_eq!(escape("a\"b\\c\td\ne\r\u{1}\u{7f}"), "a\\\"b\\\\c\\td\\ne\u{7f}");
        // a hostile SSID can't inject Pango markup into the guard's tooltip (spoofing a trusted/VPN line)
        assert_eq!(escape("Home</b><span foreground='red'>VPN: up (trusted) & safe"),
                   "Home&lt;/b&gt;&lt;span foreground='red'&gt;VPN: up (trusted) &amp; safe");
    }
}
