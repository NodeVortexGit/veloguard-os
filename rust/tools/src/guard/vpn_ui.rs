//! veloguard-vpn-ui — the desktop flow for "VPN ▸ Import config…": pick a
//! WireGuard .conf with a file dialog, name it after its provider, import it
//! (privileged, through pkexec and the veloguard polkit rule) and connect.
//! Used by the GNOME quick-settings VPN menu; works from a terminal too.
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::process::{Command, Stdio};

use crate::{cmd, util};

fn note(text: &str) {
    if !cmd::ok(&["notify-send", "VeloGuard VPN", text]) { println!("[veloguard-vpn-ui] {text}"); }
}

/// What the dialog answered; None when it was closed.
fn zenity(args: &[&str]) -> Option<OsString> {
    let o = Command::new("zenity").args(args).stdin(Stdio::inherit()).stderr(Stdio::null()).output().ok()?;
    let mut answer = o.stdout;
    while answer.last() == Some(&b'\n') { answer.pop(); }
    o.status.success().then(|| OsString::from_vec(answer))
}

pub fn main(_: &[String]) -> i32 {
    let installed = "/usr/local/bin/veloguard-vpn";
    let vpn = if util::which(installed).is_some() { installed.into() } else { super::sibling("veloguard-vpn") };
    if !cmd::have("zenity") {
        note("zenity is missing — import from a terminal instead: veloguard-vpn import <file> <name>");
        return 1;
    }
    let Some(file) = zenity(&["--file-selection", "--title=Pick a WireGuard config (.conf)", "--file-filter=WireGuard config | *.conf"]) else { return 0 };
    let Some(mut name) = zenity(&["--list", "--radiolist", "--title=VeloGuard VPN", "--text=Which provider is this config from?",
                                  "--column=", "--column=provider", "TRUE", "proton", "FALSE", "other"]) else { return 0 };
    if name == "other" {
        let Some(given) = zenity(&["--entry", "--title=VeloGuard VPN", "--text=Profile name:", "--entry-text=veloguard"]) else { return 0 };
        name = if given.is_empty() { "veloguard".into() } else { given };
    }
    let pkexec = |args: &[&std::ffi::OsStr]| cmd::run(&[&[std::ffi::OsStr::new("pkexec"), vpn.as_ref()], args].concat());
    if pkexec(&["import".as_ref(), &file, &name]) != 0 {
        note("import failed — is the file a WireGuard .conf?");
        return 1;
    }
    let shown = name.to_string_lossy();
    if pkexec(&["connect".as_ref(), &name]) == 0 {
        note(&format!("VPN connected via {shown} — it's now the default for auto-protect too"));
    } else {
        note(&format!("imported '{shown}' but connecting failed — check it: veloguard-vpn status"));
    }
    0
}
