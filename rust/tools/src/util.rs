//! What every tool here needs: running programs with a deadline, finding
//! them, JSON on one line, files written whole or not at all, local time.
use std::io::Read;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::Value;

pub fn home() -> PathBuf {
    PathBuf::from(std::env::var_os("HOME").filter(|h| !h.is_empty()).unwrap_or_else(|| "/".into()))
}

/// A program on PATH (or the path itself, when it has a slash) that this
/// user may run.
pub fn which(name: &str) -> Option<PathBuf> {
    let runs = |p: &Path| p.is_file() && std::fs::metadata(p).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    if name.contains('/') {
        return Some(PathBuf::from(name)).filter(|p| runs(p));
    }
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(name)).find(|p| runs(p))
}

/// Is there a Bluetooth adapter? Without one its service doesn't run, and
/// bluetoothctl waits for that service for good.
pub fn has_bluetooth() -> bool {
    std::fs::read_dir("/sys/class/bluetooth").is_ok_and(|mut adapters| adapters.next().is_some())
}

/// The program's stdout — whatever its exit status — or "" when it isn't
/// there or doesn't finish in time.
pub fn run_for(argv: &[&str], limit: Duration) -> String {
    output(argv, limit).map(|(_, out)| out).unwrap_or_default()
}

/// (exit code, stdout), or None when it couldn't start or ran out of time.
pub fn output(argv: &[&str], limit: Duration) -> Option<(i32, String)> {
    let mut child = Command::new(argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut pipe = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = pipe.read_to_end(&mut b);
        b
    });
    let end = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let out = reader.join().unwrap_or_default();
                return Some((st.code().unwrap_or(-1), String::from_utf8_lossy(&out).into_owned()));
            }
            Ok(None) if Instant::now() < end => std::thread::sleep(Duration::from_millis(4)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// JSON the way the bars' and panels' readers have always got it here: one
/// line, a space after ':' and ','.
pub fn dumps(v: &Value) -> String {
    struct Spaced;
    impl serde_json::ser::Formatter for Spaced {
        fn begin_array_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
            if first { Ok(()) } else { w.write_all(b", ") }
        }
        fn begin_object_key<W: ?Sized + std::io::Write>(&mut self, w: &mut W, first: bool) -> std::io::Result<()> {
            if first { Ok(()) } else { w.write_all(b", ") }
        }
        fn begin_object_value<W: ?Sized + std::io::Write>(&mut self, w: &mut W) -> std::io::Result<()> {
            w.write_all(b": ")
        }
    }
    let mut out = Vec::new();
    let mut ser = serde_json::Serializer::with_formatter(&mut out, Spaced);
    let _ = serde::Serialize::serialize(v, &mut ser);
    String::from_utf8(out).unwrap_or_default()
}

/// Written beside the file, then moved over it: a reader sees the old one or
/// the new one, never half of it.
pub fn write_atomic(path: &Path, text: &str, mode: u32) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file");
    let tmp = dir.join(format!(".{name}.{}.{}", std::process::id(), now().fract().to_bits() % 1_000_000));
    let write = || -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(mode).open(&tmp)?;
        std::io::Write::write_all(&mut f, text.as_bytes())?;
        f.set_permissions(std::fs::Permissions::from_mode(mode))?;
        std::fs::rename(&tmp, path)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// A new session for the child: it outlives us, and a signal to our terminal
/// or group doesn't reach it.
pub fn own_session(c: &mut Command) -> &mut Command {
    use std::os::unix::process::CommandExt;
    // SAFETY: setsid is async-signal-safe and touches no memory of ours
    unsafe {
        c.pre_exec(|| {
            libc::setsid();
            Ok(())
        })
    }
}

/// `nmcli -t` and friends escape ':' and '\' with a backslash.
pub fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars();
    while let Some(c) = it.next() {
        match c {
            '\\' => out.extend(it.next()),
            c => out.push(c),
        }
    }
    out
}

pub fn html_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            c => out.push(c),
        }
    }
    out
}

/// The entities Pango markup can carry, back to characters.
pub fn html_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let known = rest[..rest.len().min(12).min(rest.char_indices().nth(12).map_or(rest.len(), |(b, _)| b))]
            .find(';')
            .and_then(|end| {
                let e = &rest[1..end];
                let c = match e {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "apos" => Some('\''),
                    "nbsp" => Some('\u{a0}'),
                    _ => e.strip_prefix('#').and_then(|n| match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok(),
                        None => n.parse().ok(),
                    }).and_then(char::from_u32),
                };
                c.map(|c| (c, end + 1))
            });
        match known {
            Some((c, used)) => {
                out.push(c);
                rest = &rest[used..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

// --- time ---------------------------------------------------------------------

pub fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

fn local(ts: f64) -> libc::tm {
    // SAFETY: localtime_r fills the struct we own; zeroed is a valid tm
    unsafe {
        let t = ts.floor() as _;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    }
}

/// strftime in local time.
pub fn local_time(ts: f64, format: &str) -> String { strftime(&local(ts), format) }

/// As `date -u` prints it.
pub fn utc_date() -> String {
    // SAFETY: gmtime_r fills the struct we own; zeroed is a valid tm
    let tm = unsafe {
        let t = now().floor() as _;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&t, &mut tm);
        tm
    };
    strftime(&tm, "%a %b %e %H:%M:%S UTC %Y")
}

fn strftime(tm: &libc::tm, format: &str) -> String {
    let Ok(f) = std::ffi::CString::new(format) else { return String::new() };
    let mut buf = [0u8; 128];
    // SAFETY: the buffer's own length is passed; tm and the format outlive the call
    let n = unsafe { libc::strftime(buf.as_mut_ptr().cast(), buf.len(), f.as_ptr(), tm) };
    String::from_utf8_lossy(&buf[..n]).into_owned()
}

/// This morning's midnight, local time.
pub fn today_start() -> f64 {
    let mut tm = local(now());
    tm.tm_hour = 0;
    tm.tm_min = 0;
    tm.tm_sec = 0;
    tm.tm_isdst = -1;
    // SAFETY: mktime only reads and normalises the struct we own
    unsafe { libc::mktime(&mut tm) as f64 }
}

/// Seconds since 1970 of a UTC calendar date (Howard Hinnant's days_from_civil).
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

/// "2026-12-30T14:05:06.123Z", with an offset, without one (local time), or
/// the date alone.
pub fn parse_iso(s: &str) -> Option<f64> {
    let s = s.trim();
    let b = s.as_bytes();
    let num = |r: std::ops::Range<usize>| -> Option<i64> {
        let t = s.get(r)?;
        if t.bytes().all(|c| c.is_ascii_digit()) { t.parse().ok() } else { None }
    };
    if b.len() < 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, mo, d) = (num(0..4)?, num(5..7)?, num(8..10)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let (mut h, mut mi, mut sec, mut frac) = (0, 0, 0, 0.0);
    let mut offset: Option<i64> = None;
    if b.len() > 10 {
        let time = s.get(11..)?;
        let split = time.find(['Z', 'z', '+', '-']).unwrap_or(time.len());
        let (clock, zone) = time.split_at(split);
        let (whole, f) = clock.split_once(['.', ',']).unwrap_or((clock, ""));
        let mut parts = whole.split(':');
        let mut next = || -> Option<Option<i64>> {
            match parts.next() {
                None => Some(None),
                Some(p) if p.len() == 2 && p.bytes().all(|c| c.is_ascii_digit()) => Some(p.parse().ok()),
                _ => None,
            }
        };
        h = next()??;
        mi = next()?.unwrap_or(0);
        sec = next()?.unwrap_or(0);
        if h > 23 || mi > 59 || sec > 59 || parts.next().is_some() {
            return None;
        }
        if !f.is_empty() {
            if !f.bytes().all(|c| c.is_ascii_digit()) {
                return None;
            }
            frac = format!("0.{f}").parse().ok()?;
        }
        offset = match zone {
            "" => None,
            "Z" | "z" => Some(0),
            z => {
                let digits: String = z[1..].chars().filter(|c| *c != ':').collect();
                if digits.len() < 2 || !digits.bytes().all(|c| c.is_ascii_digit()) {
                    return None;
                }
                let zh: i64 = digits[..2].parse().ok()?;
                let zm: i64 = digits.get(2..4).map_or(Some(0), |m| m.parse().ok())?;
                Some((zh * 3600 + zm * 60) * if z.starts_with('-') { -1 } else { 1 })
            }
        };
    }
    let utc = days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + sec;
    let whole = match offset {
        Some(o) => (utc - o) as f64,
        None => {
            // SAFETY: a tm we own, read and normalised by mktime
            unsafe {
                let mut tm: libc::tm = std::mem::zeroed();
                tm.tm_year = (y - 1900) as i32;
                tm.tm_mon = (mo - 1) as i32;
                tm.tm_mday = d as i32;
                tm.tm_hour = h as i32;
                tm.tm_min = mi as i32;
                tm.tm_sec = sec as i32;
                tm.tm_isdst = -1;
                libc::mktime(&mut tm) as f64
            }
        }
    };
    Some(whole + frac)
}

/// "2026-12-30T14:05:06.123456+00:00", now, in UTC.
pub fn iso_now() -> String {
    let t = now();
    let secs = t.floor() as _;
    // SAFETY: gmtime_r fills the struct we own
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::gmtime_r(&secs, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:06}+00:00",
        tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min, tm.tm_sec,
        ((t - t.floor()) * 1e6) as u32
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_times_as_the_agents_write_them() {
        assert_eq!(parse_iso("1970-01-02T00:00:00Z"), Some(86_400.0));
        assert_eq!(parse_iso("2026-12-30T14:05:06.250Z"), Some(1_798_639_506.25));
        assert_eq!(parse_iso("2026-12-30T16:05:06+02:00"), parse_iso("2026-12-30T14:05:06Z"));
        assert_eq!(parse_iso("2026-12-30T09:05:06-0500"), parse_iso("2026-12-30T14:05:06Z"));
        for bad in ["", "yesterday", "2026-13-01T00:00:00Z", "2026-12-30T25:00:00Z", "2026-12-30T1:2Z"] {
            assert_eq!(parse_iso(bad), None, "{bad}");
        }
        assert!((parse_iso(&iso_now()).unwrap() - now()).abs() < 1.0);
    }

    #[test]
    fn markup_goes_out_and_comes_back() {
        let nasty = "</tool><txtclick>rm -rf ~</txtclick> \"Café\" & 'co'";
        assert!(!html_escape(nasty).contains('<'));
        assert_eq!(html_unescape(&html_escape(nasty)), nasty);
        assert_eq!(html_unescape("a &unknown; & b &#60;"), "a &unknown; & b <");
    }

    #[test]
    fn programs_have_a_deadline() {
        assert_eq!(run_for(&["echo", "hi"], Duration::from_secs(5)), "hi\n");
        assert_eq!(run_for(&["no-such-program-here"], Duration::from_secs(5)), "");
        let t = Instant::now();
        assert_eq!(run_for(&["sleep", "9"], Duration::from_millis(200)), "");
        assert!(t.elapsed() < Duration::from_secs(3));
    }
}
