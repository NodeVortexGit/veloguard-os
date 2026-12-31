//! veloguard-install-clean-config — the "Clean Config" laptop desktop:
//! NodeVortex's Clean_Config_Hyperland (a caelestia-dots/shell fork: Dynamic
//! Island, black + dark-blue rice) on Hyprland.
//!   sudo install-clean-config.sh <user>       # build/install + deploy for <user>
//!   sudo install-clean-config.sh --system     # build/install only (no dotfiles)
//!
//! Everything comes from OFFICIAL Arch repos or from the upstream project
//! sources — pinned release tarballs verified against their published
//! checksums. No AUR helper and no AUR PKGBUILD is ever executed: the AUR had a
//! real supply-chain compromise in June 2026, and an installer must not run
//! unreviewed build scripts.
//!
//! The desktop only switches to Clean Config once every required piece has
//! built; until then the user keeps the stock VeloGuard Hyprland desktop.
//! Albert is optional: if it can't be built, a tiny `albert` shim opens fuzzel
//! instead, so the config's keybinds still work unchanged. The repo's Hyprland
//! config is deployed as-is; VeloGuard's only addition is its own buttons in
//! the island's quick panel. Hyprland 0.57+ reads only hyprland.lua: until the
//! repo ships one, Clean Config stays pending (exit 1). Idempotent; re-run any
//! time. Log: /var/log/veloguard-clean-config.log
use std::os::fd::AsRawFd;
use std::path::Path;
use std::process::{Command, Stdio};

use sha2::{Digest, Sha256, Sha512};

use super::{Step, check, file, hush, link, mkdirs, mute, must, status, veloguard};
use crate::{cmd, files};

const SRC: &str = "/usr/local/src/veloguard-clean-config";
const STAMP: &str = "/var/lib/veloguard/clean-config.built";
const SHELL: &str = "/etc/xdg/quickshell/caelestia";
const FONTS: &str = "/usr/local/share/fonts/material-symbols";
const VENV: &str = "/opt/veloguard/caelestia-cli";

const LIBCAVA_VER: &str = "1.0.0";
const LIBCAVA_SHA256: &str = "437df0a29e52e555357a06238f4c5cbe6d51b5dd4225700cb7adbb19d8bb9474";
const APP2UNIT_VER: &str = "1.4.4";
const APP2UNIT_SHA256: &str = "03c1206097a1596c0e49dc48b82d0b602cc9f38cc498542fe27ef613a050d6fc";
const CLI_VER: &str = "1.1.3";
const CLI_SHA256: &str = "f31447efdd94a18556e338bcf8a38236f34660a56b241657817e6cbe80b067e3";
const ALBERT_VER: &str = "35.1.0";
const ALBERT_SHA512: &str =
    "a0eaadef90b0524f9e0eb6a2bd6f41e49e11846b6a0ca73ed178122aadbfd1402204a688060be18d6ede59fd07af8729604a72c218feda1f1fb600b188c12a23";

const OFFICIAL: &str = concat!(
    // session + apps the config launches
    "hyprland kitty dolphin fuzzel wl-clipboard cliphist grim slurp swappy playerctl brightnessctl ",
    // the shell runtime
    "quickshell qt6-base qt6-declarative qt6-svg qt6-wayland qt6-5compat qt6-shadertools ",
    "ddcutil lm_sensors networkmanager pipewire wireplumber libpipewire libnotify fish ",
    "aubio fftw iniparser libqalculate cava ttf-cascadia-code-nerd fontconfig file ",
    // caelestia-cli runtime
    "python python-pillow dart-sass gpu-screen-recorder dconf ",
    // albert runtime
    "qcoro qt6-scxml qtkeychain-qt6 hicolor-icon-theme ",
    // build tools (kept: re-runs and updates rebuild in place)
    "base-devel git cmake ninja meson pkgconf scdoc python-build python-installer ",
    "python-hatch python-hatch-vcs pybind11 qt6-tools ncurses alsa-lib sdl2 portaudio ",
    "libpulse autoconf-archive");

fn say(line: &str) { println!("[clean-config] {line}") }

fn die(line: &str) -> i32 {
    eprintln!("[clean-config] FAILED: {line}");
    1
}

#[derive(Clone, Copy)]
enum Sum { Sha256, Sha512 }

fn digest(sum: Sum, content: &[u8]) -> String {
    let hex = |b: &[u8]| b.iter().map(|b| format!("{b:02x}")).collect();
    match sum {
        Sum::Sha256 => hex(&Sha256::digest(content)),
        Sum::Sha512 => hex(&Sha512::digest(content)),
    }
}

/// Download and verify; `dest` is only ever the whole, checked file. Required
/// steps die on false, the optional one (albert, `quiet`) falls back.
fn fetch(url: &str, dest: &str, sum: Sum, want: &str, quiet: bool) -> bool {
    let part = format!("{dest}.part");
    let argv = ["curl", "-fsSL", "--retry", "3", "-o", &part, url];
    let complain = |line: String| if !quiet { eprintln!("{line}") };
    if (if quiet { hush(&argv) } else { cmd::run(&argv) }) != 0 {
        complain(format!("download failed: {url}"));
        return false;
    }
    let got = std::fs::read(&part).map(|c| digest(sum, &c)).unwrap_or_default();
    if got != want {
        let _ = std::fs::remove_file(&part);
        let name = match sum { Sum::Sha256 => "sha256", Sum::Sha512 => "sha512" };
        complain(format!("{name} mismatch for {url} (got {got})"));
        return false;
    }
    std::fs::rename(&part, dest).is_ok()
}

/// `( cd DIR && command )`
fn run_in(dir: &str, command: &mut Command) -> Step {
    if !Path::new(dir).is_dir() {
        eprintln!("cd: {dir}: No such file or directory");
        return Err(1);
    }
    check(status(command.current_dir(dir)))
}

fn command(argv: &[&str]) -> Command {
    let mut c = Command::new(argv[0]);
    c.args(&argv[1..]);
    c
}

fn untar(archive: &str, into: &str) -> Step { must(&["tar", "-xzf", archive, "-C", into]) }

/// The pinned source of a required piece, unpacked in `work`.
fn source(what: &str, url: &str, work: &str, name: &str, sum: &str) -> Step {
    let archive = format!("{work}/{name}");
    if !fetch(url, &archive, Sum::Sha256, sum, false) { return Err(die(&format!("{what} source unavailable"))); }
    untar(&archive, work)
}

fn official() -> Step {
    say("official packages…");
    // -Syu, never -S: a bare -S could put new packages on old libraries. What a
    // provider already satisfies is skipped: our compositor provides (and
    // conflicts with) hyprland, and asking for `hyprland` would abort.
    let mut argv = vec!["pacman", "-Syu", "--noconfirm", "--needed"];
    argv.extend(OFFICIAL.split_whitespace().filter(|p| !cmd::ok(&["pacman", "-T", p])));
    must(&argv)
}

fn libcava(work: &str, jobs: &str) -> Step {
    say(&format!("libcava {LIBCAVA_VER} (upstream release, sha256-pinned)…"));
    if hush(&["pkg-config", "--exists", "--with-path=/usr/local/lib/pkgconfig", "cava"]) != 0 {
        let url = format!("https://github.com/LukashonakV/cava/archive/{LIBCAVA_VER}.tar.gz");
        source("libcava", &url, work, "cava.tgz", LIBCAVA_SHA256)?;
        let dir = format!("{work}/cava-{LIBCAVA_VER}");
        for argv in [&["meson", "setup", "-Dcava_font=false", "--prefix=/usr/local", "build"][..],
                     &["meson", "compile", "-C", "build", "-j", jobs], &["meson", "install", "-C", "build"]] {
            run_in(&dir, &mut command(argv))?;
        }
    }
    must(&["ldconfig"])
}

fn app2unit(work: &str) -> Step {
    say(&format!("app2unit {APP2UNIT_VER}…"));
    if cmd::have("app2unit") { return Ok(()); }
    let url = format!("https://github.com/Vladimir-csp/app2unit/archive/v{APP2UNIT_VER}.tar.gz");
    source("app2unit", &url, work, "a2u.tgz", APP2UNIT_SHA256)?;
    run_in(&format!("{work}/app2unit-{APP2UNIT_VER}"), command(&["make", "install"]).env("prefix", "/usr/local"))
}

fn is_font(path: &str) -> bool {
    let kind = cmd::out(&["file", path]).to_lowercase();
    kind.contains("truetype") || kind.contains("opentype")
}

fn icon_font() -> Step {
    say("Material Symbols Rounded (icon font)…");
    let font = format!("{FONTS}/MaterialSymbolsRounded.ttf");
    // checked before it is kept: a cut-off download used to stay in place, and
    // every re-run then skipped both the download and the check
    if !is_font(&font) {
        must(&["install", "-d", FONTS])?;
        let part = format!("{font}.part");
        let url = "https://raw.githubusercontent.com/google/material-design-icons/master/variablefont/\
                   MaterialSymbolsRounded%5BFILL%2CGRAD%2Copsz%2Cwght%5D.ttf";
        if cmd::run(&["curl", "-fsSL", "--retry", "3", "-o", &part, url]) != 0 {
            let _ = std::fs::remove_file(&part);
            return Err(die("icon font download failed"));
        }
        if !is_font(&part) {
            let _ = std::fs::remove_file(&part);
            return Err(die("icon font download is not a font"));
        }
        file(&font, std::fs::rename(&part, &font))?;
    }
    check(mute(&["fc-cache", "-f"]))
}

fn caelestia_cli(work: &str) -> Step {
    say(&format!("caelestia-cli {CLI_VER} (own venv — never pip into the system python)…"));
    let bin = format!("{VENV}/bin/caelestia");
    if !runs(&bin) {
        let url = format!("https://github.com/caelestia-dots/cli/releases/download/v{CLI_VER}/caelestia-{CLI_VER}.tar.gz");
        source("caelestia-cli", &url, work, "cli.tgz", CLI_SHA256)?;
        let dir = format!("{work}/caelestia-{CLI_VER}");
        run_in(&dir, &mut command(&["python", "-m", "build", "--wheel", "--no-isolation"]))?;
        must(&["rm", "-rf", VENV])?;
        must(&["python", "-m", "venv", "--system-site-packages", VENV])?; // pillow etc. from pacman
        let pip = format!("{VENV}/bin/pip");
        must(&[&pip, "install", "--no-cache-dir", "--quiet", "materialyoucolor"])?;
        let dist = format!("{dir}/dist");
        let mut wheels: Vec<String> = std::fs::read_dir(&dist).into_iter().flatten().flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".whl") && !n.starts_with('.'))
            .map(|n| format!("{dist}/{n}")).collect();
        wheels.sort();
        if wheels.is_empty() { wheels.push(format!("{dist}/*.whl")); }
        let mut argv = vec![pip.as_str(), "install", "--no-cache-dir", "--quiet", "--no-deps"];
        argv.extend(wheels.iter().map(String::as_str));
        must(&argv)?;
    }
    link(&bin, "/usr/local/bin/caelestia")
}

fn runs(path: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// Clean Config itself, at the wanted ref, built and installed; its revision.
fn shell(jobs: &str) -> Result<String, i32> {
    let url = cmd::env_or("CLEAN_CONFIG_REPO", "https://github.com/NodeVortexGit/Clean_Config_Hyperland");
    let branch = cmd::env_or("CLEAN_CONFIG_REF", "main");
    say(&format!("the shell (Clean_Config_Hyperland @ {branch})…"));
    let dir = format!("{SRC}/shell");
    if Path::new(&dir).join(".git").is_dir() {
        // (a fetch that fails, offline, builds what is there)
        if cmd::run(&["git", "-C", &dir, "fetch", "--depth", "1", "origin", &branch]) == 0 {
            must(&["git", "-C", &dir, "reset", "--hard", "FETCH_HEAD"])?;
        }
    } else {
        must(&["rm", "-rf", &dir])?;
        must(&["git", "clone", "--depth", "1", "--branch", &branch, &url, &dir])?;
    }
    let (code, rev) = cmd::feed(&["git", "-C", &dir, "rev-parse", "HEAD"], b"");
    check(code)?;
    let pkg_config = format!("/usr/local/lib/pkgconfig:/usr/local/lib64/pkgconfig:{}", cmd::env_or("PKG_CONFIG_PATH", ""));
    // the fork carries no git tags, so CMake's `git describe` lookup fails:
    // VERSION and the exact revision are passed in
    let revision = format!("-DGIT_REVISION={rev}");
    for argv in [&["cmake", "-B", "build", "-G", "Ninja", "-DCMAKE_BUILD_TYPE=Release", "-DCMAKE_INSTALL_PREFIX=/",
                   "-DVERSION=1.0.0", &revision, "-DDISTRIBUTOR=VeloGuardOS"][..],
                 &["cmake", "--build", "build", "-j", jobs], &["cmake", "--install", "build"]] {
        run_in(&dir, command(argv).env("PKG_CONFIG_PATH", &pkg_config))?;
    }
    say(&format!("shell installed (revision {})", rev.chars().take(12).collect::<String>()));
    Ok(rev)
}

/// VeloGuard's own buttons (VPN, network trust, guard menu, AI agent, AI usage)
/// into the shell's quick panel, next to Focus / Airplane — the only addition.
fn buttons() {
    let tool = veloguard().join("bin/veloguard-clean-config-buttons");
    cmd::run(&[tool.as_os_str(), SHELL.as_ref()]);
}

/// Real Albert on PATH — the shim doesn't count, so a re-run retries the build.
fn albert_real() -> bool {
    crate::util::which("albert").is_some_and(|a| !files::read(a).contains("veloguard-albert-shim"))
}

fn albert_built(work: &str, jobs: &str) -> bool {
    let url = format!("https://github.com/albertlauncher/albert/releases/download/v{ALBERT_VER}/v{ALBERT_VER}.tar.gz");
    let (archive, from, into) = (format!("{work}/albert.tgz"), format!("{work}/albert"), format!("{work}/albert-build"));
    fetch(&url, &archive, Sum::Sha512, ALBERT_SHA512, true)
        && cmd::run(&["tar", "-xzf", &archive, "-C", work]) == 0
        && cmd::run(&["cmake", "-S", &from, "-B", &into, "-G", "Ninja", "-DCMAKE_BUILD_TYPE=MinSizeRel",
                      "-DCMAKE_INSTALL_PREFIX=/usr/local", "-DCMAKE_INSTALL_LIBDIR=lib", "-DCMAKE_FIND_PACKAGE_RESOLVE_SYMLINKS=ON",
                      "-DQHOTKEY_INSTALL=OFF", "-DBUILD_PLUGIN_DEBUG=OFF"]) == 0
        && cmd::run(&["cmake", "--build", &into, "-j", jobs]) == 0
        && cmd::run(&["cmake", "--install", &into]) == 0
}

/// Optional: the config's launcher. Failing is not fatal: a shim takes its
/// name, so `albert toggle` and `exec-once = albert` work without edits.
fn albert(work: &str, jobs: &str) -> Step {
    if albert_real() { return Ok(()); }
    say(&format!("albert {ALBERT_VER} (optional)…"));
    if albert_built(work, jobs) {
        must(&["ldconfig"])?;
        say("albert installed");
    } else {
        let shim = "/usr/local/bin/albert";
        file(shim, std::fs::write(shim, include_str!("albert_shim.sh")))?;
        file(shim, std::fs::set_permissions(shim, std::os::unix::fs::PermissionsExt::from_mode(0o755)))?;
        say("albert did not build — 'albert toggle' opens fuzzel until it does (re-run to retry)");
    }
    Ok(())
}

fn build_system() -> Step {
    official()?;
    let folder = file(SRC, files::Temp::folder(&format!("{SRC}/build.")))?;
    let work = folder.path().to_string_lossy().into_owned();
    let jobs = Some(cmd::out(&["nproc"])).filter(|n| !n.is_empty()).unwrap_or_else(|| "2".into());
    // everything built here goes under /usr/local, which isn't in Arch's linker
    // path (libcava, libalbert): registered first, for every step
    let ld = "/etc/ld.so.conf.d/veloguard-usrlocal.conf";
    file(ld, std::fs::write(ld, "/usr/local/lib\n"))?;
    libcava(&work, &jobs)?;
    app2unit(&work)?;
    icon_font()?;
    caelestia_cli(&work)?;
    let rev = shell(&jobs)?;
    buttons();
    albert(&work, &jobs)?;
    // stamped LAST: an interrupted build is built again, not deployed with a
    // launcher that doesn't exist yet
    file(STAMP, std::fs::write(STAMP, format!("{rev}\n")))
}

fn hypr_version() -> String {
    let (code, mut line) = cmd::get(&["pacman", "-Q", "hyprland-multicursor"]);
    if code != 0 { line = cmd::out(&["pacman", "-Q", "hyprland"]); }
    line.lines().filter_map(|l| l.split_whitespace().nth(1)).collect::<Vec<_>>().join("\n")
}

/// Hyprland 0.57 and later read only the Lua config.
fn lua_only() -> bool {
    let v = hypr_version();
    !v.is_empty() && cmd::out(&["vercmp", &v, "0.57"]).parse::<i32>().is_ok_and(|c| c >= 0)
}

fn as_user(user: &str, argv: &[&str]) -> Step { must(&[&["runuser", "-u", user, "--"], argv].concat()) }

/// The stock VeloGuard config stays one rename away.
fn back_up(user: &str, config: &str, ours: impl Fn(&str) -> bool) -> Step {
    let backup = format!("{config}.veloguard-default");
    if Path::new(config).is_file() && !Path::new(&backup).is_file() && ours(&files::read(config)) {
        as_user(user, &["cp", "-a", config, &backup])?;
    }
    Ok(())
}

fn dotfiles(user: &str, home: &str, dot: &str) -> Step {
    let at = |p: &str| format!("{home}/{p}");
    back_up(user, &at(".config/hypr/hyprland.conf"), |c| !c.contains("caelestia:islandToggle"))?;
    if Path::new(&format!("{dot}/.config/hypr/hyprland.lua")).is_file() {
        back_up(user, &at(".config/hypr/hyprland.lua"), |c| c.contains("/usr/share/veloguard/desktop/hypr/init.lua"))?;
    }
    as_user(user, &["mkdir", "-p", &at(".config"), &at(".local"), &at("Pictures"), &at(".local/state/caelestia/wallpaper")])?;
    as_user(user, &["cp", "-r", &format!("{dot}/.config/."), &at(".config/")])?;
    as_user(user, &["cp", "-r", &format!("{dot}/.local/."), &at(".local/")])?;
    let wallpaper = at("Pictures/wallhaven-p838q3.png");
    as_user(user, &["cp", &format!("{dot}/wallpaper.png"), &wallpaper])?;
    // the shell is pointed at it without `caelestia wallpaper`, which would
    // regenerate scheme.json from the image and lose the dark-blue palette
    let path = at(".local/state/caelestia/wallpaper/path.txt");
    check(cmd::feed(&["runuser", "-u", user, "--", "tee", &path], wallpaper.as_bytes()).0)?;
    // Super+Q runs this script: the one file the config needs executable
    // (as the user: a link put there must not get root to change another file)
    hush(&["runuser", "-u", user, "--", "chmod", "+x", &at(".config/hypr/scripts/close-workspace.sh")]);
    Ok(())
}

fn deploy(user: &str) -> Step {
    let home = files::account(user).map(|a| a.home).unwrap_or_default();
    let dot = format!("{SRC}/shell/dotfiles");
    if !Path::new(&dot).is_dir() { return Err(die(&format!("dotfiles missing in {SRC}/shell"))); }
    say(&format!("deploying dotfiles for {user} → {home}"));
    // without a hyprland.lua it can't start on Hyprland 0.57+: the account stays
    // on VeloGuard Hyprland; the first-online-boot retry re-clones the repo, so
    // a Lua port is picked up by itself
    if !Path::new(&format!("{dot}/.config/hypr/hyprland.lua")).is_file() && lua_only() {
        return Err(die(&format!("this Clean Config has no .config/hypr/hyprland.lua, and Hyprland {} reads only Lua — \
                                 VeloGuard Hyprland stays until the repo ships a Lua config", hypr_version())));
    }
    dotfiles(user, &home, &dot)?;
    // the repo's Hyprland config is NOT edited; an install built before the
    // buttons existed gets them here
    buttons();

    // SDDM: open the Hyprland session for this user by default
    if hush(&["install", "-d", "-o", "sddm", "-g", "sddm", "/var/lib/sddm"]) != 0 { must(&["install", "-d", "/var/lib/sddm"])?; }
    let state = "/var/lib/sddm/state.conf";
    file(state, std::fs::write(state, format!("[Last]\nSession=/usr/share/wayland-sessions/hyprland.desktop\nUser={user}\n")))?;
    hush(&["chown", "sddm:sddm", state]);
    let marker = format!("/var/lib/veloguard/clean-config.deployed.{user}");
    let touch = std::fs::OpenOptions::new().create(true).append(true).open(&marker).and_then(|f| f.set_modified(std::time::SystemTime::now()));
    file(&marker, touch)?;
    say(&format!("Clean Config ready for {user} — log into Hyprland."));
    Ok(())
}

/// `exec > >(tee -a LOG) 2>&1`: all we and our programs say is also kept.
fn log_to(log: &str) -> Step {
    let mut tee = file("tee", Command::new("tee").args(["-a", log]).stdin(Stdio::piped()).spawn())?;
    let pipe = tee.stdin.take().ok_or(1)?;
    for fd in [1, 2] {
        // SAFETY: both are open descriptors of ours; tee ends when they close
        if unsafe { libc::dup2(pipe.as_raw_fd(), fd) } < 0 { return Err(1); }
    }
    Ok(())
}

/// `date -u`
fn utc_now() -> String {
    let t = crate::util::now() as libc::time_t;
    let mut out = [0u8; 64];
    // SAFETY: a tm we own, filled by gmtime_r; the buffer's own length is passed
    let n = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&t, &mut tm);
        libc::strftime(out.as_mut_ptr().cast(), out.len(), c"%a %b %e %H:%M:%S UTC %Y".as_ptr(), &tm)
    };
    String::from_utf8_lossy(&out[..n]).into_owned()
}

pub fn main(args: &[String]) -> Step {
    if !cmd::is_root() { return Err(die("run as root")); }
    let user = match args.first().map_or("", String::as_str) {
        "--system" => None,
        "" => return Err(die("usage: install-clean-config.sh <user> | --system")),
        u if super::exists_user(u) => Some(u),
        u => return Err(die(&format!("no such user: {u}"))),
    };
    let log = cmd::env_or("CLEAN_CONFIG_LOG", "/var/log/veloguard-clean-config.log");
    for dir in [Path::new(&log).parent().unwrap_or(Path::new(".")), SRC.as_ref(), "/var/lib/veloguard".as_ref()] {
        if !dir.as_os_str().is_empty() { mkdirs(dir)?; }
    }
    log_to(&log)?;
    say(&format!("=== {} — target user: {}", utc_now(), user.unwrap_or("<none>")));
    if !Path::new(STAMP).is_file() || cmd::env_or("CLEAN_CONFIG_REBUILD", "0") == "1" { build_system()?; }
    if let Some(u) = user { deploy(u)?; }
    say("done");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_checked_download_is_kept() {
        let tmp = files::Temp::folder(&format!("{}/vg-cc-test.", std::env::temp_dir().display())).unwrap();
        let at = |n: &str| tmp.path().join(n).display().to_string();
        std::fs::write(at("src"), "data\n").unwrap();
        let (url, dest) = (format!("file://{}", at("src")), at("got"));
        assert!(!fetch(&url, &dest, Sum::Sha256, "0000", true));
        assert!(!Path::new(&dest).exists() && !Path::new(&format!("{dest}.part")).exists());
        assert!(fetch(&url, &dest, Sum::Sha256, &digest(Sum::Sha256, b"data\n"), true));
        assert_eq!(files::read(&dest), "data\n");
    }
}
