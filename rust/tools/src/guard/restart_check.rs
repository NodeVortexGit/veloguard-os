//! veloguard-restart-check — the Fedora-style "install the update on restart?"
//! question, for a desktop's Restart action: with a verified kernel update
//! staged it asks, and on yes arms the offline update. Either way it restarts.
use crate::cmd;

pub fn main(_: &[String]) -> i32 {
    let (rc, mut pending) = cmd::get(&["veloguard-update", "kernel", "--pending"]);
    if rc != 0 { pending = format!("{pending}\nnone").trim_start_matches('\n').to_string(); }
    if !pending.is_empty() && pending != "none" {
        if cmd::have("zenity") {
            let text = format!("--text=A system update (kernel {pending}) is ready.\\n\\nInstall it now? Your PC will update, then restart.");
            if cmd::run(&["zenity", "--question", "--title=VeloGuardOS update", "--ok-label=Update & Restart",
                          "--cancel-label=Restart without updating", &text]) == 0 {
                cmd::run(&["pkexec", "/usr/local/bin/veloguard-arm-offline-update"]);
            }
        } else if cmd::have("notify-send") {
            cmd::run(&["notify-send", "VeloGuardOS", &format!("Update kernel {pending} pending — run: veloguard-update kernel --arm")]);
        }
    }
    cmd::exec(&["systemctl", "reboot"])
}
