//! veloguard-guard-menu — the guard's menu (the bar's 󰒃 button, Super+Shift+G) on
//! every desktop: wofi on Hyprland/niri/COSMIC, rofi on i3/Xfce, zenity on GNOME
//! (veloguard-dmenu picks). Ports the old GNOME Shell quick toggles (VPN
//! provider menu, Wi-Fi trust, Bulgarian Mode). Every privileged action goes through the SAME helpers the GNOME
//! extension used (veloguard-vpn, veloguard-wifi-trust, veloguard-bulgarian-mode),
//! which keep their polkit rules — no new privilege path is introduced here.
//!
//!   veloguard-guard-menu           # top-level menu
//!   veloguard-guard-menu vpn       # jump straight to the VPN submenu
//!   veloguard-guard-menu do ACTION # one action, no menu (vpn-connect proton,
//!                                  # vpn-off, vpn-import, tor, trust-toggle, bgmode, status)
use crate::cmd;

/// Err: the exit code to end on, at once.
type Done = Result<(), i32>;

fn must(rc: i32) -> Done { if rc == 0 { Ok(()) } else { Err(rc) } }

fn run(argv: &[&str]) -> Done { must(cmd::run(argv)) }

// The other VeloGuard tools, each of which the environment can replace.
fn vpn() -> String { cmd::env_or("VELOGUARD_VPN", "veloguard-vpn") }
fn vpn_ui() -> String { cmd::env_or("VELOGUARD_VPN_UI", "veloguard-vpn-ui") }
fn wifi_trust() -> String { cmd::env_or("VELOGUARD_WIFI_TRUST", "veloguard-wifi-trust") }
fn bgmode() -> String { cmd::env_or("VELOGUARD_BGMODE", "veloguard-bulgarian-mode") }
fn trusted(key: &str) -> bool { super::listed(&cmd::env_or("VELOGUARD_TRUSTED_LIST", "/var/lib/veloguard/trusted-ssids"), key) }

fn menu(prompt: &str, rows: &[String]) -> Option<String> { cmd::menu(prompt, rows, 380, 320) }

fn note(text: &str) -> Done { run(&["notify-send", "VeloGuard", text]) }

/// A failure: the notification offers to hand it to an AI agent.
fn note_err(text: &str) -> Done {
    if super::redirected(&["veloguard-notify", "--error", "VeloGuard", text], false, true) == 0 { Ok(()) } else { note(text) }
}

/// This network, Wi-Fi or wired (veloguard-netid: kind key label security iface):
/// the key trust is stored under (the SSID, or "wired:<gateway MAC>") and a
/// name for people. Both "" offline.
fn network() -> Result<(String, String), i32> {
    let (rc, table) = cmd::get(&["/opt/veloguard/bin/veloguard-netid"]);
    must(rc)?;
    Ok(table.lines().find_map(line).unwrap_or_default())
}

fn line(l: &str) -> Option<(String, String)> {
    let f: Vec<&str> = l.split('\t').collect();
    let label = f.get(2).unwrap_or(&"");
    let what = match f[0] {
        "wifi" => format!("Wi-Fi ({label})"),
        "wired" => format!("wired network ({label})"),
        _ => return None,
    };
    Some((f.get(1).unwrap_or(&"").to_string(), what))
}

/// Is the provider carrying the traffic right now? Read as the user, no privilege:
/// Proton's tunnels are NetworkManager connections named after it. TYPE is asked
/// for first so a Wi-Fi NAMED like a provider never counts.
fn provider_up(connections: &str, provider: &str) -> bool {
    connections.lines().filter_map(|l| l.split_once(':'))
        .any(|(kind, name)| ["vpn", "wireguard", "tun"].contains(&kind) && name.to_lowercase().contains(provider))
}

fn bar_refresh() { cmd::ok(&["pkill", "-RTMIN+7", "waybar"]); }

fn vpn_off() -> Done {
    if cmd::run(&["pkexec", &vpn(), "disconnect"]) == 0 { note("VPN off")?; } else { note_err("VPN disconnect failed")?; }
    bar_refresh();
    Ok(())
}

fn tor() -> Done {
    if cmd::run(&["pkexec", &vpn(), "tor"]) == 0 { note("Tor fallback enabled") } else { note_err("Tor setup failed") }
}

fn vpn_import() -> Done { run(&[&vpn_ui(), "import"]) }

fn vpn_menu() -> Done {
    // A provider's entry toggles: "Connect: X", or "Disconnect: X" while X is up.
    let up = provider_up(&cmd::out(&["nmcli", "-t", "-f", "TYPE,NAME", "connection", "show", "--active"]), "proton");
    let proton = format!("{}: Proton VPN", if up { "Disconnect" } else { "Connect" });
    let rows = [&proton, "Import config…", "Tor fallback", "Disconnect VPN"].map(String::from);
    let Some(choice) = menu("VeloGuard VPN", &rows) else { return Ok(()) };
    match choice.as_str() {
        c if c.starts_with("Disconnect: ") => vpn_off(),
        "Connect: Proton VPN" => vpn_connect("proton", "Proton VPN"),
        "Import config…" => vpn_import(),
        "Tor fallback" => tor(),
        "Disconnect VPN" => vpn_off(),
        _ => Ok(()),
    }
}

/// A provider's own app is the easy path: sign in to it once and VeloGuard
/// connects through it from then on (menu and auto-protect alike). A WireGuard
/// profile of the same name still takes precedence — nothing changes for
/// setups that already import configs.
fn vpn_connect(name: &str, label: &str) -> Done {
    match cmd::run(&["pkexec", &vpn(), "connect", name]) {
        0 => {
            note(&format!("VPN up: {label} (now the default)"))?;
            bar_refresh();
            Ok(())
        }
        5 => { // the app is there but wants you: sign in / connect in it
            cmd::run(&[&vpn(), "app", name, "open"]);
            note(&format!("Sign in to {label} (once) — after that VeloGuard connects it for you, auto-protect included"))
        }
        2 => offer_app(name, label),
        rc => note_err(&format!("VPN failed (code {rc}) — try: veloguard-vpn status")),
    }
}

/// No app, no WireGuard config: install the official app?
fn offer_app(name: &str, label: &str) -> Done {
    let rows = [format!("Install the official {label} app (recommended)"), "Use a WireGuard config instead".into()];
    let Some(pick) = menu(label, &rows) else { return Ok(()) };
    if pick.starts_with("Install the official") {
        note(&format!("Installing the {label} app…"))?;
        if cmd::run(&["pkexec", &vpn(), "app", name, "install"]) != 0 {
            return note_err(&format!("{label} install failed (offline?) — try: veloguard-vpn app {name} install"));
        }
        cmd::run(&[&vpn(), "app", name, "open"]);
        return note(&format!("{label} installed — sign in once; then VPN ▸ Connect: {label} connects with one click"));
    }
    let url = cmd::out(&[&vpn(), "url", name]);
    if !url.is_empty() { cmd::ok(&["xdg-open", &url]); }
    note(&format!("Download a {label} WireGuard config, then VPN ▸ Import config…"))
}

fn trust_toggle() -> Done {
    let (key, _) = network()?;
    if key.is_empty() { return note("Not connected to a network"); }
    let action = if trusted(&key) { "untrust" } else { "trust" };
    match cmd::out(&["pkexec", &wifi_trust(), action]).as_str() {
        "trusted" => note("Network trusted — no auto-VPN"),
        "trusted-vpn-off" => {
            note("Network trusted — the auto-VPN is off now")?;
            bar_refresh();
            Ok(())
        }
        "untrusted" => note("Network untrusted — VPN connecting"),
        "untrusted-no-vpn" => note_err("Network untrusted — but no VPN came up (VPN… to connect or set one up)"),
        "no-id" => note_err("Can't identify this wired network (no router to recognise it by) — it stays untrusted, the VPN stays on"),
        _ => note(&format!("Network trust: {action} ({key})")),
    }
}

fn bulgarian_mode() -> Done {
    if cmd::run(&[&bgmode(), "toggle"]) == 0 { Ok(()) } else { note_err("Bulgarian Mode failed — run: veloguard-bulgarian-mode selftest") }
}

/// The first 20 lines of `veloguard status`.
fn status() -> Done {
    let (rc, all) = cmd::get(&["veloguard", "status"]);
    let mut lines: Vec<&str> = all.lines().take(20).collect();
    if rc != 0 { lines.push("guard status unavailable"); }
    note(lines.join("\n").trim_end_matches('\n'))
}

fn top_menu() -> Done {
    let (key, what) = network()?;
    let trust = if key.is_empty() {
        "Trust this network (not connected)".to_string()
    } else {
        format!("{} this {what}", if trusted(&key) { "Untrust" } else { "Trust" })
    };
    let rows = ["VPN…", &trust, "AI agent…", "Switch AI agent…", "Ask an AI agent about an error…",
                "Toggle Bulgarian Mode", "Guard status", "Power menu…"].map(String::from);
    let Some(choice) = menu("🛡 VeloGuard", &rows) else { return Ok(()) };
    match choice.as_str() {
        "VPN…" => vpn_menu(),
        "AI agent…" => run(&["veloguard-agent"]),
        "Switch AI agent…" => run(&["veloguard-agent", "pick"]),
        "Ask an AI agent about an error…" => run(&["veloguard-agent", "ask"]),
        "Toggle Bulgarian Mode" => bulgarian_mode(),
        "Guard status" => status(),
        "Power menu…" => run(&["veloguard-powermenu"]),
        c if c == trust => trust_toggle(),
        _ => Err(1),
    }
}

/// The menu's actions on their own, for front-ends that draw their own menu
/// (VeloGuard's GNOME Shell extension): the same code paths as the menu.
fn do_action(args: &[String]) -> Done {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    let usage = |line: &str| {
        eprintln!("usage: veloguard-guard-menu do {line}");
        Err(2)
    };
    match arg(0) {
        "vpn-connect" if arg(1) == "proton" => vpn_connect("proton", "Proton VPN"),
        "vpn-connect" => usage("vpn-connect proton"),
        "vpn-off" => vpn_off(),
        "vpn-import" => vpn_import(),
        "tor" => tor(),
        "trust-toggle" => trust_toggle(),
        "bgmode" => bulgarian_mode(),
        "status" => status(),
        _ => usage("vpn-connect <provider>|vpn-off|vpn-import|tor|trust-toggle|bgmode|status"),
    }
}

pub fn main(args: &[String]) -> i32 {
    let done = match args.first().map(String::as_str) {
        Some("vpn") => vpn_menu(),
        Some("do") => do_action(&args[1..]),
        _ => top_menu(),
    };
    done.err().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn network_and_tunnels_are_read() {
        assert_eq!(line("wifi\tCafe:Guest\tCafe:Guest\twpa2\twlan0"), Some(("Cafe:Guest".into(), "Wi-Fi (Cafe:Guest)".into())));
        assert_eq!(line("wired\twired:aa\tWired 1\twired\teth0"), Some(("wired:aa".into(), "wired network (Wired 1)".into())));
        assert_eq!(line("none\t\tnot connected\t\t"), None);
        assert!(provider_up("802-11-wireless:x\nwireguard:ProtonVPN CH", "proton"));
        assert!(!provider_up("802-11-wireless:proton\nvpn:work", "proton"));
    }
}
