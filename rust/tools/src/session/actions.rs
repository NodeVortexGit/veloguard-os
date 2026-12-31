//! veloguard-session — the session actions that work differently on every
//! desktop, behind one name. The VeloGuard buttons (the bar, the quick panel,
//! the power menu, the keys) call these, so they do the same thing on Hyprland,
//! niri, COSMIC, GNOME, Xfce and i3. Its usage is below.
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;

use super::{command, hush, pipeline, silent};
use crate::{cmd, files, util};

const USAGE: &str = "\
veloguard-session — the session actions that work differently on every
desktop, behind one name. The VeloGuard buttons (the bar, the quick panel,
the power menu, the keys) call these, so they do the same thing on Hyprland,
niri, COSMIC, GNOME, Xfce and i3.

  veloguard-session de                        hyprland|niri|cosmic|gnome|xfce|i3|other
  veloguard-session logout | lock | suspend
  veloguard-session dpms on|off               screens off / on
  veloguard-session layout [next]             next keyboard layout (Japanese input on jp)
  veloguard-session screenshot [area|screen] [--file]
  veloguard-session nightlight toggle|on|off|status
  veloguard-session dnd toggle|status         do not disturb (\"true\"/\"false\")
  veloguard-session notifications [clear]     the notification list
  veloguard-session clipboard                 clipboard history
  veloguard-session bar toggle                show / hide the top bar
  veloguard-session wallpaper                 the active theme's wallpaper";

#[derive(Clone, Copy, PartialEq)]
enum De { Hyprland, Niri, Cosmic, Gnome, Xfce, I3, Other }

impl De {
    fn name(self) -> &'static str { ["hyprland", "niri", "cosmic", "gnome", "xfce", "i3", "other"][self as usize] }
}

/// By the compositor's own socket first, then by what the session says it is.
fn detect(var: impl Fn(&str) -> Option<String>) -> De {
    if var("HYPRLAND_INSTANCE_SIGNATURE").is_some() { return De::Hyprland; }
    if var("NIRI_SOCKET").is_some() { return De::Niri; }
    if var("I3SOCK").is_some() { return De::I3; }
    let said = var("XDG_CURRENT_DESKTOP").unwrap_or_default() + &var("XDG_SESSION_DESKTOP").unwrap_or_default();
    let has = |words: &[&str]| words.iter().any(|w| said.contains(w));
    if has(&["Hyprland", "hyprland"]) { De::Hyprland }
    else if has(&["niri"]) { De::Niri }
    else if has(&["COSMIC", "cosmic"]) { De::Cosmic }
    else if has(&["GNOME", "gnome"]) { De::Gnome }
    else if has(&["XFCE", "xfce"]) { De::Xfce }
    else if has(&["i3"]) { De::I3 }
    else { De::Other }
}

fn note(body: &str, title: &str) -> i32 {
    if hush(&["notify-send", "-a", "VeloGuard", "-u", "low", title, body]) != 0 {
        eprintln!("{body}");
    }
    0
}

/// Our GNOME Shell extension (veloguard@veloguardos) exports the few things
/// GNOME only lets the shell itself do: open its menus, take a screenshot.
fn gnome_call(method: &str) -> i32 {
    silent(&["gdbus", "call", "--session", "--dest", "org.gnome.Shell", "--object-path", "/io/veloguard/Shell",
             "--method", &format!("io.veloguard.Shell.{method}")])
}

fn logout(de: De) -> i32 {
    let id = cmd::env_or("XDG_SESSION_ID", "");
    let end = || cmd::run(&["loginctl", "terminate-session", &id]);
    match de {
        De::Hyprland => match hush(&["uwsm", "stop"]) { 0 => 0, _ => cmd::run(&["veloguard-hypr", "exit"]) },
        De::Niri => cmd::run(&["niri", "msg", "action", "quit", "--skip-confirmation"]),
        De::I3 => quiet_out(&["i3-msg", "exit"]),
        De::Xfce => cmd::run(&["xfce4-session-logout", "--logout", "--fast"]),
        De::Gnome => cmd::run(&["gnome-session-quit", "--logout", "--no-prompt"]),
        De::Cosmic => match hush(&["dbus-send", "--session", "--type=method_call", "--dest=com.system76.CosmicSession",
                                   "/com/system76/CosmicSession", "com.system76.CosmicSession.Exit"]) {
            0 => 0,
            _ => end(),
        },
        De::Other => end(),
    }
}

/// `argv… >/dev/null`: errors are still ours.
fn quiet_out(argv: &[&str]) -> i32 { super::status(command(argv).stdout(Stdio::null())) }

fn dpms(de: De, how: &str) -> i32 {
    if how != "on" && how != "off" {
        eprintln!("usage: veloguard-session dpms on|off");
        return 2;
    }
    match de {
        De::Hyprland => cmd::run(&["veloguard-hypr", "dpms", how]),
        De::Niri if how == "off" => cmd::run(&["niri", "msg", "action", "power-off-monitors"]),
        De::Niri => { hush(&["niri", "msg", "action", "power-on-monitors"]); 0 }
        De::I3 | De::Xfce => cmd::run(&["xset", "dpms", "force", how]),
        _ => 0, // GNOME / COSMIC blank by themselves
    }
}

/// Japanese input (fcitx5 + Mozc) is on only while the jp layout is.
fn fcitx_follow(layout: &str) {
    if cmd::have("fcitx5-remote") {
        let japanese = layout.contains("apanese") || layout.starts_with("jp");
        hush(&["fcitx5-remote", if japanese { "-o" } else { "-c" }]);
    }
}

/// As `jq -r`: a string as it is, anything else as JSON ("null" for what isn't there).
fn raw(v: &Value) -> String { v.as_str().map_or_else(|| v.to_string(), String::from) }

/// The main keyboard's layout, else the first one's.
fn hyprland_keymap(devices: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(devices) else { return String::new() };
    let Some(all) = v["keyboards"].as_array() else { return String::new() };
    let main = all.iter().find(|k| !matches!(k["main"], Value::Null | Value::Bool(false)));
    raw(&main.or(all.first()).map_or(Value::Null, |k| k["active_keymap"].clone()))
}

fn niri_keymap(layouts: &str) -> String {
    let Ok(v) = serde_json::from_str::<Value>(layouts) else { return String::new() };
    match v["current_idx"].as_u64() {
        Some(i) => raw(&v["names"][i as usize]),
        None => String::new(),
    }
}

/// The output of a command whose errors stay on our terminal.
fn output(argv: &[&str]) -> String {
    let out = command(argv).stderr(Stdio::inherit()).stdin(Stdio::inherit()).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

fn layout(de: De) -> i32 {
    let keymap = match de {
        De::Hyprland => {
            quiet_out(&["hyprctl", "switchxkblayout", "all", "next"]);
            cmd::sleep(0.1);
            hyprland_keymap(&output(&["hyprctl", "-j", "devices"]))
        }
        De::Niri => {
            cmd::run(&["niri", "msg", "action", "switch-layout", "next"]);
            cmd::sleep(0.1);
            niri_keymap(&cmd::out(&["niri", "msg", "--json", "keyboard-layouts"]))
        }
        De::Cosmic => {
            silent(&["busctl", "--user", "call", "com.system76.CosmicSettingsDaemon", "/com/system76/CosmicSettingsDaemon",
                     "com.system76.CosmicSettingsDaemon", "InputSourceSwitch"]);
            return 0;
        }
        De::Gnome => {
            if gnome_call("SwitchLayout") != 0 { note("Super+Space switches the keyboard layout", "Keyboard"); }
            return 0;
        }
        // X11: the layouts are the groups of the X keymap (localectl
        // set-x11-keymap us,bg); ISO_Next_Group moves to the next one.
        De::I3 | De::Xfce => {
            if cmd::have("xdotool") { cmd::run(&["xdotool", "key", "--clearmodifiers", "ISO_Next_Group"]); }
            return 0;
        }
        De::Other => return 0,
    };
    fcitx_follow(&keymap);
    let shown = if keymap.is_empty() { "?" } else { &keymap };
    hush(&["notify-send", "-a", "VeloGuard", "-u", "low", "-t", "1200", "-h", "string:x-canonical-private-synchronous:layout", "Keyboard", shown]);
    0
}

fn screenshot(de: De, args: &[String]) -> i32 {
    let (mut area, mut save) = (true, false);
    for a in args {
        match a.as_str() { "area" => area = true, "screen" => area = false, "--file" => save = true, _ => {} }
    }
    let pictures = format!("{}/Pictures", cmd::env_or("HOME", ""));
    let file = format!("{pictures}/Screenshot-{}.png", util::local_time(util::now(), "%F-%H%M%S"));
    cmd::run(&["mkdir", "-p", &pictures]);
    let saved = |rc: i32| if rc == 0 { note(&format!("Saved {file}"), "Screenshot") } else { rc };
    let copied = |rc: i32| if rc == 0 { note("Copied to the clipboard", "Screenshot") } else { rc };
    match de {
        De::Hyprland | De::Niri => {
            let mut grim = vec!["grim".to_string()];
            if area {
                let (rc, picked) = super::captured(&["slurp"]);
                if rc != 0 || picked.is_empty() { return 0; }
                grim.extend(["-g".into(), picked]);
            }
            grim.push(if save { file.clone() } else { "-".into() });
            if save { saved(cmd::run(&grim)) } else { copied(pipeline(vec![command(&grim), command(&["wl-copy"])])) }
        }
        De::Cosmic => cmd::run(&["cosmic-screenshot"]),
        De::Gnome => match gnome_call("Screenshot") { 0 => 0, _ => note("Press Print Screen", "Screenshot") },
        De::Xfce => {
            let kind = if area { "-r" } else { "-f" };
            if save { cmd::run(&["xfce4-screenshooter", kind, "-s", &file]) } else { cmd::run(&["xfce4-screenshooter", kind, "-c"]) }
        }
        De::I3 | De::Other => {
            let mut maim = vec!["maim"];
            if area { maim.push("-s"); }
            if save {
                maim.push(&file);
                saved(cmd::run(&maim))
            } else {
                copied(pipeline(vec![command(&maim), command(&["xclip", "-selection", "clipboard", "-t", "image/png"])]))
            }
        }
    }
}

// Night light: a fixed warm 4000 K while on.
fn flag() -> PathBuf { Path::new(&cmd::env_or("XDG_RUNTIME_DIR", "/tmp")).join("veloguard-nightlight") }

fn running(program: &str) -> bool { super::status(command(&["pgrep", "-x", program]).stdout(Stdio::null())) == 0 }

const GNOME_COLOR: &str = "org.gnome.settings-daemon.plugins.color";

fn nightlight_on(de: De) -> bool {
    match de {
        De::Hyprland => running("hyprsunset"),
        De::Niri | De::Cosmic => running("wlsunset"),
        De::Gnome => cmd::out(&["gsettings", "get", GNOME_COLOR, "night-light-enabled"]) == "true",
        _ => flag().exists(),
    }
}

fn nightlight_set(de: De, on: bool) -> i32 {
    let set = |key: &str, value: &str| cmd::run(&["gsettings", "set", GNOME_COLOR, key, value]);
    let missing = |program: &str| { note(&format!("Night light needs {program}"), "Night light"); 1 };
    match de {
        De::Hyprland if on => {
            if !running("hyprsunset") { cmd::detached(&["hyprsunset", "-t", "4000"]); }
            0
        }
        De::Hyprland => cmd::run(&["pkill", "-x", "hyprsunset"]),
        De::Niri | De::Cosmic if on => {
            if running("wlsunset") { return 0; }
            if !cmd::have("wlsunset") { return missing("wlsunset"); }
            // day and night both ~4000 K: a constant warm tint (manual times, so no
            // location is needed)
            cmd::detached(&["wlsunset", "-t", "4000", "-T", "4001", "-S", "06:00", "-s", "18:00"]);
            cmd::sleep(1.0);
            if !running("wlsunset") { note("This desktop doesn't let apps tint the screen", "Night light"); }
            0
        }
        De::Niri | De::Cosmic => cmd::run(&["pkill", "-x", "wlsunset"]),
        De::Gnome if on => {
            set("night-light-schedule-automatic", "false");
            set("night-light-schedule-from", "0.0");
            set("night-light-schedule-to", "23.99");
            set("night-light-enabled", "true")
        }
        De::Gnome => set("night-light-enabled", "false"),
        // X11: gammastep sets the colour ramps once; they stay until reset
        _ => {
            if !cmd::have("gammastep") { return missing("gammastep"); }
            if on {
                match silent(&["gammastep", "-m", "randr", "-P", "-O", "4000"]) {
                    0 => i32::from(std::fs::File::create(flag()).inspect_err(|e| eprintln!("veloguard-session: {e}")).is_err()),
                    rc => rc,
                }
            } else {
                silent(&["gammastep", "-m", "randr", "-x"]);
                let _ = std::fs::remove_file(flag());
                0
            }
        }
    }
}

fn nightlight(de: De, what: &str) -> i32 {
    match what {
        "status" => { println!("{}", nightlight_on(de)); 0 }
        "on" | "off" => nightlight_set(de, what == "on"),
        "toggle" => nightlight_set(de, !nightlight_on(de)),
        _ => 0,
    }
}

fn cosmic_dnd() -> PathBuf { util::home().join(".config/cosmic/com.system76.CosmicNotifications/v1/do_not_disturb") }

const GNOME_NOTIFICATIONS: &str = "org.gnome.desktop.notifications";

fn dnd_on(de: De) -> bool {
    match de {
        De::Hyprland | De::Niri => cmd::out(&["swaync-client", "-D"]) == "true",
        De::I3 => cmd::out(&["dunstctl", "is-paused"]) == "true",
        De::Xfce => cmd::out(&["xfconf-query", "-c", "xfce4-notifyd", "-p", "/do-not-disturb"]) == "true",
        De::Gnome => cmd::out(&["gsettings", "get", GNOME_NOTIFICATIONS, "show-banners"]) == "false",
        De::Cosmic => files::read(cosmic_dnd()).trim_end_matches('\n') == "true",
        De::Other => false,
    }
}

fn dnd(de: De, what: &str) -> i32 {
    if what == "status" {
        println!("{}", dnd_on(de));
        return 0;
    }
    let on = dnd_on(de);
    match de {
        De::Hyprland | De::Niri => quiet_out(&["swaync-client", "-d", "-sw"]),
        De::I3 => cmd::run(&["dunstctl", "set-paused", "toggle"]),
        De::Xfce => cmd::run(&["xfconf-query", "-c", "xfce4-notifyd", "-p", "/do-not-disturb", "-n", "-t", "bool", "-s", &(!on).to_string()]),
        De::Gnome => cmd::run(&["gsettings", "set", GNOME_NOTIFICATIONS, "show-banners", &on.to_string()]),
        De::Cosmic => {
            let file = cosmic_dnd();
            if let Some(dir) = file.parent() { let _ = std::fs::create_dir_all(dir); }
            match std::fs::write(&file, format!("{}\n", !on)) {
                Ok(()) => 0,
                Err(e) => { eprintln!("veloguard-session: {}: {e}", file.display()); 1 }
            }
        }
        De::Other => 0,
    }
}

/// One menu row per notification of `dunstctl history`, at most 30. Like the jq it
/// replaces, it stops at the first one it can't read.
fn history_rows(history: &str) -> Vec<String> {
    let Ok(v) = serde_json::from_str::<Value>(history) else { return Vec::new() };
    let empty = |v: &Value| matches!(v, Value::Null | Value::Bool(false));
    let field = |n: &Value, name: &str| -> Option<String> {
        if !n.is_object() && !n.is_null() { return None; }
        let f = &n[name];
        if !f.is_object() && !f.is_null() { return None; }
        Some(if empty(&f["data"]) { String::new() } else { raw(&f["data"]) })
    };
    let line = |s: String| s.replace('\n', " ");
    let row = |n: &Value| -> Option<String> {
        let body: String = line(field(n, "body")?).chars().take(70).collect();
        Some(format!("{} — {body}  · {}  [{}]", line(field(n, "summary")?), line(field(n, "appname")?), field(n, "id")?))
    };
    v["data"][0].as_array().into_iter().flatten().take(30).map_while(row).collect()
}

/// The digits in a row's last [brackets].
fn id_of(row: &str) -> &str {
    let id = row.strip_suffix(']').and_then(|r| r.rsplit_once('[')).map_or("", |(_, id)| id);
    if id.bytes().all(|c| c.is_ascii_digit()) { id } else { "" }
}

/// dunst keeps a history but has no window for it: show it as a menu.
fn dunst_history(de: De) -> i32 {
    let mut rows = history_rows(&cmd::out(&["dunstctl", "history"]));
    rows.push("Clear all".into());
    rows.push(format!("Do not disturb: {}", if dnd_on(de) { "on" } else { "off" }));
    let Some(pick) = cmd::menu("Notifications", &rows, 560, 420) else { return 0 };
    if pick == "Clear all" { cmd::run(&["dunstctl", "history-clear"]) }
    else if pick.starts_with("Do not disturb:") { dnd(de, "toggle") }
    else if pick.contains('[') && pick.ends_with(']') { cmd::run(&["dunstctl", "history-pop", id_of(&pick)]) }
    else { 0 }
}

fn notifications(de: De, what: &str) -> i32 {
    match de {
        De::Hyprland | De::Niri => cmd::run(&["swaync-client", if what == "clear" { "-C" } else { "-t" }, "-sw"]),
        De::I3 if what == "clear" => cmd::run(&["dunstctl", "close-all"]),
        De::I3 => dunst_history(de),
        De::Gnome => gnome_call("ShowNotifications"),
        De::Xfce => {
            let _ = command(&["xfce4-notifyd-config"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
            0
        }
        De::Cosmic => note("Your notifications are under the bell in the dock", "Notifications"),
        De::Other => 0,
    }
}

fn clipboard(de: De) -> i32 {
    match de {
        De::Hyprland | De::Niri | De::Cosmic => pipeline(vec![
            command(&["cliphist", "list"]),
            command(&["veloguard-dmenu", "-p", "Clipboard", "--width", "560", "--height", "420"]),
            command(&["cliphist", "decode"]),
            command(&["wl-copy"]),
        ]),
        De::Xfce => match silent(&["xfce4-clipman-history"]) { 0 => 0, _ => note("Clipboard history needs the Clipman plugin", "Clipboard") },
        _ => note("No clipboard history on this desktop", "Clipboard"),
    }
}

fn bar(de: De) -> i32 {
    match de {
        De::Hyprland | De::Niri | De::Cosmic => cmd::run(&["pkill", "-SIGUSR1", "-x", "waybar"]),
        De::I3 => quiet_out(&["polybar-msg", "cmd", "toggle"]),
        _ => 0,
    }
}

fn readable(path: &str) -> bool {
    // SAFETY: a NUL-terminated string that lives over the call
    std::ffi::CString::new(path).is_ok_and(|p| unsafe { libc::access(p.as_ptr(), libc::R_OK) == 0 })
}

/// xfdesktop keys the wallpaper by output name (monitorVirtual-1,
/// monitoreDP-1, …): every output there is now, and any key it has.
fn xfce_wallpaper(bg: &str) -> i32 {
    let set = |key: &str, rest: &[&str]| cmd::run(&[&["xfconf-query", "-c", "xfce4-desktop", "-p", key], rest].concat());
    for monitor in cmd::out(&["xrandr", "--listmonitors"]).lines().skip(1).filter_map(|l| l.split_whitespace().last()) {
        let at = format!("/backdrop/screen0/monitor{monitor}/workspace0");
        set(&format!("{at}/last-image"), &["-n", "-t", "string", "-s", bg]);
        set(&format!("{at}/image-style"), &["-n", "-t", "int", "-s", "5"]);
    }
    let keys = cmd::out(&["xfconf-query", "-c", "xfce4-desktop", "-l"]);
    let images = keys.lines().filter(|l| l.ends_with("/last-image")).flat_map(str::split_whitespace);
    images.fold(0, |_, key| set(key, &["-s", bg]))
}

fn cosmic_wallpaper(bg: &str) -> i32 {
    let dir = util::home().join(".config/cosmic/com.system76.CosmicBackground/v1");
    let all = format!("(\n    output: \"all\",\n    source: Path(\"{bg}\"),\n    filter_by_theme: false,\n    rotation_frequency: 300,\n    \
                       filter_method: Lanczos,\n    scaling_mode: Zoom,\n    sampling_method: Alphanumeric,\n)\n");
    let written = std::fs::create_dir_all(&dir).and_then(|()| {
        let first = std::fs::write(dir.join("all"), all);
        std::fs::write(dir.join("same-on-all"), "true\n").and(first)
    });
    if let Err(e) = written { eprintln!("veloguard-session: {}: {e}", dir.display()); return 1; }
    0
}

fn wallpaper(de: De) -> i32 {
    let bg = cmd::out(&["veloguard-theme", "background"]);
    if !readable(&bg) { return 0; }
    match de {
        De::Hyprland | De::Niri => {
            hush(&["pkill", "-x", "swaybg"]);
            cmd::detached(&["swaybg", "-i", &bg, "-m", "fill"]);
            0
        }
        De::I3 => cmd::run(&["feh", "--no-fehbg", "--bg-fill", &bg]),
        De::Xfce => xfce_wallpaper(&bg),
        De::Gnome => {
            let uri = format!("file://{bg}");
            cmd::run(&["gsettings", "set", "org.gnome.desktop.background", "picture-uri", &uri]);
            cmd::run(&["gsettings", "set", "org.gnome.desktop.background", "picture-uri-dark", &uri])
        }
        De::Cosmic => cosmic_wallpaper(&bg),
        De::Other => 0,
    }
}

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map(String::as_str).filter(|a| !a.is_empty());
    let de = detect(cmd::env);
    match arg(0).unwrap_or("") {
        "de" => { println!("{}", de.name()); 0 }
        "logout" => logout(de),
        "lock" => cmd::run(&["loginctl", "lock-session"]), // every desktop here locks on logind's Lock signal
        "suspend" => cmd::run(&["systemctl", "suspend"]),
        "dpms" => dpms(de, arg(1).unwrap_or("")),
        "layout" => layout(de),
        "screenshot" => screenshot(de, &args[1..]),
        "nightlight" => nightlight(de, arg(1).unwrap_or("toggle")),
        "dnd" => dnd(de, arg(1).unwrap_or("toggle")),
        "notifications" => notifications(de, arg(1).unwrap_or("")),
        "clipboard" => clipboard(de),
        "bar" => bar(de),
        "wallpaper" => wallpaper(de),
        _ => { eprintln!("{USAGE}"); 2 }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_socket_says_more_than_the_name() {
        let de = |set: &[(&str, &str)]| detect(|k| set.iter().find(|s| s.0 == k).map(|s| s.1.into())).name();
        assert_eq!(de(&[("NIRI_SOCKET", "s"), ("XDG_CURRENT_DESKTOP", "GNOME")]), "niri");
        assert_eq!(de(&[("XDG_CURRENT_DESKTOP", "ubuntu:GNOME")]), "gnome");
        assert_eq!(de(&[("XDG_SESSION_DESKTOP", "xfce")]), "xfce");
        assert_eq!(de(&[("XDG_CURRENT_DESKTOP", "KDE")]), "other");
    }

    #[test]
    fn layouts_and_notifications_are_read() {
        assert_eq!(hyprland_keymap(r#"{"keyboards":[{"active_keymap":"A"},{"main":true,"active_keymap":"B"}]}"#), "B");
        assert_eq!(hyprland_keymap(r#"{"keyboards":[]}"#), "null");
        assert_eq!(niri_keymap(r#"{"names":["us","bg"],"current_idx":1}"#), "bg");
        let rows = history_rows(r#"{"data":[[{"summary":{"data":"a\nb"},"id":{"data":7},"appname":{"data":"x"}}, 3]]}"#);
        assert_eq!(rows, ["a b —   · x  [7]"]);
        assert_eq!([id_of(&rows[0]), id_of("[x]"), id_of("none")], ["7", "", ""]);
    }
}
