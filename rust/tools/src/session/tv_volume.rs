//! veloguard-tv-volume up|down|mute — the volume keys in the TV session: change
//! it, and show it over whatever is playing (the launcher's volume bar).
use std::os::unix::process::CommandExt;
use std::process::Stdio;

use crate::cmd;

const SINK: &str = "@DEFAULT_AUDIO_SINK@";

/// "Volume: 0.45" or "Volume: 0.45 [MUTED]": the percent, and whether muted.
fn level(line: &str) -> (i64, bool) {
    let mut words = line.split_whitespace().skip(1);
    let level: f64 = words.next().and_then(|v| v.parse().ok()).unwrap_or(0.0);
    ((level * 100.0 + 0.5) as i64, words.next().is_some())
}

pub fn main(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        Some("up") => {
            cmd::run(&["wpctl", "set-mute", SINK, "0"]);
            cmd::run(&["wpctl", "set-volume", "-l", "1.0", SINK, "5%+"]);
        }
        Some("down") => { cmd::run(&["wpctl", "set-volume", SINK, "5%-"]); }
        Some("mute") => { cmd::run(&["wpctl", "set-mute", SINK, "toggle"]); }
        _ => {
            eprintln!("usage: veloguard-tv-volume up|down|mute");
            return 2;
        }
    }
    let now = cmd::out(&["wpctl", "get-volume", SINK]);
    let (percent, muted) = level(now.lines().next().unwrap_or(""));
    let mut show = super::command(&["qs", "-c", "veloguard-tv", "ipc", "call", "tv", "volume", &percent.to_string(), &muted.to_string()]);
    super::code(Err(show.stdout(Stdio::null()).stderr(Stdio::null()).exec()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_level_is_read_from_wpctl() {
        for (line, want) in [("Volume: 0.45", (45, false)), ("Volume: 0.29 [MUTED]", (29, true)), ("", (0, false))] {
            assert_eq!(super::level(line), want, "{line}");
        }
    }
}
