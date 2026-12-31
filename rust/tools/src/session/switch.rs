//! veloguard-session-switch SESSION — root's half of switching between the
//! gaming (or TV) session and the desktop: the automatic login's session in
//! /etc/sddm.conf.d, for the user who asked (pkexec's caller). Only the known
//! sessions; only an automatic login that is already set up (by those discs
//! for themselves, and by their installer).
//! A program of its own: 49-veloguard-session-switch.rules lets anyone at the
//! machine run it as root without a password.
use std::io::Write;
use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
use std::path::Path;

use crate::files;

/// The installer's file, and the live disc's own (never on an installed system).
const FILES: [&str; 2] = ["/etc/sddm.conf.d/20-veloguard-session.conf", "/etc/sddm.conf.d/10-veloguard-autologin.conf"];

/// Every Session= line names `session`; None when the login isn't `user`'s.
fn rewrite(text: &[u8], user: &str, session: &str) -> Option<Vec<u8>> {
    let mine = format!("User={user}");
    text.split(|c| *c == b'\n').any(|l| l == mine.as_bytes()).then(|| {
        let line = |l: &[u8]| if l.starts_with(b"Session=") { format!("Session={session}.desktop").into_bytes() } else { l.to_vec() };
        text.split(|c| *c == b'\n').map(line).collect::<Vec<_>>().join(&b'\n')
    })
}

/// Written beside it with its owner and mode, then moved over it.
fn replace(path: &Path, text: &[u8]) -> std::io::Result<()> {
    let old = std::fs::metadata(path)?;
    let new = files::Temp::file(path.parent().unwrap_or(Path::new("/")), ".veloguard-session.")?;
    let mut f = std::fs::OpenOptions::new().write(true).open(new.path())?;
    f.write_all(text)?;
    fchown(&f, Some(old.uid()), Some(old.gid()))?;
    f.set_permissions(std::fs::Permissions::from_mode(old.mode() & 0o7777))?;
    new.keep(path)
}

pub fn main(args: &[String]) -> i32 {
    let session = args.first().map_or("", String::as_str);
    if !["hyprland", "veloguard-gaming", "veloguard-tv"].contains(&session) {
        eprintln!("veloguard-session-switch: unknown session");
        return 2;
    }
    let Some(uid) = std::env::var("PKEXEC_UID").ok().filter(|u| !u.is_empty()) else {
        eprintln!("veloguard-session-switch: run through pkexec");
        return 1;
    };
    // pkexec sets a number; nothing else is looked up
    let user = uid.bytes().all(|c| c.is_ascii_digit()).then(|| files::account(&uid)).flatten();
    let Some(user) = user else {
        eprintln!("veloguard-session-switch: no such user: {uid}");
        return 1;
    };
    let Some((file, text)) = FILES.iter().filter(|f| Path::new(f).is_file()).find_map(|f| Some((f, std::fs::read(f).ok()?))) else {
        eprintln!("no automatic login on this machine");
        return 1;
    };
    let Some(text) = rewrite(&text, &user.name, session) else {
        eprintln!("the automatic login is someone else's");
        return 1;
    };
    match replace(Path::new(file), &text) {
        Ok(()) => 0,
        Err(e) => { eprintln!("veloguard-session-switch: {file}: {e}"); 1 }
    }
}

#[cfg(test)]
mod tests {
    use super::rewrite;

    #[test]
    fn only_our_own_login_changes() {
        let t = b"[Autologin]\nUser=ann\nSession=hyprland.desktop\n";
        assert_eq!(rewrite(t, "ann", "veloguard-tv").unwrap(), b"[Autologin]\nUser=ann\nSession=veloguard-tv.desktop\n");
        assert_eq!(rewrite(t, "a.n", "hyprland"), None);
        assert_eq!(rewrite(t, "an", "hyprland"), None);
    }
}
