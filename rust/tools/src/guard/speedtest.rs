//! speedtest — Ookla's official Speedtest CLI, in the terminal.
//!
//! Ookla's licence is for personal use and does not allow handing the binary
//! on, so VeloGuard does not ship it: this launcher fetches Ookla's own release
//! from install.speedtest.net, checks it against the sha256 pinned below, keeps
//! it, and runs it. Every run checks the kept binary again — a changed file is
//! refused, never run. The first run of Ookla's CLI asks you to accept Ookla's
//! licence; VeloGuard never accepts it for you.
//!
//!   speedtest [ARGS…]             Ookla's CLI (speedtest --help, -L, -s ID, -f json…)
//!   speedtest --veloguard-fetch   fetch + check only (as root: for everyone —
//!                                 veloguard-speedtest-fetch.service does this on
//!                                 the first online boot)
//!
//! Kept in /usr/local/lib/veloguard/speedtest (root's fetch, for everyone), else
//! in ~/.local/share/veloguard/speedtest (yours, until root's is there).
//! A new Ookla release: bump VER and the four pins (tarball + binary, per arch).
//! (c) VeloGuardOS — IVELINYTBG1
use std::fs::Permissions;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::{install, sha256};
use crate::{cmd, files};

const VER: &str = "1.3.0";
const SYSTEM: &str = "/usr/local/lib/veloguard/speedtest";

struct Pins { arch: &'static str, tgz: &'static str, bin: &'static str }

const X86_64: Pins = Pins {
    arch: "x86_64",
    tgz: "e0ab79b62393c1d8950ac35cbf49385544b7bc515b6d2c354475dbccca055a7d",
    bin: "84645c4e3daa44787ede1dc8225abcbbbc71b42703634a1dea3bf1bf1b63442f",
};
const AARCH64: Pins = Pins {
    arch: "aarch64",
    tgz: "ef97c6f3c3717744e71ea986452599251c2f66105b84186fe7a364ebcb2279a6",
    bin: "99ff9b62bb0b38c4c5656f97f4d0ad7906c2d5796eae0707a8d81d516238eb4b",
};

fn pins(machine: &str) -> Option<&'static Pins> {
    match machine {
        "x86_64" => Some(&X86_64),
        "aarch64" | "arm64" => Some(&AARCH64),
        _ => None,
    }
}

/// `uname -m`
fn machine() -> String {
    // SAFETY: uname fills the zeroed struct we own with C strings
    unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        libc::uname(&mut u);
        std::ffi::CStr::from_ptr(u.machine.as_ptr()).to_string_lossy().into_owned()
    }
}

fn say(line: &str) { eprintln!("\x1b[1;36m[speedtest]\x1b[0m {line}"); }

fn die<T>(line: &str) -> Result<T, i32> {
    eprintln!("\x1b[1;31m[speedtest]\x1b[0m {line}");
    Err(1)
}

/// Its binary is the pinned one (a real file, not a link to one).
fn good(dir: &str, pins: &Pins) -> bool {
    let bin = format!("{dir}/speedtest");
    std::fs::symlink_metadata(&bin).is_ok_and(|m| m.is_file()) && sha256(&bin).as_deref() == Some(pins.bin)
}

/// `install -d -m755`
fn folder(path: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(path)?;
    std::fs::set_permissions(path, Permissions::from_mode(0o755))
}

fn keep(tmp: &Path, dest: &str) -> std::io::Result<()> {
    folder(dest)?;
    let new = format!("{dest}/speedtest.new");
    install(&std::fs::read(tmp.join("speedtest"))?, &new, 0o755)?;
    std::fs::rename(&new, format!("{dest}/speedtest"))?;
    install(&std::fs::read(tmp.join("speedtest.5"))?, format!("{dest}/speedtest.5"), 0o644)?;
    if cmd::is_root() && dest == SYSTEM {
        folder("/usr/local/share/man/man5")?;
        let man = "/usr/local/share/man/man5/speedtest.5";
        let _ = std::fs::remove_file(man);
        std::os::unix::fs::symlink(format!("{dest}/speedtest.5"), man)?;
    }
    Ok(())
}

fn fetch(dest: &str, pins: &Pins) -> Result<(), i32> {
    if !cmd::have("curl") { return die("curl is missing"); }
    let Ok(tmp) = files::Temp::folder("speedtest.") else { return die("no temporary folder") };
    let base = cmd::env_or("VELOGUARD_SPEEDTEST_BASE", "https://install.speedtest.net/app/cli");
    say(&format!("fetching Ookla Speedtest CLI {VER} ({}) from Ookla…", pins.arch));
    let tgz = tmp.path().join("st.tgz").to_string_lossy().into_owned();
    let url = format!("{base}/ookla-speedtest-{VER}-linux-{}.tgz", pins.arch);
    if cmd::run(&["curl", "-fsSL", "--proto", "=https", "--tlsv1.2", "--retry", "3", "--max-time", "120", "-o", &tgz, &url]) != 0 {
        return die("couldn't download it (offline?) — try again when you're online");
    }
    if sha256(&tgz).as_deref() != Some(pins.tgz) { return die("the download doesn't match the pinned checksum — not installing it"); }
    let into = tmp.path().to_string_lossy().into_owned();
    if !cmd::ok(&["tar", "-xzf", &tgz, "-C", &into, "speedtest", "speedtest.5"]) {
        return die("the archive doesn't hold what Ookla's release holds — not installing it");
    }
    if sha256(tmp.path().join("speedtest")).as_deref() != Some(pins.bin) { return die("the binary in it doesn't match the pinned checksum — not installing it"); }
    if let Err(e) = keep(tmp.path(), dest) { return die(&format!("couldn't keep it in {dest}: {e}")); }
    say(&format!("ready: {dest}/speedtest (checked)"));
    Ok(())
}

fn launch(args: &[String]) -> Result<i32, i32> {
    let machine = machine();
    let Some(pins) = pins(&machine) else {
        eprintln!("speedtest: no Ookla build is pinned for {machine}");
        return Err(1);
    };
    let system = cmd::env_or("VELOGUARD_SPEEDTEST_SYS_DIR", SYSTEM);
    let data = cmd::env("XDG_DATA_HOME").unwrap_or_else(|| format!("{}/.local/share", cmd::env_or("HOME", "/nonexistent")));
    let user = format!("{data}/veloguard/speedtest");
    let mine = if cmd::is_root() { &system } else { &user };
    if args.first().is_some_and(|a| a == "--veloguard-fetch") {
        if good(mine, pins) {
            say(&format!("already there and checked: {mine}/speedtest"));
        } else {
            fetch(mine, pins)?;
        }
        return Ok(0);
    }
    let theirs: Vec<_> = std::env::args_os().skip(std::env::args_os().count() - args.len()).collect();
    let run = |dir: &str| cmd::exec(&[&[format!("{dir}/speedtest").into()], &theirs[..]].concat());
    for dir in [&system, &user] {
        if good(dir, pins) { return Ok(run(dir)); }
        if Path::new(&format!("{dir}/speedtest")).exists() { say(&format!("{dir}/speedtest isn't the pinned build — not running it")); }
    }
    fetch(mine, pins)?;
    if !good(mine, pins) { return die("no checked Speedtest CLI to run"); }
    Ok(run(mine))
}

pub fn main(args: &[String]) -> i32 { launch(args).unwrap_or_else(|rc| rc) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_for_each_machine_and_whole() {
        assert_eq!((pins("x86_64").unwrap().arch, pins("arm64").unwrap().arch), ("x86_64", "aarch64"));
        assert!(pins("riscv64").is_none() && !machine().is_empty());
        for p in [&X86_64, &AARCH64] {
            assert!([p.tgz, p.bin].iter().all(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())));
        }
        // Ookla's licence is the user's to accept
        assert!(!include_str!("speedtest.rs").contains(concat!("--accept", "-license")));
    }
}
