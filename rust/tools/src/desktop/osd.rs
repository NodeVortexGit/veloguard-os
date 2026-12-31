//! veloguard-osd volume|mic|brightness up|down|mute — the media keys. Shows the
//! frosted pop-up near the bottom (swayosd) and changes the level; if the pop-up
//! isn't there or doesn't answer, it just changes the level (keys never go dead).
use crate::cmd;

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    let what = arg(0);
    let (popup, plain): (&[&str], &[&str]) = match (what, arg(1)) {
        ("volume", "up") => (&["--output-volume", "raise", "--max-volume", "100"], &["wpctl", "set-volume", "-l", "1", SINK, "5%+"]),
        ("volume", "down") => (&["--output-volume", "lower"], &["wpctl", "set-volume", SINK, "5%-"]),
        ("volume", "mute") => (&["--output-volume", "mute-toggle"], &["wpctl", "set-mute", SINK, "toggle"]),
        ("mic", "mute") => (&["--input-volume", "mute-toggle"], &["wpctl", "set-mute", SOURCE, "toggle"]),
        ("brightness", "up") => (&["--brightness", "raise"], &["brightnessctl", "-q", "-c", "backlight", "s", "5%+"]),
        ("brightness", "down") => (&["--brightness", "lower"], &["brightnessctl", "-q", "-c", "backlight", "s", "5%-"]),
        _ => {
            eprintln!("usage: veloguard-osd volume|mic|brightness up|down|mute");
            return 2;
        }
    };
    let there = cmd::ok(&["pgrep", "-x", "swayosd-server"]);
    if there && cmd::ok(&[&["swayosd-client"], popup].concat()) {
        return 0;
    }
    cmd::run(plain);
    if there { // running but not answering (it can lose its D-Bus name if it starts during a compositor reload): a fresh one for the next key press
        cmd::ok(&["pkill", "-x", "swayosd-server"]);
        cmd::sleep(0.3);
        cmd::detached(&["swayosd-server"]);
        return 0;
    }
    // No pop-up program (X11 desktops: i3, Xfce — swayosd is Wayland-only): show the level as a
    // notification that replaces itself (dunst / xfce4-notifyd draw the bar from the "value" hint).
    let (title, percent) = match what {
        "brightness" => ("Brightness".into(), cmd::out(&["brightnessctl", "-m", "-c", "backlight"]).split(',').nth(3).unwrap_or("").replace('%', "")),
        _ => {
            let (name, of) = if what == "mic" { ("Microphone", SOURCE) } else { ("Volume", SINK) };
            let level = cmd::out(&["wpctl", "get-volume", of]);
            let percent = level.split_whitespace().nth(1).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0) * 100.0;
            (if level.contains("MUTED") { format!("{name} (muted)") } else { name.into() }, (percent as i64).to_string())
        }
    };
    if percent.is_empty() { return 0; } // no backlight (a desktop PC)
    cmd::ok(&["notify-send", "-a", "VeloGuard", "-u", "low", "-t", "1200", "-h", &format!("int:value:{percent}"),
              "-h", "string:x-canonical-private-synchronous:veloguard-osd", "-h", "string:x-dunst-stack-tag:veloguard-osd",
              &title, &format!("{percent}%")]);
    0
}
