//! What adds a whole set of software: the agents, the voice, apps, Clean Config.
//! Each was a script in provision/ and is still found there, as a link. Here:
//! what they share (they run as root, and stop at what `set -e` stopped at).
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::{Tool, cmd, files, util};

mod agents;
mod ai_stack;
mod app_formats;
mod clean_config;
mod default_apps;
mod firmware_codecs;
mod gaming;
mod microvm_init;
mod sandbox;
mod server_setup;
mod voice;
mod vpn_apps;

macro_rules! tool {
    ($name:literal, $module:ident, $what:literal) => {
        Tool {
            name: concat!("veloguard-install-", $name),
            links: &[concat!("/opt/veloguard/provision/install-", $name, ".sh")],
            what: $what,
            run: |args| $module::main(args).err().unwrap_or(0),
        }
    };
}

pub const TOOLS: &[Tool] = &[
    Tool { name: "vg-init", links: &[], what: "PID 1 of the micro-VM a suspicious file is detonated in", run: microvm_init::main },
    Tool { name: "veloguard-server-setup", links: &["/usr/local/bin/veloguard-server-setup"], what: "a server card's first start, from veloguard.txt", run: server_setup::main },
    tool!("agents", agents, "the AI coding agents, for one account"),
    tool!("ai-stack", ai_stack, "Ollama with the right GPU acceleration"),
    tool!("app-formats", app_formats, "Flatpak, Snap and AppImage support"),
    tool!("clean-config", clean_config, "the Clean Config Hyprland desktop, built and deployed"),
    tool!("default-apps", default_apps, "Brave, Dolphin, LibreOffice and the other default apps"),
    tool!("firmware-codecs", firmware_codecs, "firmware, microcode, video acceleration and codecs"),
    tool!("gaming", gaming, "Steam, Proton and Wine"),
    tool!("sandbox", sandbox, "the sandbox's stronger tiers"),
    tool!("voice", voice, "the engines behind \"Hey Guard\""),
    tool!("vpn-apps", vpn_apps, "Proton VPN's own app"),
];

/// Err(code): stop here, with this exit code.
type Step = Result<(), i32>;

fn say(line: &str) { cmd::say("veloguard", line) }
fn warn(line: &str) { cmd::warn("veloguard", line) }

fn need_root(message: &str) -> Step {
    if cmd::is_root() { return Ok(()); }
    warn(message);
    Err(1)
}

/// As `set -e` has it: a program that fails ends the tool with its code.
/// Is it packaged for this processor? Arch Linux ARM has none of these, and one
/// name pacman doesn't know stops the whole installation.
pub fn packaged(name: &str, arch: &str) -> bool {
    arch == "x86_64" || !matches!(name, "albert" | "intel-media-driver" | "intel-ucode" | "libva-intel-driver" | "ollama" | "openai-codex")
}

fn must(argv: &[&str]) -> Step { check(cmd::run(argv)) }

fn check(code: i32) -> Step { if code == 0 { Ok(()) } else { Err(code) } }

/// `argv… 2>/dev/null`
fn hush(argv: &[&str]) -> i32 { status(Command::new(argv[0]).args(&argv[1..]).stderr(Stdio::null())) }

/// `argv… >/dev/null`
fn mute(argv: &[&str]) -> i32 { status(Command::new(argv[0]).args(&argv[1..]).stdout(Stdio::null())) }

fn status(c: &mut Command) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    match c.status() {
        Ok(s) => s.code().unwrap_or_else(|| 128 + s.signal().unwrap_or(0)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if !c.get_program().is_empty() { eprintln!("{}: command not found", c.get_program().to_string_lossy()) }
            127
        }
        Err(_) => 126,
    }
}

/// `from… | to…`: both exit codes.
fn pipe(from: &[&str], to: &[&str]) -> (i32, i32) {
    let mut first = Command::new(from[0]);
    let mut child = first.args(&from[1..]).stdin(Stdio::null()).stdout(Stdio::piped()).spawn();
    let input = match &mut child {
        Ok(c) => c.stdout.take().map_or_else(Stdio::null, Stdio::from),
        Err(_) => Stdio::null(),
    };
    let second = status(Command::new(to[0]).args(&to[1..]).stdin(input));
    let first = match child {
        Ok(mut c) => c.wait().map_or(126, |s| s.code().unwrap_or(141)),
        Err(_) => { eprintln!("{}: command not found", from[0]); 127 }
    };
    (first, second)
}

/// The account of the first person, "" when there is none.
fn first_person() -> String { files::first_person().unwrap_or_default() }

fn exists_user(name: &str) -> bool { cmd::ok(&["getent", "passwd", name]) }

/// /opt/veloguard: where this program's folder is (bin/), one up.
fn veloguard() -> PathBuf {
    let me = std::env::current_exe().ok();
    me.as_deref().and_then(Path::parent).and_then(Path::parent).map_or_else(|| "/opt/veloguard".into(), Path::to_path_buf)
}

/// A failed file operation is reported and ends the tool, as a failed mkdir or cp did.
fn file<T>(path: impl AsRef<Path>, r: std::io::Result<T>) -> Result<T, i32> {
    r.map_err(|e| {
        warn(&format!("{}: {e}", path.as_ref().display()));
        1
    })
}

fn mkdirs(path: impl AsRef<Path>) -> Step { file(&path, std::fs::create_dir_all(&path)) }

/// `install -Dm MODE`: a new file (never written through a link), its folders made.
fn install(path: impl AsRef<Path>, content: &[u8], mode: u32) -> Step {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    let path = path.as_ref();
    mkdirs(path.parent().unwrap_or(Path::new("/")))?;
    let _ = std::fs::remove_file(path);
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
        f.write_all(content)?;
        f.set_permissions(std::fs::Permissions::from_mode(mode))
    };
    file(path, write())
}

/// `ln -sfn TARGET PATH` (into PATH when that is a real folder, as ln does).
fn link(target: &str, path: impl AsRef<Path>) -> Step {
    let mut path = path.as_ref().to_path_buf();
    if path.is_dir() && !path.is_symlink() { path.push(crate::base(target)); }
    let _ = std::fs::remove_file(&path);
    file(&path, std::os::unix::fs::symlink(target, &path))
}

/// A unit of ours, started at boot: written and linked into multi-user.target.
fn boot_unit(name: &str, unit: &str) -> Step {
    install(format!("/etc/systemd/system/{name}"), unit.as_bytes(), 0o644)?;
    mkdirs("/etc/systemd/system/multi-user.target.wants")?;
    link(&format!("../{name}"), format!("/etc/systemd/system/multi-user.target.wants/{name}"))
}

/// `sed -i '/^LINE$/d' FILE`
fn strike(path: &str, line: &str) {
    let Ok(text) = std::fs::read_to_string(path) else { return warn(&format!("{path}: can't be read")) };
    let mode = std::fs::metadata(path).map_or(0o644, |m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o7777);
    let rest: String = text.split_inclusive('\n').filter(|l| l.strip_suffix('\n').unwrap_or(l) != line).collect();
    if let Err(e) = util::write_atomic(Path::new(path), &rest, mode) { warn(&format!("{path}: {e}")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pipes_report_both_ends() {
        assert_eq!(pipe(&["printf", "exit 3"], &["sh"]), (0, 3));
        assert_eq!(pipe(&["false"], &["sh"]), (1, 0));
    }
}
