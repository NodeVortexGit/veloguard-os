//! veloguard-tv-volume up|down|mute — the volume keys in the TV session: change
//! it, and show it over whatever is playing (the launcher's volume bar).
use std::os::unix::process::CommandExt;
use std::process::Stdio;

use crate::desktop::sound;

pub fn main(args: &[String]) -> i32 {
    if !args.first().is_some_and(|key| sound::volume_key(key)) {
        eprintln!("usage: veloguard-tv-volume up|down|mute");
        return 2;
    }
    let (percent, muted) = sound::level();
    let mut show = super::command(&["qs", "-c", "veloguard-tv", "ipc", "call", "tv", "volume", &percent.to_string(), &muted.to_string()]);
    super::code(Err(show.stdout(Stdio::null()).stderr(Stdio::null()).exec()))
}
