//! veloguard-install — one command for every kind of install file.
//!
//! Detects the type of a local file (or downloads a URL first) and installs it
//! the right way: AppImage, Flatpak, Snap, .deb, .rpm, Arch pkg, or a generic
//! tarball. Cross-distro: if a native package doesn't match the base distro it
//! falls back to `alien` conversion where possible.
//!
//!   veloguard-install ./Foo.AppImage
//!   veloguard-install ./app.flatpakref
//!   veloguard-install ./tool_1.2_amd64.deb
//!   veloguard-install https://example.com/thing.rpm
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::{cmd, files, util};

/// Err: the exit code to end on, at once.
type Done = Result<(), i32>;

fn say(line: &str) { cmd::say("veloguard-install", line); }

fn die(line: &str) -> i32 {
    eprintln!("\x1b[1;31m[veloguard-install]\x1b[0m {line}");
    1
}

fn words<'a>(argv: &[&'a str], last: &[&'a OsStr]) -> Vec<&'a OsStr> { argv.iter().map(|&a| OsStr::new(a)).chain(last.iter().copied()).collect() }

fn must(rc: i32) -> Done { if rc == 0 { Ok(()) } else { Err(rc) } }

/// A privileged command's line: through sudo only when we're not already root.
fn privileged<'a>(argv: &[&'a str], last: &[&'a OsStr]) -> Vec<&'a OsStr> { words(&[if cmd::is_root() { &[][..] } else { &["sudo"] }, argv].concat(), last) }

fn privileged_run(argv: &[&str], last: &[&OsStr]) -> Done { must(cmd::run(&privileged(argv, last))) }

fn converted(to: &str, file: &OsStr) -> Done {
    privileged_run(&["alien", to, "--install"], &[file]).map_err(|_| die("alien conversion failed"))
}

fn deb(file: &OsStr) -> Done {
    if cmd::have("apt-get") {
        // apt takes a path only when it looks like one
        let path = if file.as_bytes().starts_with(b"/") { file.to_os_string() } else { [OsStr::new("./"), file].into_iter().collect::<OsString>() };
        if super::redirected(&privileged(&["apt-get", "install", "-y"], &[&path]), false, true) == 0 { return Ok(()); }
        privileged_run(&["dpkg", "-i"], &[file]).map_err(|_| die("dpkg failed"))
    } else if cmd::have("alien") && cmd::have("rpm") {
        say(".deb on a non-Debian system → converting with alien");
        converted("--to-rpm", file)
    } else {
        Err(die(".deb needs a Debian base, or 'alien'+rpm to convert"))
    }
}

fn rpm(file: &OsStr) -> Done {
    if cmd::have("dnf") {
        privileged_run(&["dnf", "install", "-y"], &[file])
    } else if cmd::have("rpm") && !cmd::have("alien") {
        privileged_run(&["rpm", "-i"], &[file])
    } else if cmd::have("alien") && cmd::have("dpkg") {
        say(".rpm on a non-RPM system → converting with alien");
        converted("--to-deb", file)
    } else {
        Err(die(".rpm needs an RPM base, or 'alien'+dpkg to convert"))
    }
}

/// `basename`.
fn base(path: &[u8]) -> &OsStr {
    let end = path.iter().rposition(|&b| b != b'/').map_or(0, |i| i + 1);
    let path = &path[..end];
    OsStr::from_bytes(path.rsplit(|&b| b == b'/').next().unwrap_or(path))
}

/// Where a tarball goes: /opt and its name up to the last ".tar.".
fn unpack_to(file: &[u8]) -> PathBuf {
    let stem = file.windows(5).rposition(|w| w == b".tar.").map_or(file, |i| &file[..i]);
    let mut dest = OsString::from("/opt/");
    dest.push(base(stem));
    dest.into()
}

/// `cp FILE ~/Applications/ && chmod +x`.
fn appimage(file: &Path) -> Done {
    let failed = |what: &dyn std::fmt::Display, e: std::io::Error| {
        eprintln!("veloguard-install: {what}: {e}");
        1
    };
    let folder = util::home().join("Applications");
    std::fs::create_dir_all(&folder).map_err(|e| failed(&folder.display(), e))?;
    let dest = folder.join(base(file.as_os_str().as_bytes()));
    let copy = || -> std::io::Result<()> {
        let mut from = std::fs::File::open(file)?;
        let meta = from.metadata()?;
        if std::fs::metadata(&dest).is_ok_and(|d| (d.dev(), d.ino()) == (meta.dev(), meta.ino())) {
            return Err(std::io::Error::other("the file is already there"));
        }
        let mut to = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(meta.mode() & 0o777).open(&dest)?;
        std::io::copy(&mut from, &mut to)?;
        // chmod +x adds what the umask allows
        // SAFETY: the umask is read and put straight back; one thread
        let mask = unsafe { let m = libc::umask(0); libc::umask(m); m };
        to.set_permissions(std::fs::Permissions::from_mode((to.metadata()?.mode() & 0o7777) | (0o111 & !mask)))
    };
    copy().map_err(|e| failed(&dest.display(), e))?;
    say(&format!("installed to {} — run it directly (FUSE-mounted).", dest.display()));
    Ok(())
}

fn need(program: &str, or: &str) -> Done { if cmd::have(program) { Ok(()) } else { Err(die(or)) } }

fn install(file: &OsStr) -> Done {
    let shown = file.to_string_lossy();
    let lower = shown.to_ascii_lowercase();
    let ends = |endings: &[&str]| endings.iter().any(|e| lower.ends_with(e));
    if ends(&[".appimage"]) {
        appimage(Path::new(file))
    } else if ends(&[".flatpakref"]) {
        need("flatpak", "flatpak not installed (run install-app-formats.sh)")?;
        must(cmd::run(&words(&["flatpak", "install", "--user", "-y", "--from"], &[file])))
    } else if ends(&[".flatpak"]) {
        need("flatpak", "flatpak not installed (run install-app-formats.sh)")?;
        must(cmd::run(&words(&["flatpak", "install", "--user", "-y"], &[file])))
    } else if ends(&[".snap"]) {
        need("snap", "snapd not installed (run install-app-formats.sh)")?;
        privileged_run(&["snap", "install", "--dangerous"], &[file])
    } else if ends(&[".deb"]) {
        deb(file)
    } else if ends(&[".rpm"]) {
        rpm(file)
    } else if ends(&[".pkg.tar.zst", ".pkg.tar.xz"]) {
        need("pacman", "Arch packages need pacman")?;
        privileged_run(&["pacman", "-U", "--noconfirm"], &[file])
    } else if ends(&[".tar.gz", ".tgz", ".tar.xz", ".tar.bz2", ".tar.zst"]) {
        let dest = unpack_to(file.as_bytes());
        say(&format!("generic tarball → extracting to {} (no auto-integration possible)", dest.display()));
        privileged_run(&["mkdir", "-p"], &[dest.as_os_str()])?;
        privileged_run(&["tar", "-xf"], &[file, OsStr::new("-C"), dest.as_os_str()])?;
        say(&format!("extracted. Look inside {} for a binary or install script.", dest.display()));
        Ok(())
    } else {
        Err(die(&format!("unknown install type: {shown}\nsupported: .AppImage .flatpak .flatpakref .snap .deb .rpm .pkg.tar.* tarballs")))
    }
}

/// So that Ctrl-C ends the program that's running, and we still clear up after it.
fn outlast_signals() {
    extern "C" fn nothing(_: libc::c_int) {}
    let handler: extern "C" fn(libc::c_int) = nothing;
    // SAFETY: a handler that does nothing; the programs we start get the default back
    unsafe {
        for s in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] { libc::signal(s, handler as libc::sighandler_t); }
    }
}

fn run(args: &[OsString]) -> Done {
    let [target] = args else { return Err(die("usage: veloguard-install <file-or-URL>")) };
    let mut target = target.clone();
    // If it's a URL, fetch it to a temporary folder first (gone when we're done).
    let mut fetched = None;
    let url = target.as_bytes().starts_with(b"http://") || target.as_bytes().starts_with(b"https://");
    if url {
        let folder = files::Temp::folder("tmp.").map_err(|e| die(&format!("no temporary folder: {e}")))?;
        let last = target.as_bytes().rsplit(|&b| b == b'/').next().unwrap_or_default();
        let name = OsString::from_vec(if last.is_empty() { b"download".to_vec() } else { last.to_vec() });
        say(&format!("downloading {} …", name.to_string_lossy()));
        let to = folder.path().join(&name);
        outlast_signals();
        if cmd::run(&words(&["curl", "-fL", "--progress-bar", "-o"], &[to.as_os_str(), &target])) != 0 { return Err(die("download failed")); }
        target = to.into_os_string();
        fetched = Some(folder);
    }
    if !Path::new(&target).is_file() { return Err(die(&format!("no such file: {}", target.to_string_lossy()))); }
    install(&target)?;
    say("done.");
    drop(fetched);
    Ok(())
}

pub fn main(args: &[String]) -> i32 { run(&super::raw(args)).err().unwrap_or(0) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tarballs_go_under_opt_by_name() {
        let to = |f: &str| unpack_to(f.as_bytes()).display().to_string();
        assert_eq!([to("/tmp/a b-1.0.tar.gz"), to("x.tgz"), to("dir/y.tar.tar.xz")], ["/opt/a b-1.0", "/opt/x.tgz", "/opt/y.tar"]);
        assert_eq!((base(b"/a/b/"), base(b"c")), (OsStr::new("b"), OsStr::new("c")));
    }
}
