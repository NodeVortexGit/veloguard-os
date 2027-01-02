//! veloguard-osd volume|mic|brightness up|down|mute — the media keys. They only
//! change the level: the pop-up watches the sound server itself. The files written
//! here tell it of what it can't see there: the brightness, a volume key at either
//! end (it changes nothing and is answered all the same), a virtual microphone.
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use super::sound;
use crate::{cmd, util};

pub fn main(args: &[String]) -> i32 {
    let arg = |i: usize| args.get(i).map_or("", String::as_str);
    match (arg(0), arg(1)) {
        ("volume", key) if sound::volume_key(key) => note("volume", sound::level().0),
        ("mic", "mute") => note("mic", if sound::mic_key() { 100 } else { 0 }),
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
    if let Some(percent) = ctl(&[]).and_then(|now| ctl(&["s", step(up, now)])) { note("brightness", percent) }
}

/// For the pop-up: this key was pressed, and the level is now that.
fn note(level: &str, percent: u32) {
    let Some(runtime) = cmd::env("XDG_RUNTIME_DIR") else { return };
    let dir = Path::new(&runtime).join("veloguard");
    let _ = std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&dir);
    let _ = util::write_atomic(&dir.join(level), &format!("{percent}\n"), 0o600);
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
