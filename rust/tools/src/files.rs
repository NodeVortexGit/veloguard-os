//! What shell scripts do with files, users and questions: a KEY=value setting,
//! mktemp with its trap, flock, `read -p`, getent.
use std::fs::{File, OpenOptions};
use std::io::{BufRead, IsTerminal, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use crate::cmd;

/// The file's text; "" when it can't be read (`cat FILE 2>/dev/null`).
pub fn read(path: impl AsRef<Path>) -> String { std::fs::read(path).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default() }

/// KEY=value from a settings file: read, never sourced. The last one counts;
/// quotes around the value go, and a comment after an unquoted one.
pub fn setting(path: impl AsRef<Path>, key: &str) -> Option<String> { value(&read(path), key) }

pub fn value(text: &str, key: &str) -> Option<String> {
    let mut lines = text.lines().rev().filter_map(|l| l.trim_start().strip_prefix(key)?.strip_prefix('='));
    lines.next().map(|v| match v.trim() {
        v if v.starts_with(['"', '\'']) => v[1..].split(v.chars().next().unwrap()).next().unwrap_or("").to_string(),
        v => v.split(" #").next().unwrap_or("").trim_end().to_string(),
    })
}

/// A new file or folder of our own (0600 / 0700, a name nobody can guess),
/// gone when this goes out of scope. `cmd::exec` and `exit` don't wait for that: drop it first.
pub struct Temp(PathBuf);

impl Temp {
    pub fn file(near: impl AsRef<Path>, prefix: &str) -> std::io::Result<Temp> {
        Self::new(near.as_ref(), prefix, |p| OpenOptions::new().write(true).create_new(true).mode(0o600).open(p).map(drop))
    }

    pub fn folder(prefix: &str) -> std::io::Result<Temp> { Self::folder_in(std::env::temp_dir(), prefix) }

    pub fn folder_in(near: impl AsRef<Path>, prefix: &str) -> std::io::Result<Temp> {
        Self::new(near.as_ref(), prefix, |p| std::fs::DirBuilder::new().mode(0o700).create(p))
    }

    fn new(near: &Path, prefix: &str, make: impl Fn(&Path) -> std::io::Result<()>) -> std::io::Result<Temp> {
        loop {
            let mut random = [0u8; 8];
            std::io::Read::read_exact(&mut File::open("/dev/urandom")?, &mut random)?;
            let path = near.join(format!("{prefix}{:016x}", u64::from_ne_bytes(random)));
            match make(&path) {
                Ok(()) => return Ok(Temp(path)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    pub fn path(&self) -> &Path { &self.0 }

    /// It stays: moved over `to` (same file system).
    pub fn keep(self, to: impl AsRef<Path>) -> std::io::Result<()> { std::fs::rename(&self.0, to) }
}

impl Drop for Temp {
    fn drop(&mut self) {
        if self.0.is_dir() { let _ = std::fs::remove_dir_all(&self.0); } else { let _ = std::fs::remove_file(&self.0); }
    }
}

/// What was written so far to the file system `at` is on is on the disk afterwards.
/// FAT needs it after a rename: there the moved file is empty on the disk until its
/// own entry is written too, up to half a minute later.
pub fn flush(at: impl AsRef<Path>) -> std::io::Result<()> {
    let f = File::open(at)?;
    // SAFETY: a descriptor we own
    if unsafe { libc::syncfs(f.as_raw_fd()) } == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// flock: held as long as the result lives. None when another process has it (or, with `wait`, on an error).
pub fn lock(path: impl AsRef<Path>, wait: bool) -> Option<File> {
    let f = OpenOptions::new().create(true).append(true).mode(0o644).open(path).ok()?;
    // SAFETY: a descriptor we own
    (unsafe { libc::flock(f.as_raw_fd(), if wait { libc::LOCK_EX } else { libc::LOCK_EX | libc::LOCK_NB }) } == 0).then_some(f)
}

/// `read -r -p PROMPT`: the line, or None at the end of the input. As there, the
/// prompt goes to standard error, and only when a person is at the keyboard.
pub fn ask(prompt: &str) -> Option<String> {
    if std::io::stdin().is_terminal() { eprint!("{prompt}"); let _ = std::io::stderr().flush(); }
    let mut line = String::new();
    match std::io::stdin().lock().read_line(&mut line) { Ok(n) if n > 0 => Some(line.trim_end_matches('\n').to_string()), _ => None }
}

/// An account, through getent (a static program can't ask the C library's name services).
pub struct Account { pub name: String, pub uid: u32, pub gid: u32, pub home: String, pub shell: String }

pub fn account(name_or_uid: &str) -> Option<Account> {
    let line = cmd::out(&["getent", "passwd", "--", name_or_uid]);
    let f: Vec<&str> = line.lines().next()?.split(':').collect();
    Some(Account { name: f.first()?.to_string(), uid: f.get(2)?.parse().ok()?, gid: f.get(3)?.parse().ok()?, home: f.get(5)?.to_string(), shell: f.get(6)?.to_string() })
}

/// The first account a person has (uid 1000 to 59999).
pub fn first_person() -> Option<String> { first_of(&cmd::out(&["getent", "passwd"])) }

fn first_of(passwd: &str) -> Option<String> {
    passwd.lines().find_map(|l| {
        let mut f = l.split(':');
        let (name, uid) = (f.next()?, f.nth(1)?.parse::<u32>().ok()?);
        ((1000..60000).contains(&uid) && !name.is_empty()).then(|| name.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_are_from_1000() {
        assert_eq!(first_of("root:x:0:0::/root:/bin/bash\nnobody:x:65534:65534::/:/x\nann:x:1000:1000::/home/ann:/bin/bash\n"), Some("ann".into()));
        assert_eq!(first_of(""), None);
    }

    #[test]
    fn settings_are_read_not_run() {
        let t = "# A=no\nA=1\nB=\"two words\" # x\n  C='it # is'\nD=$(reboot)\nE=plain # why\nF=\nA=2\nAB=3\n";
        let v = |k| value(t, k);
        assert_eq!([v("A"), v("B"), v("C"), v("D"), v("E"), v("F"), v("AB"), v("G")].map(|o| o.unwrap_or("-".into())),
                   ["2", "two words", "it # is", "$(reboot)", "plain", "", "3", "-"]);
    }

    #[test]
    fn temporary_things_go_and_locks_hold() {
        use std::os::unix::fs::PermissionsExt;
        let d = Temp::folder("vg-test-").unwrap();
        let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(d.path()), 0o700);
        let (f, at) = (Temp::file(d.path(), "x.").unwrap(), d.path().join("kept"));
        assert_eq!(mode(f.path()), 0o600);
        f.keep(&at).unwrap();
        let gone = Temp::file(d.path(), "x.").unwrap().path().to_path_buf();
        assert!(at.exists() && !gone.exists());
        let held = lock(d.path().join("l"), false).unwrap();
        assert!(lock(d.path().join("l"), false).is_none());
        drop(held);
        // (waiting: a program another test is starting has a copy of ours until its exec)
        assert!(lock(d.path().join("l"), true).is_some());
        let folder = d.path().to_path_buf();
        drop(d);
        assert!(!folder.exists());
    }

    #[test]
    fn accounts_come_from_getent() {
        assert!(account("root").is_some_and(|a| (a.uid, a.gid, a.home.as_str()) == (0, 0, "/root")) && account("nobody-has-this").is_none());
    }
}
