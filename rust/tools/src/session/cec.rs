//! veloguard-cec-keys — a TV remote over HDMI-CEC drives VeloGuard TV and
//! whatever app is on screen: libcec's cec-client joins the HDMI bus as a
//! playback device ("VeloGuard"), and each button it hears becomes a key
//! (wtype, the Wayland virtual keyboard). Kodi speaks CEC itself, and an IR or
//! Bluetooth remote is a keyboard already — this is for the TV's own remote.
//! Quiet and harmless without a CEC adapter (most PCs' HDMI has none; Pulse-
//! Eight's USB adapter and the Raspberry Pi's HDMI do).
use std::io::{BufRead, BufReader};
use std::process::Stdio;

use crate::cmd;

/// The key for a line of cec-client's log: the first that matches.
const KEYS: &[(&str, &str)] = &[
    ("select", "Return"), ("up ", "Up"), ("up(", "Up"), ("down", "Down"), ("left", "Left"), ("right", "Right"),
    ("exit", "Escape"), ("back", "Escape"), ("return", "Escape"), ("root menu", "XF86HomePage"), ("home", "XF86HomePage"),
    ("play", "XF86AudioPlay"), ("pause", "XF86AudioPause"), ("stop", "XF86AudioStop"), ("rewind", "XF86AudioRewind"),
    ("fast forward", "XF86AudioForward"),
];

fn key(line: &str) -> Option<&'static str> {
    let line = line.to_lowercase();
    KEYS.iter().find(|(button, _)| line.contains(&format!("key pressed: {button}"))).map(|(_, key)| *key)
}

pub fn main(_: &[String]) -> i32 {
    if !cmd::have("cec-client") || !cmd::have("wtype") {
        return 0;
    }
    let listen = ["stdbuf", "-oL", "cec-client", "-t", "p", "-o", "VeloGuard", "-d", "8"];
    let Ok(mut cec) = super::command(&listen).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() else { return 0 };
    let Some(out) = cec.stdout.take() else { return 0 };
    let (mut out, mut line, mut status) = (BufReader::new(out), Vec::new(), 0);
    while out.read_until(b'\n', &mut line).is_ok_and(|n| n > 0) && line.ends_with(b"\n") {
        status = match key(&String::from_utf8_lossy(&line[..line.len() - 1])) {
            Some(k) => super::hush(&["wtype", "-k", k]),
            None => 0,
        };
        line.clear();
    }
    let _ = cec.wait();
    status
}

#[cfg(test)]
mod tests {
    #[test]
    fn buttons_become_keys() {
        for (line, want) in [("key pressed: up (1) current(ff)", Some("Up")), ("DEBUG: Key Pressed: Select (0)", Some("Return")),
                             ("key pressed: upfoo", None), ("key pressed: root menu (9)", Some("XF86HomePage")), ("key released: up", None)] {
            assert_eq!(super::key(line), want, "{line}");
        }
    }
}
