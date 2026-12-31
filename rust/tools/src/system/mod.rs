//! The steps of an install and a first boot.
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::{Command, Stdio};

use crate::Tool;

mod hardware;
mod hwprobe;
mod printer;
mod target;

pub const TOOLS: &[Tool] = &[
    Tool { name: "veloguard-hwprobe", links: &["/usr/local/bin/veloguard-hwprobe", "/opt/veloguard/provision/veloguard-hwprobe"],
           what: "what the machine has that decides its drivers and desktop", run: hwprobe::main },
    Tool { name: "veloguard-hardware", links: &["/usr/local/bin/veloguard-hardware", "/usr/share/veloguard/hardware/all.sh"],
           what: "drivers and settings for this machine's hardware (root)", run: hardware::main },
    Tool { name: "veloguard-target", links: &[], what: "the installer's steps in and around the new system (root)", run: target::main },
    Tool { name: "brother-dcpt530dw-setup", links: &["/usr/local/bin/brother-dcpt530dw-setup"],
           what: "a queue for a Brother DCP-T530DW plugged in over USB (root)", run: printer::main },
];

/// `argv… 2>/dev/null`: its exit code; it may not even be there.
fn quiet_err(argv: &[&str]) -> i32 {
    let status = Command::new(argv[0]).args(&argv[1..]).stderr(Stdio::null()).status();
    status.map_or(127, |s| s.code().unwrap_or(1))
}

/// `install -d -m MODE`: the folder and its parents; the folder itself gets the mode.
fn dir(path: impl AsRef<Path>, mode: u32) -> std::io::Result<()> {
    std::fs::create_dir_all(&path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}
