//! vg-init — PID 1 inside VeloGuard's detonation micro-VM (veloguard-tools
//! itself, copied into the guest's root filesystem as /vg-init by
//! veloguard-install-sandbox --firecracker). Root filesystem read-only, scratch
//! in RAM, no network device. Runs /dev/vdb's sample for vg.seconds, prints what
//! happened between markers that `veloguard detonate` parses, and reboots.
//!
//! An init that dies takes the report with it: nothing here may panic (so no
//! println!) or stop early; what fails is a VG-NOTE line, and it goes on.
use std::collections::BTreeSet;
use std::ffi::CString;
use std::fmt::Write as _;
use std::fs::{File, OpenOptions, Permissions};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const PATH: &str = "/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin";
const SCRATCH: [&str; 5] = ["/tmp", "/root", "/var/tmp", "/run", "/home"];
const MAX_OUTPUT: usize = 64 << 10;
const MAX_NAME: usize = 1000; // the host reads only so much of the console: VG-DONE has to fit

fn print(bytes: &[u8]) {
    let mut console = std::io::stdout().lock();
    let _ = console.write_all(bytes).and_then(|()| console.flush());
}

fn say(line: &str) { print(format!("{line}\n").as_bytes()) }

fn note(what: &str) { say(&format!("VG-NOTE {what}")) }

fn mount(source: &str, target: &str, kind: &str, flags: libc::c_ulong, options: &str) -> std::io::Result<()> {
    let c = |s: &str| CString::new(s).map_err(std::io::Error::other);
    let (source, target, kind, options) = (c(source)?, c(target)?, c(kind)?, c(options)?);
    // SAFETY: four C strings that outlive the call
    let done = unsafe { libc::mount(source.as_ptr(), target.as_ptr(), kind.as_ptr(), flags, options.as_ptr().cast()) };
    if done == 0 { Ok(()) } else { Err(std::io::Error::last_os_error()) }
}

/// /dev/console as fd 0, 1 and 2: the kernel may have started us without them.
fn console() {
    let Ok(tty) = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY).open("/dev/console") else { return };
    for fd in 0..3 {
        // SAFETY: an open descriptor of ours onto a standard one
        unsafe { libc::dup2(tty.as_raw_fd(), fd) };
    }
    if tty.as_raw_fd() < 3 { std::mem::forget(tty); }
}

/// vg.seconds=N of the kernel's command line (the last one), else 30.
fn seconds(cmdline: &str) -> u64 {
    let values = cmdline.split("vg.seconds=").skip(1).filter_map(|s| s.split(|c: char| !c.is_ascii_digit()).next()?.parse::<u64>().ok());
    values.last().filter(|&n| n > 0).map_or(30, |n| n.min(86_400))
}

/// The command with both outputs in `out`, in a process group of its own that
/// is killed whole after `limit`: its exit code as a shell has it.
fn run_limited(command: &mut Command, out: &File, limit: Duration) -> std::io::Result<i32> {
    let mut child = command.stdin(Stdio::null()).stdout(out.try_clone()?).stderr(out.try_clone()?).process_group(0).spawn()?;
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait()? { return Ok(status.code().unwrap_or_else(|| 128 + status.signal().unwrap_or(0))); }
        if start.elapsed() >= limit {
            // SAFETY: a signal to the group we made for this child, which isn't reaped yet
            unsafe { libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL) };
            let _ = child.wait();
            return Ok(137);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// The start of a file, without moving the offset that what's still running writes at.
fn head(file: &File, most: usize) -> Vec<u8> {
    let mut bytes = vec![0; most];
    let mut have = 0;
    while let Some(rest) = bytes.get_mut(have..).filter(|r| !r.is_empty()) {
        match file.read_at(rest, have as u64) {
            Ok(n) if n > 0 => have += n,
            _ => break,
        }
    }
    bytes.truncate(have);
    bytes
}

/// A name as one line of the report: control characters written out (a newline
/// in a file's name would forge a marker), other UTF-8 as it is.
fn plain(name: &[u8]) -> String {
    let mut line = String::new();
    for chunk in name.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c.is_control() { line.extend(c.escape_default()) } else { line.push(c) }
        }
        for b in chunk.invalid() { let _ = write!(line, "\\x{b:02x}"); }
    }
    let mut end = line.len().min(MAX_NAME);
    while !line.is_char_boundary(end) { end -= 1; }
    line.truncate(end);
    line
}

/// The first `most` (in path order) files and links under `roots` written after
/// `after`, but for what's in `skip`. No link is followed.
fn new_files(roots: &[PathBuf], after: SystemTime, skip: &[PathBuf], most: usize) -> Vec<PathBuf> {
    let mut found = BTreeSet::new();
    let mut folders: Vec<PathBuf> = roots.iter().filter(|r| r.symlink_metadata().is_ok_and(|m| m.is_dir())).cloned().collect();
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if skip.iter().any(|s| path.starts_with(s)) { continue; }
            let Ok(meta) = entry.metadata() else { continue }; // the entry's own, a link's included
            if meta.is_dir() {
                folders.push(path);
            } else if (meta.is_file() || meta.is_symlink()) && meta.modified().is_ok_and(|t| t > after) {
                found.insert(path);
                if found.len() > most { found.pop_last(); }
            }
        }
    }
    found.into_iter().collect()
}

/// `ps -eo pid,ppid,comm,args` from /proc itself (the guest may have no ps): by
/// PID, without `me`, the kernel's threads and helpers (kthreadd's children, which
/// no sample can become) and zombies (those have no command line).
fn processes(proc: &Path, me: u32, most: usize) -> Vec<String> {
    let entries = std::fs::read_dir(proc).into_iter().flatten().flatten();
    let mut pids: Vec<u32> = entries.filter_map(|e| e.file_name().to_str()?.parse().ok()).filter(|&p| p != me).collect();
    pids.sort_unstable();
    let line = |pid: u32| {
        let folder = proc.join(pid.to_string());
        let mut args = Vec::new();
        File::open(folder.join("cmdline")).ok()?.take(4096).read_to_end(&mut args).ok()?;
        if args.is_empty() { return None; }
        while args.last() == Some(&0) { args.pop(); }
        args.iter_mut().filter(|b| **b == 0).for_each(|b| *b = b' ');
        // "PID (COMM) STATE PPID …", and COMM may hold anything, ')' too
        let stat = std::fs::read(folder.join("stat")).ok()?;
        let (open, close) = (stat.iter().position(|&b| b == b'(')?, stat.iter().rposition(|&b| b == b')')?);
        let ppid: u32 = std::str::from_utf8(stat.get(close + 1..)?).ok()?.split_ascii_whitespace().nth(1)?.parse().ok()?;
        if ppid == 2 { return None; }
        Some(format!("{pid} {ppid} {} {}", plain(stat.get(open + 1..close)?), plain(&args)))
    };
    pids.into_iter().filter_map(line).take(most).collect()
}

/// Run the sample and print the report.
fn report() {
    for (kind, at) in [("proc", "/proc"), ("sysfs", "/sys"), ("devtmpfs", "/dev")] {
        let _ = mount(kind, at, kind, 0, ""); // /dev is usually mounted already
    }
    for at in SCRATCH { let _ = mount("tmpfs", at, "tmpfs", 0, "size=192m"); }
    console();
    // the root is read-only: the sample's disk mounts on a RAM directory
    for folder in ["/run/vg-s", "/tmp/vg"] {
        if let Err(e) = std::fs::create_dir_all(folder) { note(&format!("{folder}: {e}")); }
    }
    if mount("/dev/vdb", "/run/vg-s", "ext4", libc::MS_RDONLY, "").is_err() { note("sample disk did not mount"); }
    let secs = seconds(&crate::files::read("/proc/cmdline"));
    for name in ["sample", "run.sh"] {
        let to = format!("/tmp/vg/{name}");
        let copied = std::fs::copy(format!("/run/vg-s/{name}"), &to).and_then(|_| std::fs::set_permissions(&to, Permissions::from_mode(0o755)));
        if let Err(e) = copied { note(&format!("{name}: {e}")); }
    }
    // what's written from here on is the sample's doing
    let marker = Path::new("/tmp/.vg-marker");
    let before = File::create(marker).and_then(|f| f.metadata()?.modified()).unwrap_or_else(|e| {
        note(&format!("no marker: {e}"));
        SystemTime::now()
    });
    std::thread::sleep(Duration::from_millis(50)); // past the file system's coarse clock

    say("VG-BEGIN");
    let kept = OpenOptions::new().read(true).write(true).create(true).truncate(true).open("/tmp/.vg-out").or_else(|e| {
        note(&format!("the output is lost: {e}"));
        OpenOptions::new().read(true).write(true).open("/dev/null")
    });
    let ran = kept.and_then(|out| {
        let mut sample = Command::new("/bin/sh");
        let code = run_limited(sample.arg("/tmp/vg/run.sh").env("PATH", PATH), &out, Duration::from_secs(secs))?;
        print(&head(&out, MAX_OUTPUT));
        Ok(code)
    });
    let code = ran.unwrap_or_else(|e| {
        note(&format!("the sample didn't run: {e}"));
        127
    });
    say(&format!("\nVG-END exit={code}"));

    say("VG-NEWFILES");
    let skip = ["/tmp/vg", "/tmp/.vg-out", "/tmp/.vg-marker", "/run/vg-s"].map(PathBuf::from);
    for path in new_files(&SCRATCH.map(PathBuf::from), before, &skip, 100) { say(&plain(path.as_os_str().as_bytes())); }
    say("VG-PROCS");
    for line in processes(Path::new("/proc"), std::process::id(), 60) { say(&line); }
    say("VG-DONE");
}

pub fn main(_: &[String]) -> i32 {
    // it mounts over /tmp and /home and reboots at the end: never on a real machine
    if std::process::id() != 1 {
        eprintln!("vg-init: only as PID 1 of veloguard detonate's micro-VM");
        return 2;
    }
    report();
    // SAFETY: the console's last bytes out, the disks synced, then the VM's own reboot (which ends it)
    unsafe {
        libc::tcdrain(1);
        libc::sync();
        libc::reboot(libc::RB_AUTOBOOT);
    }
    note("the reboot failed");
    1
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::Temp;

    #[test]
    fn seconds_come_from_the_command_line() {
        let s = |c| seconds(c);
        assert_eq!([s("ro vg.seconds=45 quiet\n"), s("vg.seconds=5 vg.seconds=9"), s("quiet"), s("vg.seconds=x"), s("vg.seconds=0"), s("vg.seconds=99999999999999999999")],
                   [45, 9, 30, 30, 30, 30]);
    }

    #[test]
    fn a_name_cannot_forge_a_line() {
        assert_eq!(plain(b"/tmp/a\nVG-DONE\r\t\x1b[2J\x7f"), "/tmp/a\\nVG-DONE\\r\\t\\u{1b}[2J\\u{7f}");
        assert_eq!(plain("/tmp/файл 'x' \\n".as_bytes()), "/tmp/файл 'x' \\n");
        assert_eq!(plain(b"a\xffb"), "a\\xffb");
        assert!(plain("я".repeat(900).as_bytes()).len() <= MAX_NAME);
    }

    #[test]
    fn new_files_are_the_newer_ones_without_following_links() {
        let d = Temp::folder("vg-test-").unwrap();
        let root = d.path();
        let write = |name: &str| {
            std::fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
            std::fs::write(root.join(name), "x").unwrap();
        };
        write("old");
        write("outside/secret");
        let after = std::fs::metadata(root.join("old")).unwrap().modified().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        for name in ["r/b", "r/a/deep", "r/vg/sample", "r/.vg-out"] { write(name); }
        std::os::unix::fs::symlink(root.join("outside"), root.join("r/link")).unwrap();
        let (roots, skip) = ([root.join("r"), root.join("missing")], [root.join("r/vg"), root.join("r/.vg-out")]);
        let names = |most| new_files(&roots, after, &skip, most).iter().map(|p| p.strip_prefix(root).unwrap().to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(names(100), ["r/a/deep", "r/b", "r/link"]);
        assert_eq!(names(2), ["r/a/deep", "r/b"]);
        assert!(new_files(&[root.join("r")], SystemTime::now() + Duration::from_secs(60), &[], 100).is_empty());
    }

    #[test]
    fn processes_come_from_proc() {
        let d = Temp::folder("vg-test-").unwrap();
        let process = |pid: &str, comm: &str, ppid: u32, cmdline: &[u8]| {
            let folder = d.path().join(pid);
            std::fs::create_dir(&folder).unwrap();
            std::fs::write(folder.join("stat"), format!("{pid} ({comm}) S {ppid} 1 1\n")).unwrap();
            std::fs::write(folder.join("cmdline"), cmdline).unwrap();
        };
        process("1", "vg-init", 0, b"/vg-init\0");
        process("2", "kthreadd", 0, b"");
        process("3", "bpfilter_umh", 2, b"bpfilter_umh\0");
        process("30", "a) b", 7, b"sh\0-c\0sleep 9\nVG-DONE\0");
        process("4", "sleep", 7, b"sleep\x009\0");
        process("self", "x", 7, b"x\0");
        assert_eq!(processes(d.path(), 1, 60), ["4 7 sleep sleep 9", "30 7 a) b sh -c sleep 9\\nVG-DONE"]);
        assert_eq!(processes(d.path(), 1, 1).len(), 1);
    }

    #[test]
    fn a_sample_has_so_long_and_its_group_goes_with_it() {
        let d = Temp::folder("vg-test-").unwrap();
        let go = |script: &str, limit: u64| {
            let out = OpenOptions::new().read(true).write(true).create(true).truncate(true).open(d.path().join("out")).unwrap();
            let code = run_limited(Command::new("/bin/sh").args(["-c", script]), &out, Duration::from_millis(limit)).unwrap();
            (code, String::from_utf8_lossy(&head(&out, 8)).into_owned())
        };
        assert_eq!(go("echo a; echo b >&2; exit 3", 5000), (3, "a\nb\n".into()));
        assert_eq!(go("kill -TERM $$", 5000), (143, String::new()));
        let t = Instant::now();
        assert_eq!(go("sleep 30 & echo $!; wait", 300).0, 137);
        assert!(t.elapsed() < Duration::from_secs(5));
        let child: i32 = std::fs::read_to_string(d.path().join("out")).unwrap().trim().parse().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        let state = crate::files::read(format!("/proc/{child}/stat"));
        assert!(state.is_empty() || state.contains(") Z "), "{state}");
    }

    #[test]
    fn it_refuses_to_be_anything_but_pid_1() {
        assert_ne!(std::process::id(), 1, "not calling it: it would mount and reboot");
        assert_eq!(main(&[]), 2);
    }
}
