//! veloguard-bar — the VeloGuard bar's status buttons for bars that aren't
//! Waybar: polybar (i3) and the Xfce panel's Generic Monitor. Same sources,
//! same colours as the Waybar modules, so every desktop shows the same buttons.
//!
//!   veloguard-bar MODULE [--polybar | --genmon | --plain]
//!
//!   guard          VPN / network trust / staged update / root grant (veloguard-waybar-guard)
//!   ai-usage       AI plan usage (veloguard-ai-usage --waybar)
//!   bluetooth      on / off / connected devices
//!   network        Wi-Fi signal, wired, or disconnected
//!   power-profile  power-profiles-daemon's profile
//!   backlight      screen brightness
//!   notifications  the bell: dunst's count / do not disturb (i3)
//!   veloguard | voice | quickpanel | power   the plain buttons (genmon only)
//!   panel-state    everything at once as JSON (Clean Config's quick panel)
//!   anchor         where the bar is, for the "Hey Guard" card that hangs from
//!                  it: {"edge": "top", "offset": 0, "start": 0} (VoicePopup.qml)
//!
//! --genmon output carries its own click command; polybar's clicks are in the
//! polybar config. Everything shown is escaped for the bar's markup: the guard's
//! tooltip carries the Wi-Fi's name, which whoever runs the access point picks —
//! unescaped, a name like "</tool><txtclick>…" would plant a click command.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::{Map, Value, json};

use crate::util::{dumps, home, html_escape, html_unescape, output, run_for, which};

fn run(argv: &[&str]) -> String {
    run_for(argv, Duration::from_secs(8))
}

/// The theme's colours (waybar.css's @define-color #rrggbb), over the defaults.
fn colors() -> HashMap<String, String> {
    let mut c: HashMap<String, String> = [
        ("foreground", "#d8dcea"), ("accent", "#3b5bd9"), ("accent2", "#6b9bff"), ("muted", "#6a7290"),
        ("ok", "#7ee0a8"), ("warn", "#f2c66d"), ("alert", "#f26d7d"), ("solid", "#0a0a12"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let css = std::fs::read_to_string(home().join(".config/veloguard/current/waybar.css")).unwrap_or_default();
    for def in css.split("@define-color").skip(1) {
        let mut words = def.split(';').next().unwrap_or("").split_whitespace();
        if let (Some(name), Some(v), None) = (words.next(), words.next(), words.next())
            && v.len() == 7
            && v.starts_with('#')
            && v[1..].bytes().all(|b| b.is_ascii_hexdigit())
        {
            c.insert(name.into(), v.into());
        }
    }
    c
}

fn waybar_json(argv: &[&str]) -> Value {
    serde_json::from_str(&run_for(argv, Duration::from_secs(20))).ok().filter(Value::is_object).unwrap_or_else(|| json!({}))
}

fn text(v: &Value, k: &str, otherwise: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or(otherwise).to_string()
}

fn classes(v: &Value) -> Vec<String> {
    match v.get("class") {
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        Some(Value::String(s)) => vec![s.clone()],
        _ => vec![],
    }
}

/// Pango markup (the Waybar tooltips) → plain text.
fn plain_text(markup: &str) -> String {
    let (mut out, mut rest) = (String::new(), markup);
    while let Some(i) = rest.find('<') {
        out.push_str(&rest[..i]);
        match rest[i..].find('>').filter(|j| *j > 1) {
            Some(j) => rest = &rest[i + j + 1..],
            None => {
                out.push('<');
                rest = &rest[i + 1..];
            }
        }
    }
    out.push_str(rest);
    html_unescape(&out)
}

// ── the modules ───────────────────────────────────────────────────────────────
#[derive(Default)]
struct Button {
    text: String,
    color: Option<&'static str>,
    tip: String,
    click: &'static str,
}

fn button(text: impl Into<String>, color: Option<&'static str>, tip: impl Into<String>, click: &'static str) -> Button {
    Button { text: text.into(), color, tip: tip.into(), click }
}

fn guard() -> Button {
    let d = waybar_json(&["veloguard-waybar-guard"]);
    let color = match text(&d, "class", "ok").as_str() {
        "vpn-up" => Some("ok"),
        "untrusted" | "update" => Some("warn"),
        "alert" | "grant" => Some("alert"),
        _ => None,
    };
    button(text(&d, "text", "\u{1f6e1}"), color, plain_text(&text(&d, "tooltip", "")), "veloguard-guard-menu")
}

const ROBOT: &str = "\u{f06a9}";

fn agent_name(cls: &[String]) -> Option<&'static str> {
    cls.iter().find_map(|c| match c.as_str() {
        "claude-code" => Some("Claude"),
        "codex" => Some("Codex"),
        "kimi" => Some("Kimi"),
        _ => None,
    })
}

fn ai_usage() -> Button {
    let d = waybar_json(&["veloguard-ai-usage", "--waybar"]);
    let cls = classes(&d);
    let mut t = text(&d, "text", ROBOT);
    if let Some(a) = agent_name(&cls) {
        t = format!("{ROBOT} {a} {t}"); // Waybar draws the logo; here, the name
    }
    let has = |c: &str| cls.iter().any(|x| x == c);
    let color = if has("high") { "warn" } else if has("idle") { "muted" } else { "accent2" };
    button(t, Some(color), plain_text(&text(&d, "tooltip", "")), "veloguard-quickpanel --usage")
}

fn bluetooth() -> Button {
    if which("bluetoothctl").is_none() {
        return Button::default();
    }
    let show = run(&["bluetoothctl", "show"]);
    if !show.contains("Controller") {
        return Button::default(); // no adapter: no button
    }
    if !show.contains("Powered: yes") {
        return button("\u{f00b2}", Some("muted"), "Bluetooth off — click to turn it on", "veloguard-bt-menu");
    }
    let devices = run(&["bluetoothctl", "devices", "Connected"]);
    let names: Vec<&str> = devices.lines().filter_map(|l| l.strip_prefix("Device ")?.split_once(' ')).map(|(_, n)| n).collect();
    if names.is_empty() {
        return button("\u{f00af}", None, "Bluetooth on — click for your devices", "veloguard-bt-menu");
    }
    button(format!("\u{f00b1} {}", names.len()), Some("accent2"), format!("Connected: {}", names.join(", ")), "veloguard-bt-menu")
}

fn network() -> Button {
    let rows = run(&["nmcli", "-t", "-f", "TYPE,STATE,CONNECTION", "device"]);
    if let Some(wifi) = rows.lines().find(|l| l.starts_with("wifi:connected")) {
        let signal: u32 = run(&["nmcli", "-t", "-f", "IN-USE,SIGNAL,SSID", "device", "wifi"])
            .lines()
            .find_map(|l| l.strip_prefix("*:"))
            .and_then(|l| l.split(':').next()?.parse().ok())
            .unwrap_or(0);
        let icon = match signal {
            76.. => "\u{f0928}",
            51.. => "\u{f0925}",
            26.. => "\u{f0922}",
            _ => "\u{f091f}",
        };
        let name = wifi.splitn(3, ':').nth(2).unwrap_or("Wi-Fi");
        return button(icon, None, format!("{name} · {signal}%\nClick: Wi-Fi networks"), "veloguard-wifi-menu");
    }
    if rows.lines().any(|l| l.starts_with("ethernet:connected")) {
        return button("\u{f0002}", None, "Wired\nClick: Wi-Fi networks", "veloguard-wifi-menu");
    }
    button("\u{f092e}", Some("muted"), "Disconnected — click for Wi-Fi networks", "veloguard-wifi-menu")
}

fn power_profile() -> Button {
    if which("powerprofilesctl").is_none() {
        return Button::default();
    }
    let out = run(&["powerprofilesctl", "get"]);
    let p = out.trim();
    if p.is_empty() {
        return Button::default();
    }
    let (icon, color) = match p {
        "performance" => ("\u{f04c5}", Some("warn")),
        "power-saver" => ("\u{f0f86}", Some("ok")),
        _ => ("\u{f0f85}", None),
    };
    button(icon, color, format!("Power profile: {p} — click for the next"), "veloguard-bar --next-profile")
}

fn backlight() -> Button {
    let out = run(&["brightnessctl", "-m", "-c", "backlight"]);
    let Some(pct) = out.trim().split(',').nth(3).map(|p| p.trim_end_matches('%').parse::<u32>().unwrap_or(0)) else {
        return Button::default(); // no backlight (desktop PC, VM)
    };
    let icon = if pct < 34 { "\u{f00de}" } else if pct < 67 { "\u{f00df}" } else { "\u{f00e0}" };
    button(format!("{icon} {pct}%"), None, format!("Brightness {pct}% — scroll to change"), "")
}

fn notifications() -> Button {
    if which("dunstctl").is_none() {
        return Button::default();
    }
    let paused = run(&["dunstctl", "is-paused"]).trim() == "true";
    let n: u32 = run(&["dunstctl", "count", "history"]).trim().parse().unwrap_or(0);
    if paused {
        return button(if n > 0 { "\u{f009b}" } else { "\u{f0a91}" }, Some("muted"), "Do not disturb is on — right-click to turn it off", "");
    }
    button(if n > 0 { "\u{f009a}" } else { "\u{f009c}" }, None, format!("{n} notification(s) — click for the list"), "")
}

fn module(name: &str) -> Option<Button> {
    Some(match name {
        "guard" => guard(),
        "ai-usage" => ai_usage(),
        "bluetooth" => bluetooth(),
        "network" => network(),
        "power-profile" => power_profile(),
        "backlight" => backlight(),
        "notifications" => notifications(),
        "veloguard" => button("\u{f0483}", Some("accent2"), "VeloGuard — the guard menu", "veloguard-guard-menu"),
        // no tooltip: the card comes out right under this button, and a tooltip
        // (the pointer is still on it after the click) would sit on the card
        "voice" => button("\u{f036c}", None, "", "veloguard-voice toggle"),
        "quickpanel" => button("\u{f0493}", None, "Quick panel", "veloguard-quickpanel"),
        "power" => button("\u{f0425}", None, "Power menu", "veloguard-powermenu"),
        _ => return None,
    })
}

/// One JSON object for a quick panel that isn't VeloGuard's own (Clean
/// Config's island): VPN up?, this network trusted?, the guard's state, the
/// AI plan usage text.
fn panel_state() -> i32 {
    let g = waybar_json(&["veloguard-waybar-guard"]);
    let vpn = output(&["veloguard-vpn", "active"], Duration::from_secs(20)).is_some_and(|(code, _)| code == 0);
    let id = run(&["/opt/veloguard/bin/veloguard-netid"]);
    let f: Vec<&str> = id.trim_end_matches('\n').split('\t').collect();
    let (key, label) = match f[..] {
        ["wifi" | "wired", key, label, ..] => (key, label),
        _ => ("", ""),
    };
    let trusted = !key.is_empty()
        && std::fs::read_to_string("/var/lib/veloguard/trusted-ssids").is_ok_and(|t| t.split('\n').any(|l| l == key));
    let u = waybar_json(&["veloguard-ai-usage", "--waybar"]);
    let cls = classes(&u);
    let mut usage = text(&u, "text", "");
    if let Some(a) = agent_name(&cls) {
        usage = format!("{a} {usage}");
    }
    println!("{}", dumps(&json!({
        "vpn": vpn, "network": label, "onNetwork": !key.is_empty(), "trusted": trusted,
        "guardText": text(&g, "text", "\u{1f6e1}"), "guardClass": text(&g, "class", "ok"),
        "usage": usage.replace(ROBOT, "").trim(), "usageHigh": cls.iter().any(|c| c == "high"),
    })));
    0
}

// ── where the bar is: the "Hey Guard" card hangs from it ──────────────────────
const EDGES: [&str; 4] = ["top", "bottom", "left", "right"]; // the order a tie goes: VeloGuard's bars are on top

fn inner(edge: &str) -> &'static str {
    match edge {
        "top" => "bottom",
        "bottom" => "top",
        "left" => "right",
        _ => "left",
    }
}

type Anchor = (String, i64, i64);

/// Waybar's config: JSON with // and /* */ comments (and trailing commas).
fn jsonc(text: &str) -> Option<Value> {
    let c: Vec<char> = text.chars().collect();
    let (mut out, mut i) = (String::with_capacity(text.len()), 0);
    let mut comma: Option<usize> = None; // the last ',' if only space came since
    while i < c.len() {
        match (c[i], c.get(i + 1)) {
            ('"', _) => {
                let from = i;
                i += 1;
                while i < c.len() && c[i] != '"' {
                    i += if c[i] == '\\' { 2 } else { 1 };
                }
                i = (i + 1).min(c.len());
                out.extend(&c[from..i]);
                comma = None;
            }
            ('/', Some('/')) => while i < c.len() && c[i] != '\n' { i += 1 },
            ('/', Some('*')) => {
                i += 2;
                while i < c.len() && !(c[i] == '*' && c.get(i + 1) == Some(&'/')) { i += 1 }
                i += 2;
            }
            (ch, _) => {
                if matches!(ch, '}' | ']') && let Some(at) = comma {
                    out.replace_range(at..at + 1, " ");
                }
                if ch == ',' {
                    comma = Some(out.len());
                } else if !ch.is_whitespace() {
                    comma = None;
                }
                out.push(ch);
                i += 1;
            }
        }
    }
    serde_json::from_str(&out).ok()
}

/// `~` and $NAME / ${NAME} in a config's paths.
fn expand(p: &str) -> String {
    let p = match p.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => format!("{}{rest}", home().display()),
        _ => p.to_string(),
    };
    let (mut out, mut rest) = (String::new(), p.as_str());
    while let Some(i) = rest.find('$') {
        out.push_str(&rest[..i]);
        rest = &rest[i + 1..];
        let (name, used) = match rest.strip_prefix('{').and_then(|r| r.find('}').map(|e| (&r[..e], e + 2))) {
            Some(n) => n,
            None => {
                let e = rest.find(|c: char| !c.is_ascii_alphanumeric() && c != '_').unwrap_or(rest.len());
                (&rest[..e], e)
            }
        };
        match std::env::var(name) {
            Ok(v) if !name.is_empty() => out.push_str(&v),
            _ => { out.push('$'); out.push_str(&rest[..used]); }
        }
        rest = &rest[used..];
    }
    out + rest
}

/// The config the running Waybar was started with (-c), else the one Waybar
/// picks by itself.
fn waybar_config() -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    // SAFETY: getuid cannot fail
    let uid = unsafe { libc::getuid() };
    let mut pids: Vec<u32> = std::fs::read_dir("/proc").ok()?.flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    pids.sort_unstable();
    for pid in pids {
        let p = PathBuf::from(format!("/proc/{pid}"));
        let ours = std::fs::metadata(&p).is_ok_and(|m| m.uid() == uid);
        if !ours || std::fs::read_to_string(p.join("comm")).map_or(true, |c| c.trim() != "waybar") {
            continue;
        }
        let (Ok(cmd), Ok(cwd)) = (std::fs::read(p.join("cmdline")), std::fs::read_link(p.join("cwd"))) else { continue };
        let argv: Vec<String> = cmd.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).into_owned()).collect();
        for (k, a) in argv.iter().enumerate().skip(1) {
            let path = if a == "-c" || a == "--config" { argv.get(k + 1).map(String::as_str) } else { a.strip_prefix("--config=") };
            if let Some(path) = path.filter(|p| !p.is_empty()) {
                return Some(cwd.join(expand(path)));
            }
        }
        break; // started without -c: Waybar's own pick
    }
    let own = home().join(".config");
    let xdg = std::env::var_os("XDG_CONFIG_HOME").filter(|x| !x.is_empty()).map(PathBuf::from).unwrap_or_else(|| own.clone());
    [xdg, own, PathBuf::from("/etc/xdg")]
        .iter()
        .flat_map(|d| ["config", "config.jsonc"].map(|n| d.join("waybar").join(n)))
        .find(|p| p.is_file())
}

/// The bar's settings as Waybar merges them: the file's own keys, then its
/// includes' (in order) for whatever it leaves out.
fn waybar_settings(path: &Path, depth: usize) -> Map<String, Value> {
    let conf = std::fs::read_to_string(path).ok().and_then(|t| jsonc(&t));
    let mut merged = match conf {
        Some(Value::Object(o)) => o,
        // several bars: the first
        Some(Value::Array(a)) => a.into_iter().find_map(|b| if let Value::Object(o) = b { Some(o) } else { None }).unwrap_or_default(),
        _ => return Map::new(),
    };
    let includes: Vec<String> = match merged.get("include") {
        Some(Value::String(s)) => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(Value::as_str).map(str::to_string).collect(),
        _ => vec![],
    };
    for p in includes.iter().filter(|_| depth < 8) {
        for (k, v) in waybar_settings(&path.parent().unwrap_or(Path::new("/")).join(expand(p)), depth + 1) {
            merged.entry(k).or_insert(v);
        }
    }
    merged
}

/// Waybar's "margin" ("T R B L", CSS-style; or one number) and margin-*.
fn margins(conf: &Map<String, Value>) -> HashMap<&'static str, i64> {
    let v: Vec<i64> = match conf.get("margin") {
        Some(Value::Number(n)) => n.as_i64().into_iter().collect(),
        Some(Value::String(s)) => {
            // every whole number in it, sign included
            let (mut out, mut cur) = (vec![], String::new());
            for c in s.chars().chain([' ']) {
                if c.is_ascii_digit() || (c == '-' && cur.is_empty()) {
                    cur.push(c);
                } else {
                    out.extend(cur.parse::<i64>());
                    cur.clear();
                }
            }
            out
        }
        _ => vec![],
    };
    let [t, r, b, l] = match v[..] {
        [a] => [a; 4],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => [0; 4],
    };
    let mut m = HashMap::from([("top", t), ("right", r), ("bottom", b), ("left", l)]);
    for (side, val) in &mut m {
        if let Some(n) = conf.get(&format!("margin-{side}")).and_then(Value::as_i64) {
            *val = n;
        }
    }
    m
}

/// Wayland: the compositor already puts the card past the bar's exclusive
/// zone — less a floating bar's inner margin; plus the bar itself when it
/// reserves no space.
fn anchor_waybar() -> Anchor {
    let conf = waybar_config().map(|p| waybar_settings(&p, 0)).unwrap_or_default();
    let edge = conf.get("position").and_then(Value::as_str).filter(|e| EDGES.contains(e)).unwrap_or("top").to_string();
    let m = margins(&conf);
    let upright = edge == "left" || edge == "right";
    let offset = if conf.get("exclusive") == Some(&Value::Bool(false)) {
        let size = conf.get(if upright { "width" } else { "height" }).and_then(Value::as_i64).filter(|s| *s > 0);
        m[edge.as_str()] + size.unwrap_or(30)
    } else {
        -m[inner(&edge)]
    };
    (edge, offset, if upright { m["top"] } else { m["left"] })
}

/// x, y, width, height
type Rect = [i64; 4];

/// The edge of `screen` something is docked against (the bar), and how thick
/// it is: what `area` (the screen less the docks) leaves out.
fn inset(screen: Rect, area: Rect) -> Option<Anchor> {
    let gaps = [area[1] - screen[1], screen[1] + screen[3] - area[1] - area[3],
                area[0] - screen[0], screen[0] + screen[2] - area[0] - area[2]];
    EDGES.iter().zip(gaps).find(|(_, g)| *g > 0).map(|(e, g)| (e.to_string(), g, 0))
}

/// i3: polybar is a dock — the focused workspace's rect is its output's less the bar.
fn anchor_i3() -> Option<Anchor> {
    let ask = |what: &str| serde_json::from_str::<Value>(&run_for(&["i3-msg", "-t", what], Duration::from_secs(3))).ok();
    let (spaces, outputs) = (ask("get_workspaces")?, ask("get_outputs")?);
    let ws = spaces.as_array()?.iter().find(|w| w.get("focused") == Some(&Value::Bool(true)))?;
    let out = outputs.as_array()?.iter().find(|o| o.get("name") == ws.get("output"))?;
    let rect = |v: &Value| -> Option<Rect> {
        let r = v.get("rect")?;
        Some([r.get("x")?.as_i64()?, r.get("y")?.as_i64()?, r.get("width")?.as_i64()?, r.get("height")?.as_i64()?])
    };
    inset(rect(out)?, rect(ws)?)
}

/// Any other X11 desktop (Xfce): the root window's _NET_WORKAREA — the screen
/// less the panels' struts.
fn anchor_x11() -> Option<Anchor> {
    let (screen, area) = crate::x11::work_area()?;
    inset(screen, area)
}

/// Where the card's window goes (VoicePopup.qml): the screen edge the bar is
/// on, how far from that edge (past the bar where the desktop doesn't do that
/// itself), and how far along it the bar starts.
fn anchor() -> i32 {
    let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    let got = if set("WAYLAND_DISPLAY") {
        Some(anchor_waybar())
    } else if set("I3SOCK") {
        anchor_i3()
    } else if set("DISPLAY") {
        anchor_x11()
    } else {
        None
    };
    // never worse than the bar's top-left corner
    let (edge, offset, start) = got.unwrap_or_else(|| ("top".into(), 0, 0));
    println!("{}", dumps(&json!({ "edge": edge, "offset": offset, "start": start })));
    0
}

fn next_profile() -> i32 {
    let listed = run(&["powerprofilesctl", "list"]);
    let mut order: Vec<&str> = ["power-saver", "balanced", "performance"].into_iter().filter(|p| listed.contains(&format!("{p}:"))).collect();
    if order.is_empty() {
        order = vec!["power-saver", "balanced", "performance"];
    }
    let cur = run(&["powerprofilesctl", "get"]);
    let next = order.iter().position(|p| *p == cur.trim()).map_or("balanced", |i| order[(i + 1) % order.len()]);
    run(&["powerprofilesctl", "set", next]);
    0
}

/// Only our own short texts reach polybar (no tooltips there): no outside text
/// can smuggle a %{…} action tag in. Strip it anyway — until none is left: one
/// pass turns "%%{{A1:…" back into a tag.
fn polybar(b: &Button, colors: &HashMap<String, String>) -> String {
    let mut t = b.text.clone();
    while t.contains("%{") {
        t = t.replace("%{", "");
    }
    // The guard's shield as polybar's own font glyph (Nerd Font), not the emoji:
    // polybar has it only in its colour-emoji font, which can't take the state
    // colour (amber untrusted, green VPN, red alert) and on a real Xorg wasn't
    // drawn at all — the guard button was missing.
    t = t.replace('\u{1f6e1}', "\u{f0483}");
    match b.color {
        Some(c) if !t.is_empty() => format!("%{{F{}}}{t}%{{F-}}", colors[c]),
        _ => t,
    }
}

fn genmon(b: &Button, colors: &HashMap<String, String>) -> String {
    let mut t = html_escape(&b.text);
    if let Some(c) = b.color.filter(|_| !t.is_empty()) {
        t = format!("<span foreground='{}'>{t}</span>", colors[c]);
    }
    let mut out = format!("<txt>{}</txt>", if t.is_empty() { " " } else { &t });
    if !b.tip.is_empty() {
        out += &format!("<tool>{}</tool>", html_escape(&b.tip));
    }
    if !b.click.is_empty() {
        out += &format!("<txtclick>{}</txtclick>", b.click);
    }
    out
}

pub fn main(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("--next-profile") => return next_profile(),
        Some("panel-state") => return panel_state(),
        Some("anchor") => return anchor(),
        _ => {}
    }
    let Some(b) = args.first().and_then(|n| module(n)) else {
        eprintln!("  veloguard-bar MODULE [--polybar | --genmon | --plain]\n\n  guard ai-usage bluetooth network power-profile backlight notifications\n  veloguard voice quickpanel power (genmon) · panel-state · anchor");
        return 2;
    };
    let form = args[1..].iter().map(String::as_str).find(|a| matches!(*a, "--polybar" | "--genmon" | "--plain"));
    println!("{}", match form {
        Some("--polybar") => polybar(&b, &colors()),
        Some("--genmon") => genmon(&b, &colors()),
        _ => b.text,
    });
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_waybar_config_with_comments() {
        let v = jsonc("// bars\n{ \"position\": \"bottom\", /* x */ \"a\": \"// not, a comment ,}\", \"m\": [1, 2, ], }").unwrap();
        assert_eq!(v, json!({ "position": "bottom", "a": "// not, a comment ,}", "m": [1, 2] }));
        assert!(jsonc("{ oops").is_none());
    }

    #[test]
    fn the_persons_own_definition_wins_over_the_shared_one() {
        let d = std::env::temp_dir().join(format!("vg-bar-{}", std::process::id()));
        std::fs::create_dir_all(d.join("share")).unwrap();
        let put = |n: &str, t: &str| std::fs::write(d.join(n), t).unwrap();
        put("share/modules.jsonc", r#"{ "custom/voice": { "format": "shared" }, "clock": { "a": 1 } }"#);
        put("config.jsonc", r#"{ "position": "bottom", "custom/voice": { "format": "X" }, /* mine */ }"#);
        put("niri.jsonc", r#"{ "include": ["config.jsonc", "share/modules.jsonc", "missing.jsonc"], "modules-left": ["custom/voice"] }"#);
        let got = waybar_settings(&d.join("niri.jsonc"), 0);
        std::fs::remove_dir_all(&d).unwrap();
        assert_eq!(got["position"], json!("bottom"));
        assert_eq!(got["custom/voice"], json!({ "format": "X" })); // (Waybar merges deeper; the key is ours)
        assert_eq!(got["clock"], json!({ "a": 1 }));
    }

    #[test]
    fn margins_the_css_way() {
        let m = |v: Value| { let c = v.as_object().unwrap().clone(); let m = margins(&c); [m["top"], m["right"], m["bottom"], m["left"]] };
        assert_eq!(m(json!({ "margin": 5 })), [5, 5, 5, 5]);
        assert_eq!(m(json!({ "margin": "1 2" })), [1, 2, 1, 2]);
        assert_eq!(m(json!({ "margin": "1 2 3", "margin-left": 9 })), [1, 2, 3, 9]);
        assert_eq!(m(json!({ "margin": "-4 0 0 0" })), [-4, 0, 0, 0]);
    }

    #[test]
    fn outside_text_plants_no_action() {
        let c = colors();
        let b = button("%%{{A1:evil:}x</txt>", Some("ok"), "a</tool><txtclick>evil</txtclick>", "veloguard-guard-menu");
        assert!(!polybar(&b, &c)[4..].starts_with("%{A1") && !polybar(&b, &c).contains("%{A"));
        assert_eq!(genmon(&b, &c).matches("<txtclick>").count(), 1);
    }

    #[test]
    fn the_edge_a_dock_takes() {
        assert_eq!(inset([0, 0, 1920, 1080], [0, 30, 1920, 1050]), Some(("top".into(), 30, 0)));
        assert_eq!(inset([1920, 0, 1920, 1080], [1960, 0, 1880, 1080]), Some(("left".into(), 40, 0)));
        assert_eq!(inset([0, 0, 800, 600], [0, 0, 800, 600]), None);
    }

    #[test]
    fn markup_to_plain() {
        assert_eq!(plain_text("<b>Wi-Fi</b> &lt;caf&#233;&gt; 3 < 4"), "Wi-Fi <café> 3 < 4");
    }
}
