//! veloguard-osd volume|mic|brightness up|down|mute — the media keys. They only
//! change the level: the pop-up watches the sound server itself, and for the
//! brightness a file written here.
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use crate::{cmd, util};

const SINK: &str = "@DEFAULT_AUDIO_SINK@";
const SOURCE: &str = "@DEFAULT_AUDIO_SOURCE@";

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    match (arg(0), arg(1)) {
        ("volume", "up") => {
            cmd::run(&["wpctl", "set-mute", SINK, "0"]); // turning it up means wanting to hear it
            cmd::run(&["wpctl", "set-volume", "-l", "1", SINK, "5%+"]);
        }
        ("volume", "down") => { cmd::run(&["wpctl", "set-volume", SINK, "5%-"]); }
        ("volume", "mute") => { cmd::run(&["wpctl", "set-mute", SINK, "toggle"]); }
        ("mic", "mute") => { cmd::run(&["wpctl", "set-mute", SOURCE, "toggle"]); }
        ("brightness", "up") => brightness(true),
        ("brightness", "down") => brightness(false),
        _ => {
            eprintln!("usage: veloguard-osd volume|mic|brightness up|down|mute");
            return 2;
        }
    }
    0
}

/// "name,backlight,480,50%,960" → 50; nothing on a computer without a backlight.
fn percent(line: &str) -> Option<u32> { line.split(',').nth(3)?.trim_end_matches('%').parse().ok() }

/// Never down to 0: that's a black screen on many laptops.
fn step(up: bool, now: u32) -> &'static str {
    match (up, now) { (true, ..5) => "5%", (true, _) => "5%+", (false, ..=5) => "1%", (false, _) => "5%-" }
}

fn brightness(up: bool) {
    let ctl = |set: &[&str]| percent(&cmd::out(&[&["brightnessctl", "-m", "-c", "backlight"], set].concat()));
    let Some(percent) = ctl(&[]).and_then(|now| ctl(&["s", step(up, now)])) else { return };
    let Some(runtime) = cmd::env("XDG_RUNTIME_DIR") else { return };
    let dir = Path::new(&runtime).join("veloguard");
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    let _ = util::write_atomic(&dir.join("brightness"), &format!("{percent}\n"), 0o600);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_screen_never_goes_black() {
        assert_eq!([percent("intel_backlight,backlight,480,50%,960"), percent("")], [Some(50), None]);
        let press = |up, now| match step(up, now) { "5%+" => (now + 5).min(100), "5%-" => now - 5, s => s.trim_end_matches('%').parse().unwrap() };
        assert_eq!([press(false, 10), press(false, 5), press(false, 1), press(true, 1), press(true, 5), press(true, 100)], [5, 1, 1, 5, 10, 100]);
    }
}
