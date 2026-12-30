//! veloguard-powermenu — the power menu on every desktop (veloguard-dmenu; log
//! out and lock through veloguard-session). Ports the GNOME end-session
//! dialog, including the "Update VeloGuardOS on restart" option, which arms the
//! staged offline kernel update via the SAME privileged helper the GNOME
//! extension used (veloguard-arm-offline-update, guarded by its polkit rule).
use crate::cmd;

pub fn main(_: &[String]) -> i32 {
    let pending = cmd::env_or("VELOGUARD_PENDING", "/var/lib/veloguard/staged-kernel/pending.json");
    let arm = cmd::env_or("VELOGUARD_ARM", "veloguard-arm-offline-update");

    // "Reboot & Update" is there only when an update is staged.
    let mut entries: Vec<String> = ["Lock", "Suspend", "Log out", "Reboot", "Shut down"].map(String::from).to_vec();
    if let Some(v) = super::staged_version(&pending) {
        let v = if v.is_empty() { "pending" } else { &v };
        entries.insert(0, format!("Reboot & Update (kernel {v})"));
    }
    let Some(choice) = cmd::menu("⏻ Power", &entries, 340, 300) else { return 0 };
    match choice.as_str() {
        "Lock" => cmd::run(&["veloguard-session", "lock"]),
        "Suspend" => cmd::run(&["systemctl", "suspend"]),
        "Log out" => cmd::run(&["veloguard-session", "logout"]),
        "Reboot" => cmd::run(&["systemctl", "reboot"]),
        "Shut down" => cmd::run(&["systemctl", "poweroff"]),
        c if c.starts_with("Reboot & Update") => update(&arm),
        _ => 0,
    }
}

fn update(arm: &str) -> i32 {
    let say = |text: &str| cmd::run(&["notify-send", "VeloGuard", text]);
    if cmd::run(&["pkexec", arm]) != 0 { return say("Could not arm the update (see: veloguard-update status)"); }
    match say("Update armed — rebooting to apply the staged kernel") {
        0 => cmd::run(&["systemctl", "reboot"]),
        rc => rc,
    }
}
